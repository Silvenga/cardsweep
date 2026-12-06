use cli::Cli;
use std::env;
use std::io::{self, IsTerminal};
use std::process::ExitCode;
use tracing::warn;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::time::ChronoUtc;

mod cli;
mod credentials;
mod immich;
mod import;
mod media;
mod verbs;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::from_args();
    let default = if cli.verbose {
        "info,cardsweep=debug"
    } else {
        "info"
    };
    let filter = EnvFilter::builder()
        .with_default_directive(tracing::Level::INFO.into())
        .parse_lossy(env::var("RUST_LOG").as_deref().unwrap_or(default));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_timer(ChronoUtc::new("%Y-%m-%dT%H:%M:%SZ".into()))
        .with_target(false)
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal())
        .init();

    cli.run().await.unwrap_or_else(|error| {
        warn!("{error:#}");
        ExitCode::FAILURE
    })
}
