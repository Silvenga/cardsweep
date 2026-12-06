use super::plan::FilePlan;
use super::timing::human_duration;
use crate::immich::{CheckResult, GetAssetResponse, Immich, UploadStatus};
use anyhow::{Context, Result, bail, ensure};
use chrono::SecondsFormat;
use indicatif::ProgressBar;
use std::collections::BTreeSet;
use std::slice;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tracing::{Level, debug, enabled, field, info};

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

#[derive(Default)]
struct FileTimings {
    hash: Option<Duration>,
    check: Option<Duration>,
    upload: Option<Duration>,
    upload_body: Option<Duration>,
    upload_tail: Option<Duration>,
    verify: Option<Duration>,
}

impl FileTimings {
    async fn measure<T>(stage: &mut Option<Duration>, work: impl Future<Output = T>) -> T {
        let start = Instant::now();
        let result = work.await;
        *stage = Some(start.elapsed());
        result
    }
}

impl<'a> AssetTransfer<'a> {
    pub fn new(api: &'a Immich, dry_run: bool) -> Self {
        Self {
            api,
            planned_uploads: dry_run.then(BTreeSet::new),
        }
    }

    pub async fn run(&mut self, file: &FilePlan, progress: &ProgressBar) -> Result<Transfer> {
        let start = Instant::now();
        let mut timings = FileTimings::default();
        let result = self.transfer(file, progress, &mut timings).await;
        if enabled!(Level::DEBUG) {
            let total = start.elapsed();
            let outcome = match &result {
                Ok(Transfer::WouldUpload(_)) => "would upload",
                Ok(Transfer::PlannedCopy(_)) => "planned copy",
                Ok(Transfer::Uploaded(_)) => "uploaded",
                Ok(Transfer::Reused(_)) => "reused",
                Err(_) => "failed",
            };
            let last_stage = if timings.verify.is_some() {
                "verify"
            } else if timings.upload.is_some() {
                "upload"
            } else if timings.check.is_some() {
                "check"
            } else {
                "hash"
            };
            progress.suspend(|| {
                debug!(
                    path = %file.source.path.display(), size_bytes = file.source.size_bytes, outcome,
                    failed_stage = result.is_err().then_some(last_stage),
                    hash = timings.hash.map(human_duration).map(field::display),
                    check = timings.check.map(human_duration).map(field::display),
                    upload = timings.upload.map(human_duration).map(field::display),
                    upload_body = timings.upload_body.map(human_duration).map(field::display),
                    upload_tail = timings.upload_tail.map(human_duration).map(field::display),
                    verify = timings.verify.map(human_duration).map(field::display),
                    total = %human_duration(total), "File timing"
                );
            });
        }
        result
    }

    async fn transfer(
        &mut self,
        file: &FilePlan,
        progress: &ProgressBar,
        timings: &mut FileTimings,
    ) -> Result<Transfer> {
        let path = file.source.relative.display();
        progress.set_message(format!("Checking {path}"));
        let hash = FileTimings::measure(&mut timings.hash, file.source.checksum()).await?;
        let existing = FileTimings::measure(&mut timings.check, async {
            let response = self.api.bulk_upload_check(slice::from_ref(&hash)).await?;
            let check = response
                .results
                .iter()
                .find(|result| result.id == hash)
                .context("missing upload check result")?;
            Ok::<_, anyhow::Error>(Self::existing_id(check)?.map(str::to_owned))
        })
        .await?;
        let (id, uploaded) = match existing {
            Some(id) => (id, false),
            None => {
                if let Some(planned) = &mut self.planned_uploads {
                    return Ok(if planned.insert(hash.clone()) {
                        Transfer::WouldUpload(hash)
                    } else {
                        Transfer::PlannedCopy(hash)
                    });
                }
                progress.set_message(format!("Uploading {path}"));
                let (sender, receiver) = enabled!(Level::DEBUG).then(oneshot::channel).unzip();
                let start = Instant::now();
                let result = async {
                    let request = file.try_into()?;
                    self.api.send_upload(&request, sender).await
                }
                .await;
                let end = Instant::now();
                timings.upload = Some(end - start);
                if let Some(handoff) = receiver.and_then(|mut rx| rx.try_recv().ok())
                    && handoff <= end
                {
                    timings.upload_body = Some(handoff - start);
                    timings.upload_tail = Some(end - handoff);
                }
                let upload = result?;
                (upload.id, upload.status == UploadStatus::Created)
            }
        };
        let asset = FileTimings::measure(&mut timings.verify, async {
            let asset = self.api.get_asset(&id).await?;
            ensure!(
                asset.id == id && asset.checksum == hash,
                "the file in Immich does not match the file on the card"
            );
            ensure!(
                !asset.is_trashed && !asset.is_offline && asset.library_id.is_none(),
                "the file in Immich is in the trash, offline, or in an external library"
            );
            Ok::<_, anyhow::Error>(asset)
        })
        .await?;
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
