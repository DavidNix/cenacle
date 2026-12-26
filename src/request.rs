//! Resolve every task and its scoped flags before handing any calls to the supervisor.
use std::collections::BTreeMap;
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
    /// Caller first, then other names to exclude from every task. Repeat --from or use commas
    #[arg(long, env = "CENACLE_FROM", required = true, value_delimiter = ',')]
    pub from: Vec<String>,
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
    /// Select one agent per task. With multiple types use --agent TYPE:NAME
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
    /// Include commands, arguments, exclusions and execution settings in a --dry-run for debugging
    #[arg(long, requires = "dry_run")]
    pub verbose: bool,
    /// Text for one type, or a JSON object mapping each type to its brief. Use - or omit to read stdin
    brief: Option<String>,
}

#[derive(Default)]
struct Targets {
    agent: Option<String>,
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
                task.agent.replace(name.to_owned()).is_none(),
                conflict(format!(
                    "only one --agent per task, got another selection {address:?}"
                ))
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
                    target.agent.is_none(),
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

    pub fn prepare(&self, excluded: &[String]) -> Result<BTreeMap<String, PreparedTask>> {
        let targets = self.targets()?;
        let multiple = targets.len() > 1;
        for name in excluded {
            config::check_name(name)
                .with_context(|| format!("invalid value for --from: {name:?}"))?;
        }
        let mut config = Config::load(self.config.as_deref())?;
        let mut tasks = BTreeMap::new();
        for (kind, mut target) in targets {
            let review_plan = self.review_plan && kind == "plan";
            let task = config.select(&kind, excluded, target.agent.as_deref(), &target.resumes)?;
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
