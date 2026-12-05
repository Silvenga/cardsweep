use anyhow::Result;
use base64::prelude::{BASE64_STANDARD, Engine};
use chrono::{DateTime, Utc};
use sha1::{Digest, Sha1};
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use tokio::task::spawn_blocking;

pub struct Source {
    pub path: PathBuf,
    pub input: PathBuf,
    pub relative: PathBuf,
    pub modified: DateTime<Utc>,
    pub raw: bool,
    pub size_bytes: u64,
}

impl Source {
    pub async fn checksum(&self) -> Result<String> {
        let path = self.input.clone();
        spawn_blocking(move || -> Result<String> {
            let mut input = File::open(path)?;
            let mut digest = Sha1::new();
            let mut buffer = vec![0; 128 * 1024];
            loop {
                let read = input.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                digest.update(&buffer[..read]);
            }
            Ok(BASE64_STANDARD.encode(digest.finalize()))
        })
        .await?
    }
}
