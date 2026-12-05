use std::io::{self, IsTerminal};
use std::process::ExitCode;
use tracing::{Level, warn};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::time::ChronoUtc;

mod cli;
pub mod immich;
mod import;
mod media;
mod verbs;

#[tokio::main]
async fn main() -> ExitCode {
    let filter = EnvFilter::builder()
        .with_default_directive(Level::INFO.into())
        .from_env_lossy();
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_timer(ChronoUtc::new("%Y-%m-%dT%H:%M:%SZ".into()))
        .with_target(false)
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal())
        .init();

    cli::run().await.unwrap_or_else(|error| {
        warn!("{error:#}");
        ExitCode::FAILURE
    })
}
