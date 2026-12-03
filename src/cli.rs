use crate::verbs::ls;
use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    verb: Option<Verb>,
}

#[derive(Subcommand)]
enum Verb {
    /// List filesystems on connected removable media.
    Ls(ls::Options),
}

/// Parse the command line and run the selected verb.
pub async fn run() -> Result<()> {
    match Cli::parse().verb {
        Some(Verb::Ls(options)) => ls::run(options).await?,
        None => Cli::command().print_help()?,
    }
    Ok(())
}
