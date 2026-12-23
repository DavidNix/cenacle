mod config;
mod harness;
mod jsonc;
mod process;

use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Read};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use tokio::task::JoinSet;

use config::Config;
use harness::Call;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create the starter configuration in ~/.config/cenacle/config.jsonc
    Init,
    /// Ask matching agents in other harnesses and return their answers as JSON
    Council(Request),
}

#[derive(Args)]
struct Request {
    /// Caller first, then other harnesses to exclude. Repeat --from or use commas
    #[arg(long, env = "CENACLE_FROM", required = true, value_delimiter = ',')]
    from: Vec<String>,
    /// Select any configured top-level type (default: review)
    #[arg(long = "type", value_name = "NAME")]
    kind: Option<String>,
    /// Older spelling for --type, also accepts planner, reviewer and implementer
    #[arg(long, conflicts_with = "kind")]
    role: Option<String>,
    /// Use plan agents to critique the supplied plan outside the checkout
    #[arg(long)]
    review_plan: bool,
    /// Narrow the selection to one named agent
    #[arg(long)]
    agent: Option<String>,
    /// Show the effective commands without reading stdin or launching agents
    #[arg(long)]
    dry_run: bool,
    /// Self-contained task and context. Use - or omit it to read stdin
    brief: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Selected {
        #[serde(flatten)]
        call: Call,
    },
    Ok {
        harness: String,
        answer: String,
    },
    Failed {
        harness: String,
        error: String,
    },
}

#[derive(Serialize)]
struct Report<'a> {
    from: &'a str,
    excluded_harnesses: Vec<String>,
    #[serde(rename = "type")]
    kind: &'a str,
    role: &'a str,
    task: &'a str,
    agents: BTreeMap<String, Outcome>,
}

impl Request {
    fn kind(&self) -> Result<&str> {
        let kind = match (self.kind.as_deref(), self.role.as_deref()) {
            (Some(kind), _) => kind,
            (_, Some("planner")) => "plan",
            (_, Some("reviewer")) => "review",
            (_, Some("implementer")) => "implement",
            (_, Some(other)) => other,
            _ if self.review_plan => "plan",
            _ => "review",
        };
        ensure!(
            !self.review_plan || kind == "plan",
            "--review-plan only works with the planner role (--type plan)"
        );
        Ok(kind)
    }
}

fn read_brief(brief: Option<String>) -> Result<Arc<str>> {
    let brief = match brief {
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
    ensure!(!brief.trim().is_empty(), "the brief is empty");
    Ok(brief.into())
}

async fn council(mut request: Request) -> Result<ExitCode> {
    ensure!(
        std::env::var_os("CENACLE_CHILD").is_none(),
        "nested council calls are disabled"
    );
    let brief = request.brief.take();
    let kind = request.kind()?;
    let mut excluded_harnesses = Vec::new();
    for harness in &request.from {
        if !excluded_harnesses.contains(harness) {
            excluded_harnesses.push(harness.clone());
        }
    }
    // Validate every selected entry before starting any of them.
    let calls = Config::load()?
        .select(kind, &excluded_harnesses, request.agent.as_deref())?
        .into_iter()
        .map(|(name, agent)| Ok((name, agent.prepare(request.review_plan)?)))
        .collect::<Result<Vec<_>>>()?;
    // Preserve the conventional role and task labels for existing consumers.
    let (role, task) = match kind {
        "plan" if request.review_plan => ("planner", "review_plan"),
        "plan" => ("planner", "plan"),
        "review" => ("reviewer", "review_code"),
        "implement" => ("implementer", "implement"),
        custom => (custom, custom),
    };
    let mut report = Report {
        from: &request.from[0],
        excluded_harnesses,
        kind,
        role,
        task,
        agents: BTreeMap::new(),
    };
    let brief = (!request.dry_run).then(|| read_brief(brief)).transpose()?;
    let mut tasks = JoinSet::new();
    let (cancel, _) = tokio::sync::watch::channel(false);
    #[cfg(unix)]
    let mut signals = process::Signals::new()?;
    if let Some(brief) = brief {
        for (name, call) in calls {
            let brief = Arc::clone(&brief);
            let cancelled = cancel.subscribe();
            tasks.spawn(async move {
                let outcome = match call.ask(&brief, cancelled).await {
                    Ok(answer) => Outcome::Ok {
                        harness: call.harness,
                        answer,
                    },
                    Err(e) => Outcome::Failed {
                        harness: call.harness,
                        error: format!("{e:#}"),
                    },
                };
                (name, outcome)
            });
        }
    } else {
        for (name, call) in calls {
            report.agents.insert(name, Outcome::Selected { call });
        }
    }
    let signal = async {
        #[cfg(unix)]
        {
            signals.recv().await
        }
        #[cfg(not(unix))]
        {
            tokio::signal::ctrl_c().await?;
            Ok::<_, io::Error>(130)
        }
    };
    tokio::pin!(signal);
    while !tasks.is_empty() {
        tokio::select! {
            reply = tasks.join_next() => {
                let (name, result) = reply.unwrap().context("agent task failed")?;
                report.agents.insert(name, result);
            }
            code = &mut signal => {
                cancel.send_replace(true);
                while tasks.join_next().await.is_some() {}
                return Ok(ExitCode::from(code?));
            }
        }
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    let failed = report
        .agents
        .values()
        .any(|r| matches!(r, Outcome::Failed { .. }));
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
        Command::Council(request) => return council(request).await,
    }
    Ok(ExitCode::SUCCESS)
}
