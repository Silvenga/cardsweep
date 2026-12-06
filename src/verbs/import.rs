use crate::credentials::Credentials;
use crate::immich::Immich;
use crate::import::{ExifTool, ImportCard, Importer};
use anyhow::{Context, Result, ensure};
use bytesize::ByteSize;
use clap::Args;
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;
use url::Url;

/// Options for import.
#[derive(Args)]
#[command()]
pub struct Options {
    /// Maximum number of file transfers in flight across all cards.
    #[arg(long, default_value = "16", value_name = "N")]
    concurrency: NonZeroUsize,
    /// File-read buffer for each upload request (e.g. 128KiB).
    #[arg(long, value_parser = parse_upload_request_buffer, default_value = "4KiB", value_name = "SIZE")]
    upload_request_buffer: NonZeroUsize,
    /// Preview the import.
    #[arg(long)]
    dry_run: bool,
    /// Delete files from the card after verifying them in Immich.
    #[arg(long)]
    delete: bool,
    /// Filter cards by path.
    #[arg(long)]
    path: Option<PathBuf>,
    /// Immich instance URL.
    #[arg(long, env = "IMMICH_INSTANCE_URL")]
    url: Option<Url>,
    /// Immich API key.
    #[arg(long, env = "IMMICH_API_KEY", hide_env_values = true)]
    api_key: Option<String>,
}

fn parse_upload_request_buffer(value: &str) -> Result<NonZeroUsize, String> {
    let bytes = value.parse::<ByteSize>()?.as_u64();
    let bytes = usize::try_from(bytes)
        .map_err(|_| "buffer size does not fit in memory on this platform")?;
    NonZeroUsize::new(bytes).ok_or_else(|| "buffer must be at least one byte".into())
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
    let (url, key) = resolve_connection(options.url, options.api_key, || {
        Credentials::load(&Credentials::path()?)
    })?;
    let mut api = Immich::new(url, &key)?;
    api.upload_request_buffer = options.upload_request_buffer;
    tracing::debug!(
        concurrency = options.concurrency.get(),
        upload_request_buffer_bytes = api.upload_request_buffer.get(),
        "Import configuration"
    );
    let importer = Importer::new(
        api,
        exiftool,
        options.dry_run,
        options.delete,
        options.concurrency,
    );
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

fn resolve_connection(
    url: Option<Url>,
    api_key: Option<String>,
    load: impl FnOnce() -> Result<Option<Credentials>>,
) -> Result<(Url, String)> {
    let saved = if url.is_none() || api_key.is_none() {
        load()?
    } else {
        None
    };
    let url = url
        .or_else(|| saved.as_ref().map(|login| login.url.clone()))
        .context("Run `cardsweep login`, pass --url, or set IMMICH_INSTANCE_URL")?;
    let key = api_key
        .or_else(|| saved.map(|login| login.api_key))
        .context("Run `cardsweep login`, pass --api-key, or set IMMICH_API_KEY")?;
    ensure!(!key.is_empty(), "Immich API key is empty");
    Ok((url, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_overriding_one_credential_then_import_should_use_the_other_saved_value() -> Result<()> {
        let saved = || {
            Ok(Some(Credentials {
                url: "http://saved/api".parse()?,
                api_key: "saved-key".into(),
            }))
        };
        let new_url = Url::parse("http://override")?;

        let with_url = resolve_connection(Some(new_url.clone()), None, saved)?;
        let with_key = resolve_connection(None, Some("new-key".into()), saved)?;

        assert_eq!(with_url, (new_url, "saved-key".into()));
        assert_eq!(with_key, ("http://saved/api".parse()?, "new-key".into()));
        Ok(())
    }

    #[test]
    fn when_both_credentials_are_supplied_then_import_should_skip_the_saved_file() -> Result<()> {
        let url = Url::parse("http://override")?;

        let connection = resolve_connection(Some(url.clone()), Some("key".into()), || {
            panic!("unexpected credentials lookup")
        })?;

        assert_eq!(connection, (url, "key".into()));
        Ok(())
    }
}
