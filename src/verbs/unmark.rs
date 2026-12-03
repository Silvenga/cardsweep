use crate::media::Media;
use anyhow::Result;
use clap::Args;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

/// Options for unmarking a volume.
#[derive(Args)]
pub struct Options {
    /// Mount path shown by cardsweep ls.
    pub path: PathBuf,
}

/// Unmark the volume and report whether its state changed.
pub async fn run(options: &Options) -> Result<ExitCode> {
    let changed = Media::connect().await?.unmark(&options.path).await?;
    let path = options.path.display();
    let mut out = io::stdout().lock();
    if changed {
        writeln!(out, "Unmarked {path}")?;
        Ok(ExitCode::SUCCESS)
    } else {
        writeln!(out, "{path} is already unmarked")?;
        Ok(ExitCode::from(2))
    }
}
