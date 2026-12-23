use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jsonc;

const BUILT_INS: [&str; 4] = ["codex", "claude", "agy", "opencode"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: Option<String>,
    harness: Option<String>,
    command: String,
    review_command: Option<String>,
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
    fn resolve(self, key: Option<String>) -> Result<(String, Agent)> {
        ensure!(
            key.is_none() || self.name.is_none(),
            "use name only for list entries"
        );
        let command = Invocation::parse(self.command)?;
        let review_command = self.review_command.map(Invocation::parse).transpose()?;
        let executable = command.executable()?;
        let inferred = self.harness.is_none();
        let harness = self.harness.unwrap_or_else(|| executable.to_owned());
        check_name(&harness)?;
        for invocation in std::iter::once(&command).chain(&review_command) {
            let exe = invocation.executable()?;
            ensure!(
                !BUILT_INS.contains(&exe) || exe == harness,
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
}

fn home_file() -> Result<PathBuf> {
    let home = env::home_dir().context("cannot determine home directory")?;
    Ok(home.join(".config/cenacle/config.jsonc"))
}

pub fn init() -> Result<()> {
    let path = home_file()?;
    fs::create_dir_all(path.parent().unwrap())?;
    let mut file =
        File::create_new(&path).with_context(|| format!("cannot create {}", path.display()))?;
    file.write_all(include_bytes!("../config.example.jsonc"))?;
    println!(
        "Created {}. Review the agent list before running council.",
        path.display()
    );
    Ok(())
}

impl Config {
    pub fn load() -> Result<Self> {
        let mut config = Self::default();
        let mut found = config.apply(&home_file()?)?;
        let home = env::home_dir();
        for dir in env::current_dir()?.ancestors() {
            if config.apply(&dir.join(".cenacle.jsonc"))? {
                found = true;
                break;
            }
            if dir.join(".git").try_exists()? || Some(dir) == home.as_deref() {
                break;
            }
        }
        ensure!(
            found,
            "no configuration found. Run 'cenacle init' or create .cenacle.jsonc"
        );
        Ok(config)
    }

    pub fn select(mut self, kind: &str, excluded: &[String], name: Option<&str>) -> Result<Group> {
        for id in excluded {
            ensure!(
                BUILT_INS.contains(&id.as_str())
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
            !excluded.contains(&agent.harness) && name.is_none_or(|wanted| key == wanted)
        });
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
        let content = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        self.merge(&content)
            .with_context(|| format!("invalid config {}", path.display()))?;
        Ok(true)
    }

    fn merge(&mut self, content: &str) -> Result<()> {
        let layer: BTreeMap<String, Value> = jsonc::parse(content)?;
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
                            let (_, agent) =
                                item.resolve(Some(name.clone())).with_context(context)?;
                            group.insert(name, agent);
                        }
                    }
                }
                Value::Array(list) => {
                    let mut seen = BTreeSet::new();
                    for (index, entry) in list.into_iter().enumerate() {
                        let context = || format!("invalid entry {kind}[{index}]");
                        let item: Entry = serde_json::from_value(entry).with_context(context)?;
                        let (name, agent) = item.resolve(None).with_context(context)?;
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
