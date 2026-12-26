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
    model: Option<String>,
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
            argv.first()
                .is_some_and(|s| !s.trim().is_empty() && Path::new(s).file_name().is_some()),
            "missing executable in command"
        );
        let mut slots = argv
            .iter()
            .enumerate()
            .filter(|(_, arg)| arg.contains("{model}"));
        if let Some((index, arg)) = slots.next() {
            ensure!(
                index > 0 && arg == "{model}" && slots.next().is_none(),
                "use a single standalone {{model}} argument after the executable"
            );
        }
        Ok(Self { command, argv })
    }

    pub fn has_model(&self) -> bool {
        self.argv.iter().any(|arg| arg == "{model}")
    }

    // Bind after splitting so a model name can never introduce another flag.
    pub fn bind_model(&mut self, model: &str) -> Result<()> {
        if let Some(arg) = self.argv.iter_mut().find(|arg| *arg == "{model}") {
            model.clone_into(arg);
            self.command = shlex::try_join(self.argv.iter().map(String::as_str))?;
        }
        Ok(())
    }
}

pub fn check_model(model: &str) -> Result<()> {
    ensure!(
        !model.is_empty()
            && model.trim() == model
            && !model.starts_with('-')
            && !model.chars().any(char::is_control)
            && !model.contains("{session_id}")
            && !model.contains("{model}"),
        "expected a nonempty model ID without leading hyphens, surrounding whitespace, control characters or placeholders"
    );
    Ok(())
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
    pub model: Option<String>,
    sample_events: Option<Vec<Value>>,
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
    fn resolve(self, file: &str, kind: &str, key: Value, program: &Rc<Program>) -> Result<Agent> {
        ensure!(
            !key.is_string() || self.name.is_none(),
            "use either a keyed entry or a named array entry"
        );
        if let Some(model) = &self.model {
            check_model(model)?;
        }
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
        let uses_model = command.has_model()
            || review_command.as_ref().is_some_and(Invocation::has_model)
            || resume.as_ref().is_some_and(|r| r.template.has_model());
        ensure!(
            uses_model == self.model.is_some(),
            "configure a model default and a standalone {{model}} argument together"
        );
        // Keep the original Lua array index or map key for closures. Selection
        // and merging always use the explicit name, even after reordering.
        let hooks = (self.input || self.output).then(|| program.hooks(kind, key));
        Ok(Agent {
            file: file.to_owned(),
            model: self.model,
            sample_events: self.sample_events,
            command,
            review_command,
            resume,
            hooks,
            input: self.input,
            output: self.output,
            review_files: self.review_files,
            instructions: self.instructions,
            concurrency: self.concurrency,
        })
    }
}

#[derive(Default)]
pub struct Task {
    pub agents: BTreeMap<String, Agent>,
    pub guidance: Guidance,
}

// Only the parent sees this metadata, and only when previewing a task.
#[derive(Default, Serialize)]
pub struct Guidance {
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skills: Vec<String>,
}

impl Guidance {
    fn apply(&mut self, field: &str, value: &Value) -> Result<()> {
        match field {
            "prompt" if value == false => self.prompt = None,
            "prompt" => {
                let text = value
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .context("expected a nonempty string or false")?;
                self.prompt = Some(text.to_owned());
            }
            // Lua represents both an empty list and an empty map as {}.
            "skills" if value.as_object().is_some_and(|m| m.is_empty()) => self.skills.clear(),
            "skills" => {
                let skills = value
                    .as_array()
                    .context("expected an array of skill names")?;
                let mut seen = BTreeSet::new();
                let mut names = Vec::with_capacity(skills.len());
                for (index, item) in skills.iter().enumerate() {
                    let name = item
                        .as_str()
                        .with_context(|| format!("expected a skill name at index {}", index + 1))?;
                    check_skill_name(name)
                        .with_context(|| format!("invalid skill at index {}", index + 1))?;
                    ensure!(seen.insert(name), "duplicate skill {name:?}");
                    names.push(name.to_owned());
                }
                self.skills = names;
            }
            _ => bail!("unknown task field, expected agents, prompt or skills"),
        }
        Ok(())
    }
}

// Parents resolve installed skills by name, including plugin-qualified names.
fn check_skill_name(name: &str) -> Result<()> {
    let check = |part: &str| {
        ensure!(!matches!(part, "." | ".."), "expected a skill name");
        check_name(part)
    };
    if let Some((plugin, skill)) = name.split_once(':') {
        check(plugin)?;
        check(skill)
    } else {
        check(name)
    }
}

#[derive(Default)]
pub struct Config {
    tasks: BTreeMap<String, Task>,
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
    let modules = path.parent().unwrap().join("commands");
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
// Lua files directly inside commands/ can be addressed by require.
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
        let name = format!("commands.{id}");
        ensure!(
            modules.len() < 256 || modules.contains_key(&name),
            "too many command modules"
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
    ) -> Result<Task> {
        // The caller can be external to the configured roster.
        for id in excluded {
            check_name(id).with_context(|| format!("invalid value for --from: {id:?}"))?;
        }
        let mut task = self.tasks.remove(kind).with_context(|| {
            let names = self
                .tasks
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            format!("unknown type {kind:?}. Configured types: {names}")
        })?;
        let agents = &mut task.agents;
        agents.retain(|key, _| {
            !excluded.contains(key)
                && name.is_none_or(|wanted| key == wanted)
                && (resumes.is_empty() || resumes.contains_key(key))
        });
        for key in resumes.keys() {
            ensure!(
                agents.contains_key(key),
                "no eligible agent {key:?} to resume for {kind:?}"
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
        Ok(task)
    }

    fn apply_file(&mut self, file: &Path, modules: &mut Modules) -> Result<()> {
        let context = || format!("invalid config {}", file.display());
        let mut remaining = SOURCE_LIMIT;
        let source = read_source(file, &mut remaining).with_context(context)?;
        let dir = file.parent().unwrap_or(Path::new(".")).join("commands");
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
        for (kind, spec) in layer {
            check_name(kind)?;
            let task = self.tasks.entry(kind.clone()).or_default();
            let fields = spec.as_object().context("expected a task table")?;
            for (field, value) in fields {
                if field != "agents"
                    && let Err(err) = task.guidance.apply(field, value)
                {
                    let message = format!("invalid config {file}: {kind}.{field}: {err:#}");
                    self.diagnostics.push(
                        Diagnostic::error("invalid_task", message)
                            .at(file, kind, None)
                            .with_field(field),
                    );
                }
            }
            let entries = fields.get("agents").context("missing agents in task")?;
            let group = &mut task.agents;
            let mut seen = BTreeSet::new();
            let mut insert = |key: Value, name: Option<&str>, value: &Value| -> Result<()> {
                let name = name.context("array entries require an explicit agent name (string)")?;
                check_name(name)?;
                ensure!(
                    seen.insert(name.to_owned()),
                    "duplicate agent {kind}.{name}"
                );
                // A removal or invalid replacement masks the inherited command.
                group.remove(name);
                if key.is_string() && value == false {
                    return Ok(());
                }
                ensure!(
                    value.get("writes").is_none(),
                    "replace writes = true with concurrency = \"exclusive\" and omit writes = false"
                );
                let item = Entry::deserialize(value)?;
                let agent = item.resolve(file, kind, key, program)?;
                group.insert(name.to_owned(), agent);
                Ok(())
            };
            match entries {
                Value::Object(map) => {
                    for (name, entry) in map {
                        if let Err(err) = insert(json!(name), Some(name), entry) {
                            let message = format!(
                                "invalid config {file}: invalid entry {kind}.{name}: {err:#}"
                            );
                            self.diagnostics
                                .push(Diagnostic::error("invalid_entry", message).at(
                                    file,
                                    kind,
                                    Some(name),
                                ));
                        }
                    }
                }
                Value::Array(list) => {
                    for (i, entry) in list.iter().enumerate() {
                        let index = i + 1;
                        let name = entry.get("name").and_then(Value::as_str);
                        if let Err(err) = insert(json!(index), name, entry) {
                            let label = name.map(|n| format!(" ({n})")).unwrap_or_default();
                            let message = format!(
                                "invalid config {file}: invalid entry {kind}[{index}]{label}: {err:#}"
                            );
                            let mut issue =
                                Diagnostic::error("invalid_entry", message).at(file, kind, name);
                            issue.index = Some(index);
                            self.diagnostics.push(issue);
                        }
                    }
                }
                _ => bail!("type {kind:?} must contain named entries or a list of commands"),
            }
        }
        Ok(())
    }
}
