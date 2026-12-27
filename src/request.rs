//! Resolve every task and its scoped flags before handing any calls to the supervisor.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use clap::error::ErrorKind;
use serde::Deserializer;
use serde::de::{Error, MapAccess, Visitor};

use crate::call::Call;
use crate::config::{self, Concurrency, Config, Guidance};
use crate::session;

#[derive(Args)]
pub struct Request {
    /// Read only this file, bypassing both home and project configuration
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,
    /// Task type (default: review). Repeat for concurrent tasks with separate briefs
    #[arg(long = "type", value_name = "NAME")]
    kinds: Vec<String>,
    /// Older spelling for a single --type, also accepts planner, reviewer and implementer
    #[arg(long, conflicts_with = "kinds")]
    role: Option<String>,
    /// Critique the plan outside the checkout. With multiple types this applies only to --type plan
    #[arg(long)]
    review_plan: bool,
    /// Run only these agents (default: all). Repeat for a subset. With multiple types use TYPE:NAME
    #[arg(long, value_name = "NAME")]
    agent: Vec<String>,
    /// Override a selected agent's model. Repeat as needed. With multiple types use TYPE:NAME=MODEL
    #[arg(long, value_name = "NAME=MODEL")]
    model: Vec<String>,
    /// Continue only these agents within their task. Repeat as needed. With multiple types use TYPE:NAME=ID
    #[arg(long, value_name = "NAME=ID")]
    resume: Vec<String>,
    /// Validate the request and preview agent names without reading stdin or launching agents.
    ///
    /// The parent consults the listed skills and uses the optional prompt to prepare each brief.
    /// Neither field is forwarded to children automatically.
    /// Use 'cenacle validate' to check executables and exercise hooks with sample data.
    #[arg(long)]
    pub dry_run: bool,
    /// Include commands, arguments and execution settings in a --dry-run for debugging
    #[arg(long, requires = "dry_run")]
    pub verbose: bool,
    /// Text for one type, or a JSON object mapping each type to its brief. Use - or omit to read stdin
    brief: Option<String>,
}

#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
struct Targets {
    agents: BTreeSet<String>,
    resumes: BTreeMap<String, String>,
    models: BTreeMap<String, String>,
}

pub struct PreparedTask {
    pub guidance: Guidance,
    pub review_plan: bool,
    pub calls: BTreeMap<String, Call>,
}

// Clap's flag-wide conflicts cannot distinguish targets in different tasks.
fn conflict(message: String) -> clap::Error {
    clap::Error::raw(ErrorKind::ArgumentConflict, format!("{message}\n"))
}

// Resolve the address against the complete set of types, regardless of flag order.
fn target<'t, 'a>(
    tasks: &'t mut BTreeMap<String, Targets>,
    flag: &str,
    address: &'a str,
) -> Result<(&'t mut Targets, &'a str)> {
    let (task, name) = if let Some((kind, name)) = address.split_once(':') {
        let task = tasks
            .get_mut(kind)
            .with_context(|| format!("{flag} targets unrequested type {kind:?} in {address:?}"))?;
        (task, name)
    } else {
        ensure!(
            tasks.len() == 1,
            "{flag} requires TYPE:NAME with multiple task types, got {address:?}"
        );
        (tasks.values_mut().next().unwrap(), address)
    };
    config::check_name(name).with_context(|| format!("invalid {flag} target {address:?}"))?;
    Ok((task, name))
}

impl Request {
    fn targets(&self) -> Result<BTreeMap<String, Targets>> {
        let mut tasks = BTreeMap::new();
        if self.kinds.is_empty() {
            let kind = match self.role.as_deref() {
                Some("planner") => "plan",
                Some("reviewer") => "review",
                Some("implementer") => "build",
                Some(other) => other,
                None if self.review_plan => "plan",
                None => "review",
            };
            tasks.insert(kind.to_owned(), Targets::default());
        }
        for kind in &self.kinds {
            ensure!(
                tasks.insert(kind.clone(), Targets::default()).is_none(),
                conflict(format!("duplicate --type {kind:?}"))
            );
        }
        ensure!(
            !self.review_plan || tasks.contains_key("plan"),
            "--review-plan only works with the planner role (--type plan)"
        );
        for address in &self.agent {
            let (task, name) = target(&mut tasks, "--agent", address)?;
            ensure!(
                task.agents.insert(name.to_owned()),
                conflict(format!("duplicate --agent target {address:?}"))
            );
        }
        for pair in &self.resume {
            let (address, id) = pair.split_once('=').context("--resume expects NAME=ID")?;
            let (task, name) = target(&mut tasks, "--resume", address)?;
            session::check_id(id).with_context(|| format!("invalid --resume for {address:?}"))?;
            ensure!(
                task.resumes
                    .insert(name.to_owned(), id.to_owned())
                    .is_none(),
                "duplicate --resume for {address:?}"
            );
        }
        for pair in &self.model {
            let (address, model) = pair.split_once('=').context("--model expects NAME=MODEL")?;
            let (task, name) = target(&mut tasks, "--model", address)?;
            config::check_model(model)
                .with_context(|| format!("invalid --model for {address:?}"))?;
            ensure!(
                task.models
                    .insert(name.to_owned(), model.to_owned())
                    .is_none(),
                "duplicate --model for {address:?}"
            );
        }
        for (kind, target) in &tasks {
            if !target.resumes.is_empty() {
                ensure!(
                    target.agents.is_empty(),
                    conflict(format!(
                        "--resume cannot be used with --agent in task {kind:?}"
                    ))
                );
                ensure!(
                    !(self.review_plan && kind == "plan"),
                    conflict(
                        "--resume cannot be used with --review-plan for the plan task".to_owned()
                    )
                );
            }
        }
        Ok(tasks)
    }

    pub fn prepare(&self) -> Result<BTreeMap<String, PreparedTask>> {
        let targets = self.targets()?;
        let config = Config::load(self.config.as_deref())?;
        self.prepare_targets(targets, config)
    }

    fn prepare_targets(
        &self,
        targets: BTreeMap<String, Targets>,
        mut config: Config,
    ) -> Result<BTreeMap<String, PreparedTask>> {
        let multiple = targets.len() > 1;
        let mut tasks = BTreeMap::new();
        for (kind, mut target) in targets {
            let review_plan = self.review_plan && kind == "plan";
            let task = config.select(&kind, &target.agents, &target.resumes)?;
            for name in target.models.keys() {
                ensure!(
                    task.agents.contains_key(name),
                    "--model requires a selected agent, got {kind}:{name}"
                );
            }
            // Every requested type must have at least one eligible agent. Even
            // the same name in two types represents two distinct processes.
            if (multiple || task.agents.len() > 1)
                && let Some((name, _)) = task
                    .agents
                    .iter()
                    .find(|(_, agent)| agent.concurrency == Concurrency::Exclusive)
            {
                let hint = if multiple {
                    "run that agent in a separate invocation"
                } else if target.resumes.is_empty() {
                    "choose one with --agent NAME"
                } else {
                    "resume that agent separately"
                };
                bail!(
                    "multiple agents selected but {kind}:{name} requires exclusive access to this council. {hint}"
                );
            }
            let mut calls = BTreeMap::new();
            for (name, agent) in task.agents {
                let call = agent
                    .prepare(
                        review_plan,
                        target.resumes.remove(&name),
                        target.models.get(&name).map(String::as_str),
                    )
                    .with_context(|| format!("preparing {kind}:{name}"))?;
                calls.insert(name, call);
            }
            tasks.insert(
                kind,
                PreparedTask {
                    guidance: task.guidance,
                    review_plan,
                    calls,
                },
            );
        }
        Ok(tasks)
    }

    pub fn read_briefs(
        &mut self,
        tasks: &BTreeMap<String, PreparedTask>,
    ) -> Result<BTreeMap<String, String>> {
        let input = match self.brief.take() {
            Some(text) if text != "-" => text,
            _ => {
                ensure!(
                    !io::stdin().is_terminal(),
                    "supply a brief as an argument or pipe it to stdin"
                );
                let mut text = String::new();
                io::stdin()
                    .read_to_string(&mut text)
                    .context("reading brief")?;
                text
            }
        };
        if tasks.len() == 1 {
            ensure!(!input.trim().is_empty(), "the brief is empty");
            let kind = tasks.keys().next().unwrap();
            return Ok(BTreeMap::from([(kind.clone(), input)]));
        }
        let mut json = serde_json::Deserializer::from_str(&input);
        let briefs = json
            .deserialize_map(Briefs)
            .context("multiple types require a JSON object mapping each type to its brief")?;
        json.end().context("unexpected data after task briefs")?;
        for kind in tasks.keys() {
            let brief = briefs
                .get(kind)
                .with_context(|| format!("missing brief for {kind:?}"))?;
            ensure!(!brief.trim().is_empty(), "empty brief for {kind:?}");
        }
        for kind in briefs.keys() {
            ensure!(
                tasks.contains_key(kind),
                "brief supplied for unrequested type {kind:?}"
            );
        }
        Ok(briefs)
    }
}

// Ordinary map deserialization silently keeps the last of two conflicting briefs.
struct Briefs;

impl<'de> Visitor<'de> for Briefs {
    type Value = BTreeMap<String, String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("one string brief per task type")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut briefs = BTreeMap::new();
        while let Some((kind, brief)) = map.next_entry::<String, String>()? {
            if briefs.contains_key(&kind) {
                return Err(A::Error::custom(format!("duplicate brief for {kind:?}")));
            }
            briefs.insert(kind, brief);
        }
        Ok(briefs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn empty_request() -> Request {
        Request {
            config: None,
            kinds: Vec::new(),
            role: None,
            review_plan: false,
            agent: Vec::new(),
            model: Vec::new(),
            resume: Vec::new(),
            dry_run: true,
            verbose: false,
            brief: None,
        }
    }

    fn task_name() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "review".to_owned(),
            "security".to_owned(),
            "audit".to_owned(),
            "docs".to_owned(),
        ])
    }

    fn agent_name() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "alpha".to_owned(),
            "beta".to_owned(),
            "gamma".to_owned(),
        ])
    }

    fn nonempty_brief() -> impl Strategy<Value = String> {
        any::<String>()
            .prop_map(|s| s.chars().take(60).collect::<String>())
            .prop_filter("nonempty trimmed brief", |s| !s.trim().is_empty())
    }

    fn whitespace_only() -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(vec![' ', '\t', '\n', '\r']), 0..=8)
            .prop_map(|v| v.into_iter().collect())
    }

    fn stub_prepared_tasks(keys: &[String]) -> BTreeMap<String, PreparedTask> {
        keys.iter()
            .map(|k| {
                (
                    k.clone(),
                    PreparedTask {
                        guidance: Guidance::default(),
                        review_plan: false,
                        calls: BTreeMap::new(),
                    },
                )
            })
            .collect()
    }

    fn make_config(tasks: &[String], agents_per_task: &[Vec<(String, bool)>]) -> Config {
        let mut parts = Vec::new();
        for (task, agents) in tasks.iter().zip(agents_per_task) {
            let entries: Vec<String> = agents
                .iter()
                .map(|(name, exclusive)| {
                    let conc = if *exclusive { "exclusive" } else { "parallel" };
                    format!(
                        r#"{name} = {{ command = "tool-{name} {{model}}", model = "default", resume = "tool-{name} resume {{model}} {{session_id}}", output = function() end, concurrency = "{conc}" }}"#
                    )
                })
                .collect();
            parts.push(format!("{task} = {{ {} }}", entries.join(", ")));
        }
        Config::from_lua(&format!("return {{ {} }}", parts.join(", "))).unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn flag_order_permutations_produce_identical_targets_and_prepared_tasks(
            kind_set in prop::collection::btree_set(task_name(), 1..=4),
            agent_set in prop::collection::btree_set(agent_name(), 1..=3),
            use_resume in any::<bool>(),
            qualify_single in any::<bool>(),
            select_mask in 0u32..4096,
            model_mask in 0u32..4096,
        ) {
            let kinds: Vec<String> = kind_set.into_iter().collect();
            let agents: Vec<String> = agent_set.into_iter().collect();
            let qualify = kinds.len() > 1 || qualify_single;
            let mut agent_flags = Vec::new();
            let mut resume_flags = Vec::new();
            let mut model_flags = Vec::new();
            let mut agents_per_task = Vec::new();

            for (ti, kind) in kinds.iter().enumerate() {
                let mut task_agents = Vec::new();
                for (ai, name) in agents.iter().enumerate() {
                    task_agents.push((name.clone(), false));
                    let bit = ti * 3 + ai;
                    let selected = (select_mask >> bit) & 1 == 1;
                    let with_model = (model_mask >> bit) & 1 == 1;
                    let addr = if qualify {
                        format!("{kind}:{name}")
                    } else {
                        name.clone()
                    };
                    if selected {
                        if use_resume {
                            resume_flags.push(format!("{addr}=sess-{ti}-{ai}"));
                        } else {
                            agent_flags.push(addr.clone());
                        }
                        if with_model {
                            model_flags.push(format!("{addr}=m-{ti}-{ai}"));
                        }
                    }
                }
                agents_per_task.push(task_agents);
            }

            let mut req1 = empty_request();
            req1.kinds = kinds.clone();
            req1.agent = agent_flags.clone();
            req1.resume = resume_flags.clone();
            req1.model = model_flags.clone();

            let mut req2 = empty_request();
            let mut kinds_rev = kinds.clone();
            kinds_rev.reverse();
            let mut agents_rev = agent_flags;
            agents_rev.reverse();
            let mut resumes_rev = resume_flags;
            resumes_rev.reverse();
            let mut models_rev = model_flags;
            models_rev.reverse();
            req2.kinds = kinds_rev;
            req2.agent = agents_rev;
            req2.resume = resumes_rev;
            req2.model = models_rev;

            let t1 = req1.targets().unwrap();
            let t2 = req2.targets().unwrap();
            prop_assert_eq!(&t1, &t2);

            let p1 = req1.prepare_targets(t1, make_config(&kinds, &agents_per_task));
            let p2 = req2.prepare_targets(t2, make_config(&kinds, &agents_per_task));
            prop_assert_eq!(p1.is_ok(), p2.is_ok());
            if let (Ok(m1), Ok(m2)) = (p1, p2) {
                let shape = |m: &BTreeMap<String, PreparedTask>| {
                    m.iter()
                        .map(|(k, t)| {
                            let calls: BTreeMap<_, _> = t
                                .calls
                                .iter()
                                .map(|(n, c)| (n.clone(), c.invocation.argv.clone()))
                                .collect();
                            (k.clone(), (t.review_plan, calls))
                        })
                        .collect::<BTreeMap<_, _>>()
                };
                prop_assert_eq!(shape(&m1), shape(&m2));
            }
        }

        #[test]
        fn exclusive_agent_cannot_coexist_with_any_other_selected_call(
            kind_set in prop::collection::btree_set(task_name(), 1..=3),
            agent_set in prop::collection::btree_set(agent_name(), 1..=3),
            exclusive_mask in 0u16..512,
            select_mask in 0u16..512,
            use_resume in any::<bool>(),
        ) {
            let kinds: Vec<String> = kind_set.into_iter().collect();
            let agents: Vec<String> = agent_set.into_iter().collect();
            let mut agents_per_task = Vec::new();
            let mut req = empty_request();
            req.kinds = kinds.clone();

            let mut total_calls = 0usize;
            let mut any_exclusive = false;
            let mut all_nonempty = true;

            for (ti, kind) in kinds.iter().enumerate() {
                let mut task_agents = Vec::new();
                let mut selected_in_task = Vec::new();
                for (ai, name) in agents.iter().enumerate() {
                    let bit = ti * 3 + ai;
                    let is_excl = (exclusive_mask >> bit) & 1 == 1;
                    let chosen = (select_mask >> bit) & 1 == 1;
                    task_agents.push((name.clone(), is_excl));
                    if chosen {
                        selected_in_task.push((name.clone(), is_excl));
                        let addr = if kinds.len() > 1 {
                            format!("{kind}:{name}")
                        } else {
                            name.clone()
                        };
                        if use_resume {
                            req.resume.push(format!("{addr}=s-{ti}-{ai}"));
                        } else {
                            req.agent.push(addr);
                        }
                    }
                }
                if selected_in_task.is_empty() {
                    // Omitted selection means all agents in that task.
                    selected_in_task = task_agents.clone();
                }
                if selected_in_task.is_empty() {
                    all_nonempty = false;
                }
                total_calls += selected_in_task.len();
                any_exclusive |= selected_in_task.iter().any(|(_, e)| *e);
                agents_per_task.push(task_agents);
            }

            prop_assume!(all_nonempty);
            let config = make_config(&kinds, &agents_per_task);
            let targets = req.targets().unwrap();
            let result = req.prepare_targets(targets, config);
            if total_calls > 1 && any_exclusive {
                let err = result.err().expect("exclusive conflict must fail").to_string();
                prop_assert!(err.contains("exclusive"), "{err}");
            } else {
                prop_assert!(result.is_ok(), "unexpected error: {:?}", result.err());
            }
        }

        #[test]
        fn read_briefs_validates_exact_key_set_nonempty_values_and_no_duplicates_or_trailing_data(
            key_set in prop::collection::btree_set(task_name(), 2..=4),
            briefs in prop::collection::vec(nonempty_brief(), 4),
            ws in whitespace_only(),
            extra_brief in nonempty_brief(),
            trailing in nonempty_brief(),
            single_text in any::<String>().prop_map(|s| s.chars().take(40).collect::<String>()),
        ) {
            let keys: Vec<String> = key_set.into_iter().collect();
            let tasks = stub_prepared_tasks(&keys);
            let expected: BTreeMap<String, String> = keys
                .iter()
                .cloned()
                .zip(briefs.iter().cloned())
                .collect();

            // Valid JSON object matches exact map.
            let mut req = empty_request();
            req.brief = Some(serde_json::to_string(&expected).unwrap());
            prop_assert_eq!(req.read_briefs(&tasks).unwrap(), expected.clone());

            // Missing one key fails.
            let mut missing = expected.clone();
            missing.remove(&keys[0]);
            let mut req = empty_request();
            req.brief = Some(serde_json::to_string(&missing).unwrap());
            prop_assert!(req.read_briefs(&tasks).is_err());

            // Extra unrequested key fails.
            let mut extra = expected.clone();
            extra.insert("unrequested".to_owned(), extra_brief.clone());
            let mut req = empty_request();
            req.brief = Some(serde_json::to_string(&extra).unwrap());
            prop_assert!(req.read_briefs(&tasks).is_err());

            // Whitespace-only value fails.
            let mut blank = expected.clone();
            blank.insert(keys[0].clone(), ws);
            let mut req = empty_request();
            req.brief = Some(serde_json::to_string(&blank).unwrap());
            prop_assert!(req.read_briefs(&tasks).is_err());

            // Duplicate key in raw JSON fails.
            let mut raw_pairs: Vec<String> = expected
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap(),
                        serde_json::to_string(v).unwrap()
                    )
                })
                .collect();
            raw_pairs.push(format!(
                "{}:{}",
                serde_json::to_string(&keys[0]).unwrap(),
                serde_json::to_string(&extra_brief).unwrap()
            ));
            let mut req = empty_request();
            req.brief = Some(format!("{{{}}}", raw_pairs.join(",")));
            let err = format!("{:#}", req.read_briefs(&tasks).unwrap_err());
            prop_assert!(err.contains("duplicate"), "{}", err);

            // Trailing non-whitespace text fails.
            let mut req = empty_request();
            req.brief = Some(format!("{}{}", serde_json::to_string(&expected).unwrap(), trailing));
            prop_assert!(req.read_briefs(&tasks).is_err());

            // Single-task mode succeeds iff brief is not whitespace-only.
            let single = stub_prepared_tasks(std::slice::from_ref(&keys[0]));
            let mut req = empty_request();
            req.brief = Some(single_text.clone());
            let res = req.read_briefs(&single);
            if single_text.trim().is_empty() {
                prop_assert!(res.is_err());
            } else {
                prop_assert_eq!(res.unwrap(), BTreeMap::from([(keys[0].clone(), single_text)]));
            }
        }
    }
}
