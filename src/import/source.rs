use anyhow::Result;
use base64::prelude::{BASE64_STANDARD, Engine};
use chrono::{DateTime, Utc};
use sha1::{Digest, Sha1};
use std::path::PathBuf;
use tokio::fs::File;
use tokio::io::AsyncReadExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Jpeg,
    SonyRaw,
    SonyVideo,
}

pub struct Source {
    pub path: PathBuf,
    pub relative: PathBuf,
    pub modified: DateTime<Utc>,
    pub kind: FileKind,
    pub size_bytes: u64,
}

impl Source {
    pub async fn checksum(&self) -> Result<String> {
        let mut file = File::open(&self.path).await?;
        let mut digest = Sha1::new();
        let mut buffer = vec![0; 128 * 1024];
        loop {
            let read = file.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        Ok(BASE64_STANDARD.encode(digest.finalize()))
    }
}
