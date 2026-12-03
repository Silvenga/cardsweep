use anyhow::Result;
use futures_lite::future::block_on;
use std::io;
use tracing::Level;
use tracing_subscriber::EnvFilter;

mod cli;
mod media;
mod verbs;

fn main() -> Result<()> {
    let filter = EnvFilter::builder()
        .with_default_directive(Level::INFO.into())
        .from_env_lossy();
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .init();

    block_on(cli::run())
}
