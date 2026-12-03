use std::io;
use std::process::ExitCode;
use tracing::{Level, warn};
use tracing_subscriber::EnvFilter;

mod cli;
mod media;
mod verbs;

#[tokio::main]
async fn main() -> ExitCode {
    let filter = EnvFilter::builder()
        .with_default_directive(Level::INFO.into())
        .from_env_lossy();
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .init();

    match cli::run().await {
        Ok(code) => code,
        Err(error) => {
            warn!("{error:#}");
            ExitCode::FAILURE
        }
    }
}
