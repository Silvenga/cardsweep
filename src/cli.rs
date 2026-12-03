use crate::verbs::{ls, mark, unmark};
use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use std::env;
use std::ffi::OsStr;
use std::process::ExitCode;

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
    /// Mark a mounted removable filesystem for syncing.
    Mark(mark::Options),
    /// Remove the sync marker from a mounted removable filesystem.
    Unmark(unmark::Options),
}

/// Parse the command line and run the selected verb.
pub async fn run() -> Result<ExitCode> {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error)
            if error.use_stderr()
                && matches!(
                    env::args_os().nth(1).as_deref().and_then(OsStr::to_str),
                    Some("mark" | "unmark")
                ) =>
        {
            error.print()?;
            return Ok(ExitCode::FAILURE);
        }
        Err(error) => error.exit(),
    };
    match cli.verb {
        Some(Verb::Ls(options)) => ls::run(options).await?,
        Some(Verb::Mark(options)) => {
            return mark::run(&options)
                .await
                .with_context(|| format!("Failed to mark {}", options.path.display()));
        }
        Some(Verb::Unmark(options)) => {
            return unmark::run(&options)
                .await
                .with_context(|| format!("Failed to unmark {}", options.path.display()));
        }
        None => Cli::command().print_help()?,
    }
    Ok(ExitCode::SUCCESS)
}
