use super::plan::FilePlan;
use super::progress::{ActiveFiles, Activity};
use super::timing::human_duration;
use crate::immich::{CheckResult, GetAssetResponse, Immich, UploadStatus};
use anyhow::{Context, Result, bail, ensure};
use chrono::SecondsFormat;
use indicatif::ProgressBar;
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
    file: &'a FilePlan,
    hash: Result<String>,
    timings: FileTimings,
}

pub struct FileTimings {
    pub start: Instant,
    total: Duration,
    hash: Duration,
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
    pub fn log(&self, file: &FilePlan, result: &Result<Transfer>, progress: &ProgressBar) {
        if enabled!(Level::DEBUG) {
            let outcome = match result {
                Ok(Transfer::WouldUpload(_)) => "would upload",
                Ok(Transfer::PlannedCopy(_)) => "planned copy",
                Ok(Transfer::Uploaded(_)) => "uploaded",
                Ok(Transfer::Reused(_)) => "reused",
                Err(_) => "failed",
            };
            let last_stage = if self.verify.is_some() {
                "verify"
            } else if self.upload.is_some() {
                "upload"
            } else if self.check.is_some() {
                "check"
            } else {
                "hash"
            };
            progress.suspend(|| {
                debug!(
                    path = %file.source.path.display(), size_bytes = file.source.size_bytes, outcome,
                    failed_stage = result.is_err().then_some(last_stage),
                    hash = %human_duration(self.hash),
                    check = self.check.map(human_duration).map(field::display),
                    upload = self.upload.map(human_duration).map(field::display),
                    upload_body = self.upload_body.map(human_duration).map(field::display),
                    upload_tail = self.upload_tail.map(human_duration).map(field::display),
                    verify = self.verify.map(human_duration).map(field::display),
                    total = %human_duration(self.total), "File timing"
                );
            });
        }
    }
}

impl<'a> AssetTransfer<'a> {
    pub async fn hash(file: &'a FilePlan) -> Self {
        let start = Instant::now();
        let hash = file.source.checksum().await;
        Self {
            file,
            hash,
            timings: FileTimings {
                start,
                hash: start.elapsed(),
                total: Duration::ZERO,
                check: None,
                upload: None,
                upload_body: None,
                upload_tail: None,
                verify: None,
            },
        }
    }

    pub async fn run(
        self,
        api: &Immich,
        dry_run: bool,
        activity: &ActiveFiles<'a>,
    ) -> (Result<Transfer>, FileTimings) {
        let Self {
            file,
            hash,
            mut timings,
        } = self;
        let result = async {
            let hash = hash?;
            let existing = FileTimings::measure(&mut timings.check, async {
                let response = api.bulk_upload_check(slice::from_ref(&hash)).await?;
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
                    if dry_run {
                        return Ok(Transfer::WouldUpload(hash));
                    }
                    activity.set(&file.source, Activity::Uploading);
                    let (sender, receiver) = enabled!(Level::DEBUG).then(oneshot::channel).unzip();
                    let start = Instant::now();
                    let result = async {
                        let request = file.try_into()?;
                        api.upload_asset(&request, sender).await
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
                    activity.set(&file.source, Activity::Checking);
                    (upload.id, upload.status == UploadStatus::Created)
                }
            };
            let asset = FileTimings::measure(&mut timings.verify, async {
                let asset = api.get_asset(&id).await?;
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
        .await;
        timings.total = timings.start.elapsed();
        (result, timings)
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
