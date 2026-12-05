use crate::immich::Immich;
use crate::import::{ExifTool, ImportCard, Importer};
use anyhow::{Context, Result, ensure};
use clap::Args;
use reqwest::Url;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

/// Options for import.
#[derive(Args)]
#[command()]
pub struct Options {
    /// Preview the import.
    #[arg(long)]
    dry_run: bool,
    /// Delete files from the card after verifying them in Immich.
    #[arg(long)]
    delete: bool,
    /// Filter cards by path.
    #[arg(long)]
    path: Option<PathBuf>,
    /// Immich API base URL, ending with /api.
    #[arg(long, env = "IMMICH_INSTANCE_URL")]
    url: Option<Url>,
    /// Immich API key.
    #[arg(long, env = "IMMICH_API_KEY", hide_env_values = true)]
    api_key: Option<String>,
}

pub async fn run(options: Options) -> Result<ExitCode> {
    let exiftool = ExifTool::open().await?;
    let (cards, discovery_errors) = ImportCard::select(options.path.as_deref()).await?;
    if cards.is_empty() {
        if discovery_errors != 0 {
            writeln!(io::stdout(), "Discovery errors: {discovery_errors}")?;
            return Ok(ExitCode::FAILURE);
        }
        writeln!(io::stdout(), "No marked cards found")?;
        return Ok(ExitCode::SUCCESS);
    }
    let key = options.api_key.context("set --api-key or IMMICH_API_KEY")?;
    ensure!(!key.is_empty(), "Immich API key is empty");
    let api = Immich::new(
        options.url.context("set --url or IMMICH_INSTANCE_URL")?,
        &key,
    )?;
    let importer = Importer::new(api, exiftool, options.dry_run, options.delete);
    let summary = importer.run(&cards, discovery_errors).await?;
    summary.write_to(io::stdout().lock())?;
    Ok(if summary.interrupted {
        ExitCode::from(130)
    } else if summary.is_complete() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
