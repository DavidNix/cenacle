mod call;
mod config;
mod lua;
mod process;
mod request;
mod session;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde::Serialize;
use tokio::task::JoinSet;

use call::Call;
use request::Request;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create ~/.config/cenacle/config.lua and an empty commands/ directory
    Init,
    /// Validate all configured agents and print JSON diagnostics without launching agents
    Validate {
        /// Read only this file, bypassing both home and project configuration
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
    },
    /// Ask eligible agents and return their answers as JSON
    Council(Request),
}

// Keep the original flat JSON contract for one type. Multiple types add
// a single level of grouping, with the task name as the key.
#[derive(Serialize)]
#[serde(untagged)]
enum ByType<T> {
    Single {
        #[serde(rename = "type")]
        kind: String,
        #[serde(flatten)]
        details: T,
    },
    Multiple {
        tasks: BTreeMap<String, T>,
    },
}

impl<T> From<BTreeMap<String, T>> for ByType<T> {
    fn from(mut tasks: BTreeMap<String, T>) -> Self {
        if tasks.len() == 1 {
            let (kind, details) = tasks.pop_first().unwrap();
            Self::Single { kind, details }
        } else {
            Self::Multiple { tasks }
        }
    }
}

#[derive(Serialize)]
struct Preview {
    #[serde(flatten)]
    guidance: config::Guidance,
    agents: Vec<String>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Selected {
        #[serde(flatten)]
        call: Call,
    },
    Ok {
        #[serde(flatten)]
        reply: session::Reply,
    },
    Failed {
        error: String,
    },
}

#[derive(Serialize)]
struct Report<'a> {
    from: &'a str,
    excluded_agents: Vec<String>,
    #[serde(flatten)]
    tasks: ByType<TaskReport>,
}

#[derive(Serialize)]
struct TaskReport {
    role: String,
    task: String,
    #[serde(flatten)]
    guidance: Option<config::Guidance>,
    agents: BTreeMap<String, Outcome>,
}

async fn council(mut request: Request) -> Result<ExitCode> {
    ensure!(
        std::env::var_os("CENACLE_CHILD").is_none(),
        "nested council calls are disabled"
    );
    let mut excluded_agents = Vec::new();
    for name in &request.from {
        if !excluded_agents.contains(name) {
            excluded_agents.push(name.clone());
        }
    }
    let prepared = request.prepare(&excluded_agents)?;
    if request.dry_run && !request.verbose {
        let previews = prepared
            .into_iter()
            .map(|(kind, task)| {
                (
                    kind,
                    Preview {
                        guidance: task.guidance,
                        agents: task.calls.into_keys().collect(),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        println!("{}", serde_json::to_string_pretty(&ByType::from(previews))?);
        return Ok(ExitCode::SUCCESS);
    }
    // Validate all briefs before spawning anything. Neither preview reads stdin.
    let mut briefs = (!request.dry_run)
        .then(|| request.read_briefs(&prepared))
        .transpose()?;
    let mut reports = BTreeMap::new();
    let mut tasks = JoinSet::new();
    let (cancel, _) = tokio::sync::watch::channel(false);
    #[cfg(unix)]
    let mut signals = process::Signals::new()?;
    for (kind, task) in prepared {
        let (role, label) = match kind.as_str() {
            "plan" if task.review_plan => ("planner", "review_plan"),
            "plan" => ("planner", "plan"),
            "review" => ("reviewer", "review_code"),
            "build" => ("implementer", "build"),
            custom => (custom, custom),
        };
        let mut report = TaskReport {
            role: role.to_owned(),
            task: label.to_owned(),
            guidance: request.dry_run.then_some(task.guidance),
            agents: BTreeMap::new(),
        };
        if let Some(briefs) = &mut briefs {
            let brief: Arc<str> = briefs
                .remove(&kind)
                .expect("validated brief for every type")
                .into();
            for (name, mut call) in task.calls {
                let kind = kind.clone();
                let brief = Arc::clone(&brief);
                let cancelled = cancel.subscribe();
                tasks.spawn_local(async move {
                    let outcome = match call.ask(&brief, cancelled).await {
                        Ok(reply) => Outcome::Ok { reply },
                        Err(e) => Outcome::Failed {
                            error: format!("{e:#}"),
                        },
                    };
                    (kind, name, outcome)
                });
            }
        } else {
            for (name, call) in task.calls {
                report.agents.insert(name, Outcome::Selected { call });
            }
        }
        reports.insert(kind, report);
    }
    let signal = async {
        #[cfg(unix)]
        {
            signals.recv().await
        }
        #[cfg(not(unix))]
        {
            tokio::signal::ctrl_c().await?;
            Ok::<_, std::io::Error>(130)
        }
    };
    tokio::pin!(signal);
    while !tasks.is_empty() {
        tokio::select! {
            reply = tasks.join_next() => {
                let (kind, name, result) = reply.unwrap().context("agent task failed")?;
                reports.get_mut(&kind).expect("report for every type").agents.insert(name, result);
            }
            code = &mut signal => {
                cancel.send_replace(true);
                while tasks.join_next().await.is_some() {}
                return Ok(ExitCode::from(code?));
            }
        }
    }
    let failed = reports
        .values()
        .flat_map(|task| task.agents.values())
        .any(|r| matches!(r, Outcome::Failed { .. }));
    let report = Report {
        from: &request.from[0],
        excluded_agents,
        tasks: reports.into(),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<ExitCode> {
    match Cli::parse().command {
        Command::Init => config::init()?,
        Command::Validate { config } => return config::validate(config.as_deref()),
        Command::Council(request) => {
            // Keep each Lua state on this thread while processes run concurrently.
            let result = tokio::task::LocalSet::new()
                .run_until(council(request))
                .await;
            if let Err(error) = &result
                && let Some(usage) = error.downcast_ref::<clap::Error>()
            {
                usage.exit();
            }
            return result;
        }
    }
    Ok(ExitCode::SUCCESS)
}
