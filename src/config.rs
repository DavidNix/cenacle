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
    executables: BTreeSet<String>,
    pub command: Invocation,
    pub review_command: Option<Invocation>,
    pub resume: Option<String>,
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
    fn resolve(self, kind: &str, key: Value, program: &Rc<Program>) -> Result<(String, Agent)> {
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
        let resume = self
            .resume
            .as_deref()
            .map(|cmd| Invocation::resume(cmd, "preview"))
            .transpose()?;
        let executable = command.executable()?;
        let inferred = self.harness.is_none();
        let harness = self.harness.unwrap_or_else(|| executable.to_owned());
        check_name(&harness)?;
        let mut executables = BTreeSet::new();
        for invocation in std::iter::once(&command)
            .chain(&review_command)
            .chain(&resume)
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
                harness,
                executables,
                command,
                review_command,
                resume: self.resume,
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

impl Config {
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let mut config = Self::default();
        let mut modules = Modules::new();
        if let Some(path) = explicit {
            ensure!(path.try_exists()?, "no configuration at {}", path.display());
            config.apply_file(path, &mut modules)?;
            return Ok(config);
        }
        let mut found = config.apply(&home_file()?, &mut modules)?;
        let home = env::home_dir();
        for dir in env::current_dir()?.ancestors() {
            if config.apply(&dir.join(".cenacle.lua"), &mut modules)? {
                found = true;
                break;
            }
            if dir.join(".git").try_exists()? || Some(dir) == home.as_deref() {
                break;
            }
        }
        ensure!(
            found,
            "no configuration found. Run 'cenacle init' or create .cenacle.lua"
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

    fn apply(&mut self, path: &Path, modules: &mut Modules) -> Result<bool> {
        if !path.try_exists()? {
            check_legacy(path)?;
            return Ok(false);
        }
        self.apply_file(path, modules)?;
        Ok(true)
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
        self.merge(&program).with_context(context)
    }

    fn merge(&mut self, program: &Rc<Program>) -> Result<()> {
        let layer = program
            .metadata()
            .as_object()
            .context("expected task types keyed by name")?;
        for (kind, entries) in layer {
            check_name(kind)?;
            let group = self.groups.entry(kind.clone()).or_default();
            let resolve = |key: Value, value: &Value| -> Result<(String, Agent)> {
                ensure!(
                    value.get("writes").is_none(),
                    "replace writes = true with concurrency = \"exclusive\" and omit writes = false"
                );
                let item: Entry = serde_json::from_value(value.clone())?;
                item.resolve(kind, key, program)
            };
            match entries {
                Value::Object(map) => {
                    for (name, entry) in map {
                        check_name(name)?;
                        if entry == false {
                            group.remove(name);
                        } else {
                            let (_, agent) = resolve(json!(name), entry)
                                .with_context(|| format!("invalid entry {kind}.{name}"))?;
                            group.insert(name.clone(), agent);
                        }
                    }
                }
                Value::Array(list) => {
                    let mut seen = BTreeSet::new();
                    for (index, entry) in list.iter().enumerate() {
                        let (name, agent) = resolve(json!(index + 1), entry)
                            .with_context(|| format!("invalid entry {kind}[{}]", index + 1))?;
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
