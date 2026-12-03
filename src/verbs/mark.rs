use crate::media::Media;
use anyhow::Result;
use clap::Args;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

/// Options for marking a volume.
#[derive(Args)]
pub struct Options {
    /// Mount path shown by cardsweep ls.
    pub path: PathBuf,
}

/// Mark the volume and report whether its state changed.
pub async fn run(options: &Options) -> Result<ExitCode> {
    let changed = Media::connect().await?.mark(&options.path).await?;
    let path = options.path.display();
    let mut out = io::stdout().lock();
    if changed {
        writeln!(out, "Marked {path}")?;
        Ok(ExitCode::SUCCESS)
    } else {
        writeln!(out, "{path} is already marked")?;
        Ok(ExitCode::from(2))
    }
}
