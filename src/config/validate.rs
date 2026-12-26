//! Offline validation of the merged roster. No agent process is started.
use std::collections::BTreeMap;
use std::env;
use std::path::Path;
use std::process::ExitCode;

use anyhow::Result;
use serde::Serialize;

use super::{Agent, Config, Invocation};
use crate::session;

#[derive(Serialize)]
pub(super) struct Diagnostic {
    severity: &'static str,
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) file: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<String>,
    pub(super) message: String,
}

impl Diagnostic {
    pub(super) fn error(code: &'static str, message: String) -> Self {
        Self {
            severity: "error",
            code,
            file: None,
            kind: None,
            agent: None,
            index: None,
            field: None,
            message,
        }
    }

    fn warning(code: &'static str, message: &str) -> Self {
        Self {
            severity: "warning",
            ..Self::error(code, message.to_owned())
        }
    }

    pub(super) fn at(mut self, file: &str, kind: &str, agent: Option<&str>) -> Self {
        self.file = Some(file.to_owned());
        self.kind = Some(kind.to_owned());
        self.agent = agent.map(str::to_owned);
        self
    }

    pub(super) fn with_field(mut self, field: &str) -> Self {
        self.field = Some(field.to_owned());
        self
    }
}

#[derive(Serialize)]
struct Report {
    valid: bool,
    files: Vec<String>,
    types: BTreeMap<String, Vec<String>>,
    diagnostics: Vec<Diagnostic>,
    unchecked: Vec<&'static str>,
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use rustix::fs::{Access, access};
        path.is_file() && access(path, Access::EXEC_OK).is_ok()
    }
    #[cfg(not(unix))]
    {
        path.is_file() || (path.extension().is_none() && path.with_extension("exe").is_file())
    }
}

fn available(program: &str, isolated: bool) -> bool {
    let path = Path::new(program);
    // Relative paths in a scratch directory cannot address checkout binaries.
    let usable = |candidate: &Path| (!isolated || candidate.is_absolute()) && executable(candidate);
    if path.parent().is_some_and(|dir| !dir.as_os_str().is_empty()) {
        return usable(path);
    }
    env::var_os("PATH")
        .is_some_and(|paths| env::split_paths(&paths).any(|dir| usable(&dir.join(path))))
}

impl Agent {
    fn check(&mut self, kind: &str, name: &str, diagnostics: &mut Vec<Diagnostic>) {
        let mut report = |field, issue: Diagnostic| {
            diagnostics.push(issue.at(&self.file, kind, Some(name)).with_field(field));
        };
        let mut check_command = |field, invocation: &Invocation, isolated| {
            let program = &invocation.argv[0];
            if !available(program, isolated) {
                let location = if isolated {
                    " in an isolated review directory"
                } else {
                    ""
                };
                report(
                    field,
                    Diagnostic::error(
                        "executable_unavailable",
                        format!(
                            "cannot find or execute {program:?}{location}. Check PATH and execute permissions"
                        ),
                    ),
                );
            }
        };
        let uses_scratch = kind == "plan" && self.review_command.is_none();
        check_command("command", &self.command, uses_scratch);
        if let Some(review) = &self.review_command {
            check_command("review_command", review, true);
        }
        if let Some(resume) = &self.resume {
            check_command("resume", &resume.template, false);
        }
        let Some(hooks) = self.hooks.take() else {
            return;
        };
        let mut vm = match hooks.open() {
            Ok(vm) => vm,
            Err(error) => {
                report(
                    "hooks",
                    Diagnostic::error("invalid_hooks", format!("{error:#}")),
                );
                return;
            }
        };
        if self.input
            && let Err(error) = session::encode(Some(&mut vm), "Cenacle validation".to_owned())
        {
            report(
                "input",
                Diagnostic::error("invalid_input", format!("{error:#}")),
            );
            return;
        }
        if let Some(events) = &self.sample_events {
            let mut stream = String::new();
            for event in events {
                stream.push_str(&event.to_string());
                stream.push('\n');
            }
            if let Err(error) =
                session::decode(Some(&mut vm), stream, None, self.resume.is_some(), false)
            {
                report(
                    "output",
                    Diagnostic::error("invalid_output", format!("{error:#}")),
                );
            }
        } else if self.output {
            report(
                "output",
                Diagnostic::warning(
                    "output_untested",
                    "provide sample_events to test this output hook offline",
                ),
            );
        }
    }
}

pub fn validate(explicit: Option<&Path>) -> Result<ExitCode> {
    let Config {
        mut tasks,
        files,
        mut diagnostics,
    } = Config::read(explicit);
    let mut types = BTreeMap::new();
    for (kind, task) in &mut tasks {
        types.insert(kind.clone(), task.agents.keys().cloned().collect());
        for (name, agent) in &mut task.agents {
            agent.check(kind, name, &mut diagnostics);
        }
    }
    if diagnostics.is_empty() && tasks.values().all(|task| task.agents.is_empty()) {
        diagnostics.push(Diagnostic::warning(
            "no_agents",
            "configuration has no active agents",
        ));
    }
    let valid = diagnostics.iter().all(|issue| issue.severity != "error");
    let mut unchecked = vec![
        "command_flags",
        "model_availability",
        "authentication",
        "live_responses",
    ];
    if tasks.values().any(|task| !task.guidance.skills.is_empty()) {
        unchecked.push("skill_availability");
    }
    let report = Report {
        valid,
        files,
        types,
        diagnostics,
        unchecked,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(if valid {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
