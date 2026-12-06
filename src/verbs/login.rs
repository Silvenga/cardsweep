use crate::credentials::Credentials;
use anyhow::{Context, Result, ensure};
use clap::Args;
use console::Term;
use std::io::{self, Write};
use url::Url;

#[derive(Args)]
pub struct Options {
    /// Immich instance URL.
    #[arg(long, env = "IMMICH_INSTANCE_URL")]
    url: Option<Url>,
    /// Immich API key.
    #[arg(long, env = "IMMICH_API_KEY", hide_env_values = true)]
    api_key: Option<String>,
}

pub fn run(options: Options) -> Result<()> {
    let term = Term::stderr();
    let url = match options.url {
        Some(url) => url,
        None => {
            term.write_str("Immich URL: ")?;
            term.read_line()?.parse().context("Invalid Immich URL")?
        }
    };
    let api_key = match options.api_key {
        Some(key) => key,
        None => {
            term.write_str("Immich API key: ")?;
            term.read_secure_line()?
        }
    };
    ensure!(!api_key.is_empty(), "Immich API key is empty");

    let path = Credentials::path()?;
    let credentials = Credentials { url, api_key };
    credentials
        .save(&path)
        .with_context(|| format!("Cannot save credentials to {}", path.display()))?;
    writeln!(io::stdout(), "Saved credentials for {}", credentials.url)?;
    Ok(())
}
