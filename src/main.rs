mod call;
mod config;
mod lua;
mod process;
mod session;

use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use tokio::task::JoinSet;

use call::Call;
use config::Config;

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

#[derive(Args)]
struct Request {
    /// Caller name first, then other agent names to exclude. Repeat --from or use commas
    #[arg(long, env = "CENACLE_FROM", required = true, value_delimiter = ',')]
    from: Vec<String>,
    /// Read only this file, bypassing both home and project configuration
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,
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
    /// Override one selected agent's model for this call. Repeat for multiple agents
    #[arg(long, value_name = "NAME=MODEL")]
    model: Vec<String>,
    /// Continue only these named agents with their native IDs. Repeat for multiple agents
    #[arg(long, value_name="NAME=ID", conflicts_with_all=["agent","review_plan"])]
    resume: Vec<String>,
    /// Validate the request and preview agent names without reading stdin or launching agents.
    ///
    /// The parent consults the listed skills and uses the optional prompt to prepare the brief.
    /// Neither field is forwarded to children automatically.
    /// Use 'cenacle validate' to check executables and exercise hooks with sample data.
    #[arg(long)]
    dry_run: bool,
    /// Include commands, arguments, exclusions and execution settings in a --dry-run for debugging
    #[arg(long, requires = "dry_run")]
    verbose: bool,
    /// Self-contained task and context. Use - or omit it to read stdin
    brief: Option<String>,
}

#[derive(Serialize)]
struct Preview<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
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
    #[serde(rename = "type")]
    kind: &'a str,
    role: &'a str,
    task: &'a str,
    #[serde(flatten)]
    guidance: Option<config::Guidance>,
    agents: BTreeMap<String, Outcome>,
}

impl Request {
    fn kind(&self) -> Result<&str> {
        let kind = match (self.kind.as_deref(), self.role.as_deref()) {
            (Some(kind), _) => kind,
            (_, Some("planner")) => "plan",
            (_, Some("reviewer")) => "review",
            (_, Some("implementer")) => "build",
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
    let mut excluded_agents = Vec::new();
    for name in &request.from {
        if !excluded_agents.contains(name) {
            excluded_agents.push(name.clone());
        }
    }
    let mut resumes = BTreeMap::new();
    for pair in &request.resume {
        let (name, id) = pair.split_once('=').context("--resume expects NAME=ID")?;
        session::check_id(id)?;
        ensure!(
            resumes.insert(name.to_owned(), id.to_owned()).is_none(),
            "duplicate --resume for {name:?}"
        );
    }
    // Validate every selected entry before starting any of them.
    let selection = Config::load(request.config.as_deref())?.select(
        kind,
        &excluded_agents,
        request.agent.as_deref(),
        &resumes,
    )?;
    let mut models = BTreeMap::new();
    for pair in &request.model {
        let (name, model) = pair.split_once('=').context("--model expects NAME=MODEL")?;
        ensure!(
            selection.agents.contains_key(name),
            "--model requires a selected agent, got {name:?}"
        );
        config::check_model(model).with_context(|| format!("invalid --model for {name:?}"))?;
        ensure!(
            models.insert(name, model).is_none(),
            "duplicate --model for {name:?}"
        );
    }
    let calls = selection
        .agents
        .into_iter()
        .map(|(name, agent)| {
            let call = agent
                .prepare(
                    request.review_plan,
                    resumes.remove(&name),
                    models.get(name.as_str()).copied(),
                )
                .with_context(|| format!("preparing {kind}.{name}"))?;
            Ok((name, call))
        })
        .collect::<Result<Vec<_>>>()?;
    // Both preview formats use the exact calls prepared for execution.
    if request.dry_run && !request.verbose {
        let preview = Preview {
            kind,
            guidance: selection.guidance,
            agents: calls.into_iter().map(|(name, _)| name).collect(),
        };
        println!("{}", serde_json::to_string_pretty(&preview)?);
        return Ok(ExitCode::SUCCESS);
    }
    // Preserve the conventional role and task labels for existing consumers.
    let (role, task) = match kind {
        "plan" if request.review_plan => ("planner", "review_plan"),
        "plan" => ("planner", "plan"),
        "review" => ("reviewer", "review_code"),
        "build" => ("implementer", "build"),
        custom => (custom, custom),
    };
    let mut report = Report {
        from: &request.from[0],
        excluded_agents,
        kind,
        role,
        task,
        guidance: request.dry_run.then_some(selection.guidance),
        agents: BTreeMap::new(),
    };
    let brief = (!request.dry_run).then(|| read_brief(brief)).transpose()?;
    let mut tasks = JoinSet::new();
    let (cancel, _) = tokio::sync::watch::channel(false);
    #[cfg(unix)]
    let mut signals = process::Signals::new()?;
    if let Some(brief) = brief {
        for (name, mut call) in calls {
            let brief = Arc::clone(&brief);
            let cancelled = cancel.subscribe();
            tasks.spawn_local(async move {
                let outcome = match call.ask(&brief, cancelled).await {
                    Ok(reply) => Outcome::Ok { reply },
                    Err(e) => Outcome::Failed {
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
        Command::Validate { config } => return config::validate(config.as_deref()),
        Command::Council(request) => {
            // Keep each Lua state on this thread while processes run concurrently.
            return tokio::task::LocalSet::new()
                .run_until(council(request))
                .await;
        }
    }
    Ok(ExitCode::SUCCESS)
}
