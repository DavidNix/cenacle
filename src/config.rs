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
mod worktree;
use validate::Diagnostic;
pub use validate::validate;

const STARTER: &str = include_str!("starter.lua");

#[derive(Default, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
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

pub fn check_name(name: &str) -> Result<()> {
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
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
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
    #[cfg(test)]
    pub(crate) fn from_lua(source: &str) -> Result<Self> {
        let mut config = Self::default();
        let program = Program::load(json!({
            "path": "test.lua",
            "source": source,
            "modules": {},
        }))?;
        config.merge("test.lua", &program)?;
        if let Some(error) = config.diagnostics.first() {
            bail!("{}", error.message);
        }
        Ok(config)
    }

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
        let common_dir = worktree::linked_common_dir();
        for file in files {
            let path = file.display().to_string();
            config.files.push(path.clone());
            if let Err(error) = config.apply_file(&file, &mut modules, common_dir.as_deref()) {
                let mut issue = Diagnostic::error("invalid_config", format!("{error:#}"));
                issue.file = Some(path);
                config.diagnostics.push(issue);
                break;
            }
        }
        config
    }

    pub fn select(
        &mut self,
        kind: &str,
        selected: &BTreeSet<String>,
        resumes: &BTreeMap<String, String>,
    ) -> Result<Task> {
        let Some(task) = self.tasks.get_mut(kind) else {
            let names = self
                .tasks
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            bail!("unknown type {kind:?}. Configured types: {names}");
        };
        // Retain all configured names for diagnostics on subsequent types.
        let mut task = std::mem::take(task);
        let agents = &mut task.agents;
        for key in selected.iter().chain(resumes.keys()) {
            ensure!(
                agents.contains_key(key),
                "no eligible agent {kind}:{key} in the configuration"
            );
        }
        agents.retain(|key, _| {
            (selected.is_empty() || selected.contains(key))
                && (resumes.is_empty() || resumes.contains_key(key))
        });
        ensure!(!agents.is_empty(), "no eligible agents for {kind:?}");
        Ok(task)
    }

    fn apply_file(
        &mut self,
        file: &Path,
        modules: &mut Modules,
        common_dir: Option<&str>,
    ) -> Result<()> {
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
        let program = Program::load(json!({
            "path": file.to_string_lossy(), "source": source, "modules": modules,
            "workspace": { "git_common_dir": common_dir }
        }))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session;
    use proptest::prelude::*;

    fn spec_check_name(name: &str) -> bool {
        !name.is_empty()
            && !name.starts_with('-')
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
    }

    fn spec_check_model(model: &str) -> bool {
        !model.is_empty()
            && model.trim() == model
            && !model.starts_with('-')
            && !model.chars().any(char::is_control)
            && !model.contains("{session_id}")
            && !model.contains("{model}")
    }

    fn spec_check_skill_name(name: &str) -> bool {
        let check = |part: &str| !matches!(part, "." | "..") && spec_check_name(part);
        if let Some((plugin, skill)) = name.split_once(':') {
            check(plugin) && check(skill)
        } else {
            check(name)
        }
    }

    fn spec_check_session_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 256
            && !id.starts_with('-')
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    }

    fn arg_without_placeholders(blocked: &'static [&'static str]) -> impl Strategy<Value = String> {
        prop_oneof![
            3 => "[a-zA-Z0-9_./:'\"\\ $-]{0,16}",
            1 => any::<String>(),
        ]
        .prop_filter("no NUL or blocked placeholders", move |s| {
            !s.contains('\0') && blocked.iter().all(|p| !s.contains(p))
        })
    }

    fn executable_token(blocked: &'static [&'static str]) -> impl Strategy<Value = String> {
        arg_without_placeholders(blocked).prop_filter("valid executable", |s| {
            !s.trim().is_empty() && Path::new(s).file_name().is_some()
        })
    }

    fn model_candidate() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => "[a-zA-Z0-9][a-zA-Z0-9/'\"\\ #$;|_.-]{0,24}",
            1 => any::<String>(),
        ]
    }

    fn session_id_candidate() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => "[a-zA-Z0-9_.][a-zA-Z0-9_.-]{0,31}",
            1 => any::<String>(),
        ]
    }

    fn identifier() -> impl Strategy<Value = String> {
        "[a-zA-Z0-9][a-zA-Z0-9_.-]{0,10}"
    }

    fn lua_quote(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for ch in s.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\0' => out.push_str("\\0"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    fn render_task(
        skills: Option<&[String]>,
        prompt: Option<Option<&str>>,
        agents: &[(String, Option<String>)],
    ) -> String {
        let mut body = Vec::new();
        if let Some(skills) = skills {
            let items: Vec<String> = skills.iter().map(|s| lua_quote(s)).collect();
            body.push(format!("skills = {{{}}}", items.join(", ")));
        }
        if let Some(prompt) = prompt {
            match prompt {
                Some(text) => body.push(format!("prompt = {}", lua_quote(text))),
                None => body.push("prompt = false".to_owned()),
            }
        }
        let mut entries = Vec::new();
        for (name, cmd) in agents {
            match cmd {
                Some(cmd) => entries.push(format!(
                    "{{ name = {}, command = {} }}",
                    lua_quote(name),
                    lua_quote(cmd)
                )),
                None => entries.push(format!("[{}] = false", lua_quote(name))),
            }
        }
        if body.is_empty() && agents.iter().all(|(_, c)| c.is_some()) {
            format!("{{ {} }}", entries.join(", "))
        } else if agents.iter().any(|(_, c)| c.is_none()) {
            let keyed: Vec<String> = agents
                .iter()
                .map(|(name, cmd)| match cmd {
                    Some(cmd) => {
                        format!("[{}] = {{ command = {} }}", lua_quote(name), lua_quote(cmd))
                    }
                    None => format!("[{}] = false", lua_quote(name)),
                })
                .collect();
            body.push(format!("agents = {{ {} }}", keyed.join(", ")));
            format!("{{ {} }}", body.join(", "))
        } else {
            body.push(format!("agents = {{ {} }}", entries.join(", ")));
            format!("{{ {} }}", body.join(", "))
        }
    }

    fn merge_layers(home_lua: &str, project_lua: &str) -> Result<Config> {
        let mut config = Config::default();
        let home = Program::load(json!({"path": "home.lua", "source": home_lua, "modules": {}}))?;
        config.merge("home.lua", &home)?;
        let project =
            Program::load(json!({"path": "project.lua", "source": project_lua, "modules": {}}))?;
        config.merge("project.lua", &project)?;
        if let Some(error) = config.diagnostics.first() {
            bail!("{}", error.message);
        }
        Ok(config)
    }

    fn agy_recipe() -> &'static str {
        let reference = include_str!("../skills/cenacle/references/commands.md");
        reference
            .split_once("`commands/agy.lua`")
            .unwrap()
            .1
            .split_once("```lua\n")
            .unwrap()
            .1
            .split_once("\n```")
            .unwrap()
            .0
    }

    fn valid_git_dir() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => "[a-zA-Z0-9/'\"\\ $;|_.?\\[\\]()-]{1,40}",
            1 => any::<String>().prop_filter("nonempty safe bytes", |s| {
                !s.is_empty() && s.bytes().all(|b| b >= 32 && b != 127 && b != b'*')
            }),
        ]
        .prop_filter("no command placeholders", |s| {
            !s.is_empty()
                && s.bytes().all(|b| b >= 32 && b != 127 && b != b'*')
                && !s.contains("{model}")
                && !s.contains("{session_id}")
        })
    }

    fn unsafe_git_dir() -> impl Strategy<Value = String> {
        (
            "[a-zA-Z0-9/_-]{0,10}",
            prop_oneof![(0u8..32).prop_map(|b| b as char), Just('\x7f'), Just('*'),],
            "[a-zA-Z0-9/_-]{0,10}",
        )
            .prop_map(|(prefix, bad, suffix)| format!("{prefix}{bad}{suffix}"))
    }

    proptest! {
        #[test]
        fn bind_model_preserves_arity_slot_and_shlex_round_trip(
            exe in executable_token(&["{model}"]),
            prefix in prop::collection::vec(arg_without_placeholders(&["{model}"]), 0..=4),
            suffix in prop::collection::vec(arg_without_placeholders(&["{model}"]), 0..=4),
            model in model_candidate(),
        ) {
            let mut argv = vec![exe];
            argv.extend(prefix.clone());
            argv.push("{model}".to_owned());
            argv.extend(suffix);
            let template = shlex::try_join(argv.iter().map(String::as_str)).unwrap();
            let mut inv = Invocation::parse(template).unwrap();
            prop_assert!(inv.has_model());
            let expected_len = inv.argv.len();
            let slot = 1 + prefix.len();
            if check_model(&model).is_ok() {
                inv.bind_model(&model).unwrap();
                prop_assert_eq!(inv.argv.len(), expected_len);
                prop_assert_eq!(&inv.argv[slot], &model);
                prop_assert_eq!(shlex::split(&inv.command), Some(inv.argv));
            }
        }

        #[test]
        fn resume_bind_and_model_override_preserve_arity_and_shlex_round_trip(
            exe in executable_token(&["{session_id}", "{model}"]),
            prefix in prop::collection::vec(arg_without_placeholders(&["{session_id}", "{model}"]), 0..=3),
            middle in prop::collection::vec(arg_without_placeholders(&["{session_id}", "{model}"]), 0..=3),
            suffix in prop::collection::vec(arg_without_placeholders(&["{session_id}", "{model}"]), 0..=3),
            has_model in any::<bool>(),
            model_before_id in any::<bool>(),
            id in session_id_candidate(),
            model in model_candidate(),
        ) {
            let mut argv = vec![exe];
            argv.extend(prefix.clone());
            let (id_slot, model_slot) = if has_model && model_before_id {
                let m = argv.len();
                argv.push("{model}".to_owned());
                argv.extend(middle);
                let s = argv.len();
                argv.push("{session_id}".to_owned());
                (s, Some(m))
            } else if has_model {
                let s = argv.len();
                argv.push("{session_id}".to_owned());
                argv.extend(middle);
                let m = argv.len();
                argv.push("{model}".to_owned());
                (s, Some(m))
            } else {
                let s = argv.len();
                argv.push("{session_id}".to_owned());
                (s, None)
            };
            argv.extend(suffix);
            let template = shlex::try_join(argv.iter().map(String::as_str)).unwrap();
            let resume = Resume::parse(template).unwrap();
            let expected_len = resume.template.argv.len();
            if session::check_id(&id).is_ok() {
                let mut bound = resume.bind(&id).unwrap();
                prop_assert_eq!(bound.argv.len(), expected_len);
                prop_assert_eq!(&bound.argv[id_slot], &id);
                prop_assert_eq!(shlex::split(&bound.command), Some(bound.argv.clone()));
                if let Some(m_slot) = model_slot && check_model(&model).is_ok() {
                    bound.bind_model(&model).unwrap();
                    prop_assert_eq!(bound.argv.len(), expected_len);
                    prop_assert_eq!(&bound.argv[id_slot], &id);
                    prop_assert_eq!(&bound.argv[m_slot], &model);
                    prop_assert_eq!(shlex::split(&bound.command), Some(bound.argv));
                }
            } else {
                prop_assert!(resume.bind(&id).is_err());
            }
        }

        #[test]
        fn validators_enforce_exact_character_and_structure_rules(
            s in prop_oneof![
                2 => any::<String>(),
                1 => "[a-zA-Z0-9_:./ \\t\\n\\r-]{0,30}",
            ]
        ) {
            prop_assert_eq!(
                check_name(&s).is_ok(),
                spec_check_name(&s),
                "check_name({:?})",
                s
            );
            prop_assert_eq!(
                check_model(&s).is_ok(),
                spec_check_model(&s),
                "check_model({:?})",
                s
            );
            prop_assert_eq!(
                check_skill_name(&s).is_ok(),
                spec_check_skill_name(&s),
                "check_skill_name({:?})",
                s
            );
            prop_assert_eq!(
                session::check_id(&s).is_ok(),
                spec_check_session_id(&s),
                "check_id({:?})",
                s
            );
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn agy_git_permission_escapes_valid_paths_and_rejects_unsafe_bytes(
            good in valid_git_dir(),
            bad in unsafe_git_dir(),
        ) {
            let source = r#"local agy = require("commands.agy")
            return {
                review = { agy { name = "neon" } },
                build = { agy { name = "orchestrator", mode = "auto" } },
            }"#;
            let modules = json!({ "commands.agy": agy_recipe() });

            let program = Program::load(json!({
                "path": "test.lua",
                "source": source,
                "modules": modules,
                "workspace": { "git_common_dir": good },
            }))
            .unwrap();
            let mut config = Config::default();
            config.merge("test.lua", &program).unwrap();
            let expected_settings = json!({
                "toolPermission": "proceed-in-sandbox",
                "permissions": { "allow": ["read_file(.git)", format!("read_file({good})")] },
            });
            for (task, name, mode) in [
                ("review", "neon", "plan"),
                ("build", "orchestrator", "auto"),
            ] {
                let cmd = config.tasks[task].agents[name].command.command.clone();
                let inv = Invocation::parse(cmd).unwrap();
                prop_assert!(inv.argv.contains(&"--sandbox".to_owned()));
                let mode_idx = inv.argv.iter().position(|a| a == "--mode").unwrap() + 1;
                prop_assert_eq!(&inv.argv[mode_idx], mode);
                prop_assert_eq!(
                    inv.argv.contains(&"--disable-slash-commands".to_owned()),
                    mode != "plan"
                );
                let settings_idx = inv.argv.iter().position(|a| a == "--settings").unwrap() + 1;
                let parsed: Value = serde_json::from_str(&inv.argv[settings_idx]).unwrap();
                prop_assert_eq!(parsed, expected_settings.clone());
            }

            let err = Program::load(json!({
                "path": "test.lua",
                "source": source,
                "modules": modules,
                "workspace": { "git_common_dir": bad },
            }));
            let msg = err.err().expect("unsafe git dir must fail").to_string();
            prop_assert!(msg.contains("unsafe Git directory"), "{msg}");
        }

        #[test]
        fn config_merge_is_order_independent_and_scopes_overrides_and_guidance(
            task_names in prop::collection::btree_set(identifier(), 1..=3),
            agent_pool in prop::collection::btree_set(identifier(), 1..=4),
            shuffle_seed in any::<u64>(),
            override_flags in prop::collection::vec(0u8..=2, 0..=12),
            guidance_flags in prop::collection::vec(0u8..=3, 0..=3),
        ) {
            let tasks: Vec<String> = task_names.into_iter().collect();
            let pool: Vec<String> = agent_pool.into_iter().collect();
            let mut home_parts = Vec::new();
            let mut project_parts = Vec::new();
            let mut shuffled_home_parts = Vec::new();
            let mut expected_agents: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
            let mut expected_guidance: BTreeMap<String, Guidance> = BTreeMap::new();

            for (ti, task) in tasks.iter().enumerate() {
                let mut home_entries = Vec::new();
                let mut project_entries = Vec::new();
                let mut expected_task_agents = BTreeMap::new();

                for (ai, name) in pool.iter().enumerate() {
                    let home_cmd = format!("tool-{ti}-{ai} --home");
                    home_entries.push((name.clone(), Some(home_cmd.clone())));
                    expected_task_agents.insert(name.clone(), home_cmd);

                    let flag = override_flags.get(ti * 4 + ai).copied().unwrap_or(0);
                    match flag {
                        1 => {
                            let proj_cmd = format!("tool-{ti}-{ai} --project");
                            project_entries.push((name.clone(), Some(proj_cmd.clone())));
                            expected_task_agents.insert(name.clone(), proj_cmd);
                        }
                        2 => {
                            project_entries.push((name.clone(), None));
                            expected_task_agents.remove(name);
                        }
                        _ => {}
                    }
                }

                let mut shuffled_entries = home_entries.clone();
                if shuffled_entries.len() > 1 {
                    let rot = (shuffle_seed as usize + ti) % shuffled_entries.len();
                    shuffled_entries.rotate_left(rot);
                    shuffled_entries.reverse();
                }

                let home_skills = vec![format!("skill-{ti}")];
                let home_prompt = format!("home prompt {ti}");
                let gflag = guidance_flags.get(ti).copied().unwrap_or(0);
                let (proj_skills, proj_prompt, final_guidance) = match gflag {
                    // Override skills and prompt, leave agents empty (or keep project edits).
                    1 => {
                        let ps = vec![format!("proj-skill-{ti}")];
                        let pp = format!("proj prompt {ti}");
                        (
                            Some(ps.clone()),
                            Some(Some(pp.clone())),
                            Guidance {
                                prompt: Some(pp),
                                skills: ps,
                            },
                        )
                    }
                    // Clear both skills and prompt.
                    2 => (
                        Some(Vec::new()),
                        Some(None),
                        Guidance {
                            prompt: None,
                            skills: Vec::new(),
                        },
                    ),
                    // Override only skills, preserve prompt.
                    3 => {
                        let ps = vec![format!("only-skill-{ti}")];
                        (
                            Some(ps.clone()),
                            None,
                            Guidance {
                                prompt: Some(home_prompt.clone()),
                                skills: ps,
                            },
                        )
                    }
                    // Omit guidance in project, preserve home guidance.
                    _ => (
                        None,
                        None,
                        Guidance {
                            prompt: Some(home_prompt.clone()),
                            skills: home_skills.clone(),
                        },
                    ),
                };

                home_parts.push(format!(
                    "[{}] = {}",
                    lua_quote(task),
                    render_task(Some(&home_skills), Some(Some(&home_prompt)), &home_entries)
                ));
                shuffled_home_parts.push(format!(
                    "[{}] = {}",
                    lua_quote(task),
                    render_task(
                        Some(&home_skills),
                        Some(Some(&home_prompt)),
                        &shuffled_entries
                    )
                ));
                let proj_prompt_ref = proj_prompt.as_ref().map(|p| p.as_deref());
                project_parts.push(format!(
                    "[{}] = {}",
                    lua_quote(task),
                    render_task(proj_skills.as_deref(), proj_prompt_ref, &project_entries)
                ));
                expected_agents.insert(task.clone(), expected_task_agents);
                expected_guidance.insert(task.clone(), final_guidance);
            }

            let home_lua = format!("return {{ {} }}", home_parts.join(", "));
            let shuffled_home_lua = format!("return {{ {} }}", shuffled_home_parts.join(", "));
            let project_lua = format!("return {{ {} }}", project_parts.join(", "));

            let merged = merge_layers(&home_lua, &project_lua).unwrap();
            let merged_shuffled = merge_layers(&shuffled_home_lua, &project_lua).unwrap();

            for task in &tasks {
                let actual: BTreeMap<String, String> = merged.tasks[task]
                    .agents
                    .iter()
                    .map(|(k, a)| (k.clone(), a.command.command.clone()))
                    .collect();
                let actual_shuffled: BTreeMap<String, String> = merged_shuffled.tasks[task]
                    .agents
                    .iter()
                    .map(|(k, a)| (k.clone(), a.command.command.clone()))
                    .collect();
                prop_assert_eq!(&actual, &expected_agents[task]);
                prop_assert_eq!(&actual_shuffled, &actual);
                prop_assert_eq!(&merged.tasks[task].guidance, &expected_guidance[task]);
                prop_assert_eq!(
                    &merged_shuffled.tasks[task].guidance,
                    &expected_guidance[task]
                );
            }
        }
    }
}
