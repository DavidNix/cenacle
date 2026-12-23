mod config;
mod harness;
mod jsonc;

use std::collections::BTreeMap;
use std::process::ExitCode;

use anyhow::{Result, ensure};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;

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
    /// Preview matching agents in other harnesses as JSON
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
    /// Narrow the selection to one named agent
    #[arg(long)]
    agent: Option<String>,
    /// Show the effective commands without reading stdin or launching agents
    #[arg(long)]
    dry_run: bool,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Selected {
        #[serde(flatten)]
        call: Call,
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
    fn kind(&self) -> &str {
        match (self.kind.as_deref(), self.role.as_deref()) {
            (Some(kind), _) => kind,
            (_, Some("planner")) => "plan",
            (_, Some("reviewer")) => "review",
            (_, Some("implementer")) => "implement",
            (_, Some(other)) => other,
            _ => "review",
        }
    }
}

fn council(request: Request) -> Result<ExitCode> {
    ensure!(request.dry_run, "Use --dry-run to inspect this selection");
    let kind = request.kind();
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
        .map(|(name, agent)| (name, agent.prepare()))
        .collect::<Vec<_>>();
    // Preserve the conventional role and task labels for existing consumers.
    let (role, task) = match kind {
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
    for (name, call) in calls {
        report.agents.insert(name, Outcome::Selected { call });
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(ExitCode::SUCCESS)
}

fn main() -> Result<ExitCode> {
    match Cli::parse().command {
        Command::Init => config::init()?,
        Command::Council(request) => return council(request),
    }
    Ok(ExitCode::SUCCESS)
}
