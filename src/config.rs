use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::lua::{Hooks, Program};

mod validate;
use validate::Diagnostic;
pub use validate::validate;

const STARTER: &str = include_str!("starter.lua");

#[derive(Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Concurrency {
    #[default]
    Parallel,
    Exclusive,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: Option<String>,
    harness: Option<String>,
    command: String,
    review_command: Option<String>,
    resume: Option<String>,
    #[serde(default)]
    input: bool,
    #[serde(default)]
    output: bool,
    sample_events: Option<Vec<Value>>,
    #[serde(default)]
    review_files: BTreeMap<String, String>,
    instructions: Option<String>,
    #[serde(default)]
    concurrency: Concurrency,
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

// Keep the parsed template so validation and dispatch inspect the same argv.
// The ID can replace only one whole argument after the executable.
pub struct Resume {
    pub template: Invocation,
    slot: usize,
}

impl Resume {
    fn parse(command: String) -> Result<Self> {
        let template = Invocation::parse(command)?;
        let slot = template
            .argv
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, arg)| *arg == "{session_id}")
            .map(|(i, _)| i)
            .context("resume requires a standalone {session_id} argument")?;
        ensure!(
            template.command.matches("{session_id}").count() == 1
                && template
                    .argv
                    .iter()
                    .filter(|arg| *arg == "{session_id}")
                    .count()
                    == 1,
            "resume requires exactly one {{session_id}}"
        );
        Ok(Self { template, slot })
    }

    pub fn bind(&self, id: &str) -> Result<Invocation> {
        crate::session::check_id(id)?;
        let mut argv = self.template.argv.clone();
        argv[self.slot] = id.to_owned();
        Ok(Invocation {
            command: self.template.command.replace("{session_id}", id),
            argv,
        })
    }
}

pub struct Agent {
    file: String,
    sample_events: Option<Vec<Value>>,
    pub harness: String,
    executables: BTreeSet<String>,
    pub command: Invocation,
    pub review_command: Option<Invocation>,
    pub resume: Option<Resume>,
    pub input: bool,
    pub output: bool,
    pub hooks: Option<Hooks>,
    pub review_files: BTreeMap<String, String>,
    pub instructions: Option<String>,
    pub concurrency: Concurrency,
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
    fn resolve(
        self,
        file: &str,
        kind: &str,
        key: Value,
        program: &Rc<Program>,
    ) -> Result<(String, Agent)> {
        ensure!(
            !key.is_string() || self.name.is_none(),
            "use name only for list entries"
        );
        let command = Invocation::parse(self.command)?;
        let review_command = self.review_command.map(Invocation::parse).transpose()?;
        for filename in self.review_files.keys() {
            ensure!(
                Path::new(filename)
                    .file_name()
                    .is_some_and(|part| part == filename.as_str()),
                "review_files requires a simple filename"
            );
        }
        ensure!(
            self.resume.is_none() || self.output,
            "resume requires a Lua output hook"
        );
        if let Some(events) = &self.sample_events {
            ensure!(
                self.output && !events.is_empty(),
                "sample_events requires an output hook and a nonempty event list"
            );
        }
        let resume = self.resume.map(Resume::parse).transpose()?;
        let executable = command.executable()?;
        let inferred = self.harness.is_none();
        let harness = self.harness.unwrap_or_else(|| executable.to_owned());
        check_name(&harness)?;
        let mut executables = BTreeSet::new();
        for invocation in std::iter::once(&command)
            .chain(&review_command)
            .chain(resume.as_ref().map(|r| &r.template))
        {
            let exe = invocation.executable()?;
            executables.insert(exe.to_owned());
            ensure!(
                !inferred || exe == executable,
                "set harness explicitly when using different wrapper programs"
            );
        }
        let name = key
            .as_str()
            .map(str::to_owned)
            .or(self.name)
            .unwrap_or_else(|| harness.clone());
        let hooks = (self.input || self.output).then(|| program.hooks(kind, key));
        check_name(&name)?;
        Ok((
            name,
            Agent {
                file: file.to_owned(),
                sample_events: self.sample_events,
                harness,
                executables,
                command,
                review_command,
                resume,
                hooks,
                input: self.input,
                output: self.output,
                review_files: self.review_files,
                instructions: self.instructions,
                concurrency: self.concurrency,
            },
        ))
    }
}

type Group = BTreeMap<String, Agent>;

#[derive(Default)]
pub struct Config {
    groups: BTreeMap<String, Group>,
    files: Vec<String>,
    diagnostics: Vec<Diagnostic>,
}

fn home_file() -> Result<PathBuf> {
    let home = env::home_dir().context("cannot determine home directory")?;
    Ok(home.join(".config/cenacle/config.lua"))
}

fn check_legacy(path: &Path) -> Result<()> {
    for ext in ["yaml", "yml", "jsonc"] {
        let existing = path.with_extension(ext);
        ensure!(
            !existing.try_exists()?,
            "migrate {} to {}. See the cenacle skill configuration guide",
            existing.display(),
            path.display()
        );
    }
    Ok(())
}

pub fn init() -> Result<()> {
    let path = home_file()?;
    let modules = path.parent().unwrap().join("harnesses");
    check_legacy(&path)?;
    fs::create_dir_all(path.parent().unwrap())?;
    if let Ok(meta) = modules.symlink_metadata() {
        ensure!(
            meta.is_dir(),
            "expected a real directory at {}",
            modules.display()
        );
    }
    let mut file =
        File::create_new(&path).with_context(|| format!("cannot create {}", path.display()))?;
    if let Err(error) =
        fs::create_dir_all(&modules).and_then(|()| file.write_all(STARTER.as_bytes()))
    {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(error).context("initializing configuration");
    }
    println!(
        "Created {}. Add your agents before running council. Reusable modules go in {}.",
        path.display(),
        modules.display()
    );
    Ok(())
}

// Bound source data before passing it to the memory-limited VM. Only ordinary
// Lua files directly inside harnesses/ can be addressed by require.
const SOURCE_LIMIT: u64 = 1024 * 1024;
type Modules = BTreeMap<String, String>;

fn read_source(path: &Path, remaining: &mut u64) -> Result<String> {
    ensure!(
        path.metadata()?.is_file(),
        "expected a file at {}",
        path.display()
    );
    let mut text = String::new();
    File::open(path)?
        .take(*remaining + 1)
        .read_to_string(&mut text)
        .with_context(|| format!("reading {}", path.display()))?;
    *remaining = remaining
        .checked_sub(text.len() as u64)
        .context("configuration and modules exceed 1 MiB")?;
    Ok(text)
}

fn load_modules(dir: &Path, modules: &mut Modules, remaining: &mut u64) -> Result<()> {
    match dir.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
        Ok(meta) => ensure!(
            meta.is_dir(),
            "expected a real directory at {}",
            dir.display()
        ),
    }
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        if path.extension().is_none_or(|ext| ext != "lua") {
            continue;
        }
        ensure!(
            item.file_type()?.is_file(),
            "expected a regular module at {}",
            path.display()
        );
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("invalid module filename")?;
        check_name(id)?;
        let name = format!("harnesses.{id}");
        ensure!(
            modules.len() < 256 || modules.contains_key(&name),
            "too many harness modules"
        );
        modules.insert(name, read_source(&path, remaining)?);
    }
    Ok(())
}

fn discover(explicit: Option<&Path>) -> Result<Vec<PathBuf>> {
    if let Some(path) = explicit {
        ensure!(path.try_exists()?, "no configuration at {}", path.display());
        return Ok(vec![path.to_owned()]);
    }
    let mut files = Vec::new();
    let personal = home_file()?;
    if personal.try_exists()? {
        files.push(personal);
    } else {
        check_legacy(&personal)?;
    }
    let home = env::home_dir();
    for dir in env::current_dir()?.ancestors() {
        let project = dir.join(".cenacle.lua");
        if project.try_exists()? {
            files.push(project);
            break;
        }
        check_legacy(&project)?;
        if dir.join(".git").try_exists()? || Some(dir) == home.as_deref() {
            break;
        }
    }
    ensure!(
        !files.is_empty(),
        "no configuration found. Run 'cenacle init' or create .cenacle.lua"
    );
    Ok(files)
}

impl Config {
    // Council and validate share one loader. Never dispatch a partial roster.
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let config = Self::read(explicit);
        if let Some(error) = config.diagnostics.first() {
            bail!("{}", error.message);
        }
        Ok(config)
    }

    fn read(explicit: Option<&Path>) -> Self {
        let mut config = Self::default();
        let files = match discover(explicit) {
            Ok(files) => files,
            Err(error) => {
                let mut issue = Diagnostic::error("config_discovery", format!("{error:#}"));
                issue.file = explicit.map(|path| path.display().to_string());
                config.diagnostics.push(issue);
                return config;
            }
        };
        let mut modules = Modules::new();
        for file in files {
            let path = file.display().to_string();
            config.files.push(path.clone());
            if let Err(error) = config.apply_file(&file, &mut modules) {
                let mut issue = Diagnostic::error("invalid_config", format!("{error:#}"));
                issue.file = Some(path);
                config.diagnostics.push(issue);
                break;
            }
        }
        config
    }

    pub fn select(
        mut self,
        kind: &str,
        excluded: &[String],
        name: Option<&str>,
        resumes: &BTreeMap<String, String>,
    ) -> Result<Group> {
        // The parent may run a harness absent from every task type.
        for id in excluded {
            check_name(id).with_context(|| format!("invalid value for --from: {id:?}"))?;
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
                && !excluded.iter().any(|id| agent.executables.contains(id))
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
        if agents.len() > 1
            && let Some((name, _)) = agents
                .iter()
                .find(|(_, agent)| agent.concurrency == Concurrency::Exclusive)
        {
            let hint = if resumes.is_empty() {
                "choose one with --agent NAME"
            } else {
                "resume that agent separately"
            };
            bail!(
                "multiple agents selected but {kind}.{name} requires exclusive access to this council. {hint}"
            );
        }
        Ok(agents)
    }

    fn apply_file(&mut self, file: &Path, modules: &mut Modules) -> Result<()> {
        let context = || format!("invalid config {}", file.display());
        let mut remaining = SOURCE_LIMIT;
        let source = read_source(file, &mut remaining).with_context(context)?;
        let dir = file.parent().unwrap_or(Path::new(".")).join("harnesses");
        load_modules(&dir, modules, &mut remaining).with_context(context)?;
        ensure!(
            source.len() + modules.values().map(String::len).sum::<usize>()
                <= SOURCE_LIMIT as usize,
            "invalid config {}: configuration and modules exceed 1 MiB",
            file.display()
        );
        let program = Program::load(
            json!({"path":file.to_string_lossy(), "source":source, "modules":modules}),
        )
        .with_context(context)?;
        self.merge(&file.to_string_lossy(), &program)
            .with_context(context)
    }

    fn merge(&mut self, file: &str, program: &Rc<Program>) -> Result<()> {
        let layer = program
            .metadata()
            .as_object()
            .context("expected task types keyed by name")?;
        for (kind, entries) in layer {
            check_name(kind)?;
            let group = self.groups.entry(kind.clone()).or_default();
            let mut seen = BTreeSet::new();
            let mut insert = |key: Value, value: &Value| -> Result<()> {
                if let Some(name) = key.as_str() {
                    check_name(name)?;
                    // A tombstone or invalid replacement masks the inherited executable.
                    group.remove(name);
                    if value == false {
                        return Ok(());
                    }
                }
                ensure!(
                    value.get("writes").is_none(),
                    "replace writes = true with concurrency = \"exclusive\" and omit writes = false"
                );
                let item: Entry = serde_json::from_value(value.clone())?;
                let (name, agent) = item.resolve(file, kind, key, program)?;
                ensure!(seen.insert(name.clone()), "duplicate agent {kind}.{name}");
                group.insert(name, agent);
                Ok(())
            };
            let mut record = |name: &str, err: anyhow::Error| {
                let message =
                    format!("invalid config {file}: invalid entry {kind}.{name}: {err:#}");
                self.diagnostics
                    .push(Diagnostic::error("invalid_entry", message).at(file, kind, name));
            };
            match entries {
                Value::Object(map) => {
                    for (name, entry) in map {
                        if let Err(e) = insert(json!(name), entry) {
                            record(name, e);
                        }
                    }
                }
                Value::Array(list) => {
                    for (index, entry) in list.iter().enumerate() {
                        if let Err(e) = insert(json!(index + 1), entry) {
                            let position = format!("[{}]", index + 1);
                            record(entry["name"].as_str().unwrap_or(&position), e);
                        }
                    }
                }
                _ => bail!("type {kind:?} must contain named entries or a list of commands"),
            }
        }
        Ok(())
    }
}
