use super::plan::FilePlan;
use crate::immich::{CheckResult, GetAssetResponse, Immich, UploadStatus};
use anyhow::{Context, Result, bail, ensure};
use chrono::SecondsFormat;
use indicatif::ProgressBar;
use std::collections::BTreeSet;
use std::slice;
use tracing::{Level, debug, enabled, info};

pub enum Transfer {
    WouldUpload(String),
    PlannedCopy(String),
    Uploaded(GetAssetResponse),
    Reused(GetAssetResponse),
}

impl Transfer {
    pub fn log_preview(&self, file: &FilePlan, progress: &ProgressBar) {
        let path = file.source.path.display();
        match self {
            Self::WouldUpload(_) => progress.suspend(|| {
                info!("Would upload {path}");
                if file.override_date {
                    debug!(
                        "XMP capture time for {path}: {}",
                        file.created.to_rfc3339_opts(SecondsFormat::Millis, false)
                    );
                }
            }),
            Self::Reused(_) if enabled!(Level::DEBUG) => {
                progress.suspend(|| debug!("Already in Immich: {path}"))
            }
            Self::PlannedCopy(_) if enabled!(Level::DEBUG) => {
                progress.suspend(|| debug!("Matches a planned upload: {path}"))
            }
            Self::Uploaded(_) | Self::Reused(_) | Self::PlannedCopy(_) => (),
        }
    }
}

pub struct AssetTransfer<'a> {
    api: &'a Immich,
    planned_uploads: Option<BTreeSet<String>>,
}

impl<'a> AssetTransfer<'a> {
    pub fn new(api: &'a Immich, dry_run: bool) -> Self {
        Self {
            api,
            planned_uploads: dry_run.then(BTreeSet::new),
        }
    }

    pub async fn run(&mut self, file: &FilePlan, progress: &ProgressBar) -> Result<Transfer> {
        let path = file.source.relative.display();
        progress.set_message(format!("Checking {path}"));
        let hash = file.source.checksum().await?;
        let response = self.api.bulk_upload_check(slice::from_ref(&hash)).await?;
        let check = response
            .results
            .iter()
            .find(|result| result.id == hash)
            .context("missing upload check result")?;
        let (id, uploaded) = match Self::existing_id(check)? {
            Some(id) => (id.to_owned(), false),
            None => {
                if let Some(planned) = &mut self.planned_uploads {
                    return Ok(if planned.insert(hash.clone()) {
                        Transfer::WouldUpload(hash)
                    } else {
                        Transfer::PlannedCopy(hash)
                    });
                }
                progress.set_message(format!("Uploading {path}"));
                let request = file.try_into()?;
                let upload = self.api.upload_asset(&request).await?;
                (upload.id, upload.status == UploadStatus::Created)
            }
        };
        let asset = self.api.get_asset(&id).await?;
        ensure!(
            asset.id == id && asset.checksum == hash,
            "the file in Immich does not match the file on the card"
        );
        ensure!(
            !asset.is_trashed && !asset.is_offline && asset.library_id.is_none(),
            "the file in Immich is in the trash, offline, or in an external library"
        );
        Ok(if uploaded {
            Transfer::Uploaded(asset)
        } else {
            Transfer::Reused(asset)
        })
    }

    fn existing_id(result: &CheckResult) -> Result<Option<&str>> {
        match result.action.as_str() {
            "accept" => Ok(None),
            "reject" if result.reason.as_deref() == Some("duplicate") => {
                ensure!(
                    result.is_trashed != Some(true),
                    "file is in the Immich trash"
                );
                Ok(Some(
                    result
                        .asset_id
                        .as_deref()
                        .context("missing duplicate asset ID")?,
                ))
            }
            _ => bail!(
                "upload check rejected: {}",
                result.reason.as_deref().unwrap_or(&result.action)
            ),
        }
    }
}
