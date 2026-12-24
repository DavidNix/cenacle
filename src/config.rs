use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{jsonc, lua::Vm, yaml};

const STARTER: &str = include_str!("../skills/cenacle/assets/config.example.yaml");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: Option<String>,
    harness: Option<String>,
    command: String,
    review_command: Option<String>,
    resume: Option<String>,
    input: Option<String>,
    output: Option<String>,
    #[serde(default)]
    review_files: BTreeMap<String, String>,
    instructions: Option<String>,
    #[serde(default)]
    writes: bool,
}

#[derive(Serialize)]
pub struct Invocation {
    pub command: String,
    pub argv: Vec<String>,
}

impl Invocation {
    fn parse(command: String) -> Result<Self> {
        ensure!(!command.contains('\0'), "command contains a NUL byte");
        let argv = shlex::split(&command).context("invalid quoting in command")?;
        ensure!(
            argv.first().is_some_and(|s| !s.trim().is_empty()),
            "missing executable in command"
        );
        Ok(Self { command, argv })
    }

    pub fn resume(template: &str, id: &str) -> Result<Self> {
        // A validated ID has no shell syntax. A whole argument keeps it
        // separate from options, executable names and other arguments.
        crate::session::check_id(id)?;
        let mut invocation = Self::parse(template.to_owned())?;
        let slot = invocation.argv[1..]
            .iter_mut()
            .find(|arg| *arg == "{session_id}")
            .context("resume requires a standalone {session_id} argument")?;
        ensure!(
            template.matches("{session_id}").count() == 1,
            "resume requires exactly one {{session_id}}"
        );
        *slot = id.to_owned();
        invocation.command = template.replace("{session_id}", id);
        Ok(invocation)
    }

    fn executable(&self) -> Result<&str> {
        Path::new(&self.argv[0])
            .file_name()
            .and_then(|name| name.to_str())
            .context("command must start with an executable")
    }
}

pub struct Agent {
    pub harness: String,
    pub command: Invocation,
    pub review_command: Option<Invocation>,
    pub resume: Option<String>,
    pub input: Option<String>,
    pub output: Option<String>,
    pub review_files: BTreeMap<String, String>,
    pub instructions: Option<String>,
    pub writes: bool,
}

fn check_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && !name.starts_with('-')
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c)),
        "invalid name {name:?}"
    );
    Ok(())
}

impl Entry {
    fn resolve(self, key: Option<String>, known: &BTreeSet<String>) -> Result<(String, Agent)> {
        ensure!(
            key.is_none() || self.name.is_none(),
            "use name only for list entries"
        );
        let command = Invocation::parse(self.command)?;
        let review_command = self.review_command.map(Invocation::parse).transpose()?;
        for (kind, hook) in [("input", &self.input), ("output", &self.output)] {
            if let Some(code) = hook {
                Vm::compile(code).with_context(|| format!("invalid Lua {kind}"))?;
            }
        }
        for filename in self.review_files.keys() {
            ensure!(
                Path::new(filename)
                    .file_name()
                    .is_some_and(|part| part == filename.as_str()),
                "review_files requires a simple filename"
            );
        }
        ensure!(
            self.resume.is_none() || self.output.is_some(),
            "resume requires a Lua output hook"
        );
        let resume = self
            .resume
            .as_deref()
            .map(|cmd| Invocation::resume(cmd, "preview"))
            .transpose()?;
        let executable = command.executable()?;
        let inferred = self.harness.is_none();
        let harness = self.harness.unwrap_or_else(|| executable.to_owned());
        check_name(&harness)?;
        for invocation in std::iter::once(&command)
            .chain(&review_command)
            .chain(&resume)
        {
            let exe = invocation.executable()?;
            ensure!(
                !known.contains(exe) || exe == harness,
                "command uses {exe} but harness is {harness}"
            );
            ensure!(
                !inferred || exe == executable,
                "set harness explicitly when using different wrapper programs"
            );
        }
        let name = key.or(self.name).unwrap_or_else(|| harness.clone());
        check_name(&name)?;
        Ok((
            name,
            Agent {
                harness,
                command,
                review_command,
                resume: self.resume,
                input: self.input,
                output: self.output,
                review_files: self.review_files,
                instructions: self.instructions,
                writes: self.writes,
            },
        ))
    }
}

type Group = BTreeMap<String, Agent>;

#[derive(Default)]
pub struct Config {
    groups: BTreeMap<String, Group>,
    known: BTreeSet<String>,
}

fn home_file() -> Result<PathBuf> {
    let home = env::home_dir().context("cannot determine home directory")?;
    Ok(home.join(".config/cenacle/config.yaml"))
}

pub fn init() -> Result<()> {
    let path = home_file()?;
    fs::create_dir_all(path.parent().unwrap())?;
    for ext in ["yml", "jsonc"] {
        let existing = path.with_extension(ext);
        ensure!(
            !existing.try_exists()?,
            "cannot create {} while {} exists",
            path.display(),
            existing.display()
        );
    }
    let mut file =
        File::create_new(&path).with_context(|| format!("cannot create {}", path.display()))?;
    file.write_all(STARTER.as_bytes())?;
    println!(
        "Created {}. Review the agent list before running council.",
        path.display()
    );
    Ok(())
}

impl Config {
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let mut config = Self::default();
        // A calling harness can be absent from the user's roster. Recognize
        // the starter IDs for exclusions without enabling any participants.
        let starter = yaml::parse(STARTER)?;
        config.known.extend(
            starter["harnesses"]
                .as_object()
                .context("invalid starter")?
                .keys()
                .cloned(),
        );
        if let Some(path) = explicit {
            ensure!(
                config.apply_file(path)?,
                "no configuration at {}",
                path.display()
            );
            return Ok(config);
        }
        let mut found = config.apply(&home_file()?)?;
        let home = env::home_dir();
        for dir in env::current_dir()?.ancestors() {
            if config.apply(&dir.join(".cenacle.yaml"))? {
                found = true;
                break;
            }
            if dir.join(".git").try_exists()? || Some(dir) == home.as_deref() {
                break;
            }
        }
        ensure!(
            found,
            "no configuration found. Run 'cenacle init' or create .cenacle.yaml"
        );
        Ok(config)
    }

    pub fn select(
        mut self,
        kind: &str,
        excluded: &[String],
        name: Option<&str>,
        resumes: &BTreeMap<String, String>,
    ) -> Result<Group> {
        for id in excluded {
            ensure!(
                self.known.contains(id)
                    || self
                        .groups
                        .values()
                        .any(|group| group.values().any(|agent| agent.harness == *id)),
                "invalid value for --from: {id:?}. Expected a built-in or configured harness"
            );
        }
        let mut agents = self.groups.remove(kind).with_context(|| {
            let names = self
                .groups
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            format!("unknown type {kind:?}. Configured types: {names}")
        })?;
        agents.retain(|key, agent| {
            !excluded.contains(&agent.harness)
                && name.is_none_or(|wanted| key == wanted)
                && (resumes.is_empty() || resumes.contains_key(key))
        });
        let mut sessions = BTreeSet::new();
        for (key, id) in resumes {
            let agent = agents
                .get(key)
                .with_context(|| format!("no eligible agent {key:?} to resume for {kind:?}"))?;
            ensure!(
                sessions.insert((&agent.harness, id)),
                "duplicate session for {}",
                agent.harness
            );
        }
        ensure!(
            !agents.is_empty(),
            "no eligible agents for {kind:?} after filtering by name and excluding {excluded:?}"
        );
        ensure!(
            agents.len() == 1 || !agents.values().any(|agent| agent.writes),
            "multiple agents match a request with write access. Choose one with --agent NAME"
        );
        Ok(agents)
    }

    fn apply(&mut self, path: &Path) -> Result<bool> {
        for ext in ["yaml", "yml", "jsonc"] {
            if self.apply_file(&path.with_extension(ext))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn apply_file(&mut self, file: &Path) -> Result<bool> {
        let content = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
        };
        let parsed = if file.extension().is_some_and(|ext| ext == "jsonc") {
            jsonc::parse(&content)
        } else {
            yaml::parse(&content)
        };
        parsed
            .and_then(|value| self.merge(value))
            .with_context(|| format!("invalid config {}", file.display()))?;
        Ok(true)
    }

    fn merge(&mut self, value: Value) -> Result<()> {
        let Value::Object(mut layer) = value else {
            bail!("expected a configuration mapping");
        };
        // Anchors are expanded per document. Definitions alone never start agents.
        if let Some(definitions) = layer.remove("harnesses") {
            let Value::Object(defs) = definitions else {
                bail!("expected a harnesses mapping");
            };
            for (id, value) in defs {
                check_name(&id)?;
                let entry: Entry = serde_json::from_value(value)
                    .with_context(|| format!("invalid harness {id}"))?;
                let (_, agent) = entry
                    .resolve(Some(id.clone()), &self.known)
                    .with_context(|| format!("invalid harness {id}"))?;
                self.known.insert(agent.harness);
            }
        }
        for (kind, entries) in layer {
            check_name(&kind)?;
            let group = self.groups.entry(kind.clone()).or_default();
            match entries {
                Value::Object(map) => {
                    for (name, entry) in map {
                        check_name(&name)?;
                        if entry.is_null() {
                            group.remove(&name);
                        } else {
                            let context = || format!("invalid entry {kind}.{name}");
                            let item: Entry =
                                serde_json::from_value(entry).with_context(context)?;
                            let (_, agent) = item
                                .resolve(Some(name.clone()), &self.known)
                                .with_context(context)?;
                            group.insert(name, agent);
                        }
                    }
                }
                Value::Array(list) => {
                    let mut seen = BTreeSet::new();
                    for (index, entry) in list.into_iter().enumerate() {
                        let context = || format!("invalid entry {kind}[{index}]");
                        let item: Entry = serde_json::from_value(entry).with_context(context)?;
                        let (name, agent) =
                            item.resolve(None, &self.known).with_context(context)?;
                        ensure!(seen.insert(name.clone()), "duplicate agent {kind}.{name}");
                        group.insert(name, agent);
                    }
                }
                _ => bail!("type {kind:?} must contain named entries or a list of commands"),
            }
        }
        Ok(())
    }
}
