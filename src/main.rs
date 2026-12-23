mod config;
use anyhow::Result;
use clap::{Parser, Subcommand};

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
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Init => config::init(),
    }
}
