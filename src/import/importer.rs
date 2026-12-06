use super::card::ImportCard;
use super::exiftool::{Capture, ExifTool};
use super::plan::{FilePlan, Group, ImportPlan};
use super::progress::{ActiveFiles, Activity, transfer_row};
use super::stack::StackReconciler;
use super::summary::ImportSummary;
use super::timing::human_duration;
use super::transfer::{AssetTransfer, Transfer};
use crate::immich::Immich;
use anyhow::Result;
use console::Term;
use futures_util::{StreamExt, stream};
use indicatif::{DecimalBytes, ProgressBar, ProgressState, ProgressStyle};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::pin::pin;
use std::time::Instant;
use tokio::fs::remove_file;
use tokio::signal::ctrl_c;
use tracing::{Level, debug, enabled, info, warn};

struct ImportProgress {
    bar: ProgressBar,
    files: usize,
    stacks: usize,
}

impl ImportProgress {
    fn refresh(&self, summary: &ImportSummary) {
        self.bar.set_prefix(summary.progress_label(
            self.files,
            self.stacks,
            self.bar.position(),
            self.bar.length().unwrap_or_default(),
        ));
    }

    fn record(
        &mut self,
        file: &FilePlan,
        result: Result<Transfer>,
        summary: &mut ImportSummary,
    ) -> Option<Transfer> {
        match result {
            Ok(done) => {
                if summary.dry_run {
                    done.log_preview(file, &self.bar);
                }
                match &done {
                    Transfer::WouldUpload(_) | Transfer::Uploaded(_) => summary.uploaded += 1,
                    Transfer::PlannedCopy(_) => summary.planned_copies += 1,
                    Transfer::Reused(_) => summary.reused += 1,
                }
                self.bar.inc(file.source.size_bytes);
                self.refresh(summary);
                Some(done)
            }
            Err(error) => {
                summary.failed += 1;
                self.bar.suspend(|| {
                    warn!("Failed to import {}: {error:#}", file.source.path.display())
                });
                None
            }
        }
    }
}

pub struct Importer {
    api: Immich,
    exiftool: ExifTool,
    dry_run: bool,
    delete: bool,
    concurrency: NonZeroUsize,
}

struct PendingGroup {
    started: Instant,
    remaining: usize,
    slots: Vec<Option<Transfer>>,
}

impl Importer {
    pub fn new(
        api: Immich,
        exiftool: ExifTool,
        dry_run: bool,
        delete: bool,
        concurrency: NonZeroUsize,
    ) -> Self {
        Self {
            api,
            exiftool,
            dry_run,
            delete,
            concurrency,
        }
    }

    pub async fn run(
        &self,
        cards: &[ImportCard],
        discovery_errors: usize,
    ) -> Result<ImportSummary> {
        let mut summary = ImportSummary {
            dry_run: self.dry_run,
            discovery_errors,
            ..ImportSummary::default()
        };
        let mode = if self.dry_run {
            "Importing (Dry-Run)"
        } else {
            "Importing"
        };
        let paths: Vec<_> = cards
            .iter()
            .map(|card| card.mount.display().to_string())
            .collect();
        writeln!(io::stderr(), "{mode}: {}", paths.join(", "))?;
        let captures = self.read_cards(cards, &mut summary).await?;
        let plan = ImportPlan::from_captures(captures);
        if summary.failed > 0 {
            writeln!(
                io::stderr(),
                "Excluded: {} with unreadable metadata",
                summary.failed
            )?;
        }
        self.run_plan(&plan, &mut summary).await?;
        Ok(summary)
    }

    async fn run_plan(&self, plan: &ImportPlan, summary: &mut ImportSummary) -> Result<()> {
        let cleanup = self.delete && summary.discovery_errors == 0 && summary.failed == 0;
        if self.delete && !cleanup {
            warn!("Skipping deletion: card discovery or metadata reading was incomplete");
        }
        let total_bytes = plan
            .groups
            .iter()
            .flat_map(|group| &group.files)
            .map(|f| f.source.size_bytes)
            .sum();
        let terminal = Term::stderr();
        let mut progress = ImportProgress {
            bar: ProgressBar::new(total_bytes).with_style(
                ProgressStyle::with_template("{prefix}\n{transfer_row}\n{msg}")?.with_key(
                    "transfer_row",
                    move |state: &ProgressState, out: &mut dyn fmt::Write| {
                        out.write_str(&transfer_row(
                            terminal.size().1,
                            state.fraction(),
                            state.per_sec() as u64,
                        ))
                        .unwrap();
                    },
                ),
            ),
            files: plan.file_count(),
            stacks: plan.stack_count(),
        };
        let concurrency = self.concurrency.get();
        let bar = progress.bar.clone();
        let active = ActiveFiles::new(bar.clone());
        let files = plan
            .groups
            .iter()
            .enumerate()
            .flat_map(|(group_index, group)| {
                group
                    .files
                    .iter()
                    .enumerate()
                    .map(move |(position, file)| (group_index, position, file))
            });
        // `then` reads one checksum at a time. Only the subsequent network operations overlap.
        let jobs = stream::iter(files)
            .then(|(group, position, file)| {
                active.set(&file.source, Activity::Checking);
                async move { (group, position, AssetTransfer::hash(file).await) }
            })
            .map(|(group, position, transfer)| {
                let active = &active;
                async move {
                    let (result, timings) = transfer.run(&self.api, self.dry_run, active).await;
                    (group, position, result, timings)
                }
            })
            .buffer_unordered(concurrency);
        let mut jobs = pin!(jobs);
        let mut pending = BTreeMap::new();
        let mut planned_uploads = BTreeSet::new();
        let mut interrupt = pin!(ctrl_c());
        progress.refresh(summary);
        loop {
            let next_group = async {
                while let Some((index, position, mut result, timings)) = jobs.next().await {
                    let group = &plan.groups[index];
                    let file = &group.files[position];
                    active.finish(&file.source);
                    if let Ok(Transfer::WouldUpload(hash)) = &result
                        && !planned_uploads.insert(hash.clone())
                    {
                        result = Ok(Transfer::PlannedCopy(hash.clone()));
                    }
                    timings.log(file, &result, &bar);
                    let state = pending.entry(index).or_insert_with(|| PendingGroup {
                        started: timings.start,
                        remaining: group.files.len(),
                        slots: (0..group.files.len()).map(|_| None).collect(),
                    });
                    state.started = state.started.min(timings.start);
                    state.slots[position] = progress.record(file, result, summary);
                    state.remaining -= 1;
                    if state.remaining == 0 {
                        let finished = pending.remove(&index).expect("completed group is pending");
                        let complete = self
                            .finish_group(group, finished.slots, &mut progress, summary)
                            .await;
                        if enabled!(Level::DEBUG) {
                            let elapsed = finished.started.elapsed();
                            bar.suspend(|| {
                                debug!(cover = %group.files[0].source.path.display(), files = group.files.len(),
                                    total = %human_duration(elapsed), success = complete, "Group timing");
                            });
                        }
                        return Some((group, complete));
                    }
                }
                None
            };
            let Some((group, complete)) = (tokio::select! {
                biased;
                signal = &mut interrupt, if cleanup => {
                    signal?;
                    summary.interrupted = true;
                    break;
                }
                result = next_group => result,
            }) else {
                break;
            };
            if complete && cleanup {
                // Finish all unlinks in this group before observing Ctrl-C again.
                self.delete_group(group, &progress.bar, summary).await;
            }
            active.refresh();
        }
        progress.bar.finish_and_clear();
        Ok(())
    }

    async fn finish_group(
        &self,
        group: &Group,
        slots: Vec<Option<Transfer>>,
        progress: &mut ImportProgress,
        summary: &mut ImportSummary,
    ) -> bool {
        let Some(results) = slots.into_iter().collect::<Option<Vec<_>>>() else {
            summary.pending += usize::from(group.files.len() > 1);
            return false;
        };
        if group.files.len() > 1 {
            let reconciler = StackReconciler {
                api: &self.api,
                dry_run: self.dry_run,
            };
            let start = Instant::now();
            let result = reconciler
                .reconcile(group, &results, summary, &progress.bar)
                .await;
            if enabled!(Level::DEBUG) {
                let elapsed = start.elapsed();
                progress.bar.suspend(|| debug!(cover = %group.files[0].source.path.display(), files = group.files.len(), total = %human_duration(elapsed), success = result.is_ok(), "Stack timing"));
            }
            match result {
                Ok(false) => progress.stacks -= 1,
                Ok(true) => (),
                Err(error) => {
                    summary.pending += 1;
                    progress.bar.suspend(|| {
                        warn!(
                            "Stack incomplete for {}: {error:#}",
                            group.files[0].source.path.display()
                        )
                    });
                    return false;
                }
            }
            progress.refresh(summary);
        }
        true
    }

    async fn delete_group(
        &self,
        group: &Group,
        progress: &ProgressBar,
        summary: &mut ImportSummary,
    ) {
        for file in &group.files {
            let source = &file.source;
            if self.dry_run {
                progress.suspend(|| info!("Would delete {}", source.path.display()));
            } else {
                progress.set_message(format!("Deleting {}", source.relative.display()));
                if let Err(error) = remove_file(&source.path).await {
                    summary.cleanup_errors += 1;
                    progress.suspend(|| warn!("Cannot delete {}: {error}", source.path.display()));
                    continue;
                }
            }
            summary.deleted += 1;
            summary.deleted_bytes += source.size_bytes;
        }
    }

    async fn read_cards(
        &self,
        cards: &[ImportCard],
        summary: &mut ImportSummary,
    ) -> Result<Vec<Capture>> {
        let mut batches = Vec::new();
        let mut total = 0;
        let mut total_bytes = 0u64;
        for card in cards {
            let (files, errors) = card.discover().await?;
            summary.discovery_errors += errors;
            total += files.len();
            total_bytes += files.iter().map(|file| file.size_bytes).sum::<u64>();
            batches.push((card, files));
        }
        let unit = if total == 1 { "file" } else { "files" };
        writeln!(
            io::stderr(),
            "Found {total} {unit} ({})",
            DecimalBytes(total_bytes)
        )?;
        let progress = ProgressBar::new(total as u64).with_style(ProgressStyle::with_template(
            "Reading metadata {pos}/{len}",
        )?);
        progress.tick();
        let mut captures = Vec::new();
        for (card, files) in batches {
            let mut remaining = files.into_iter();
            while remaining.len() > 0 {
                let batch: Vec<_> = remaining.by_ref().take(64).collect();
                let n = batch.len();
                match self.exiftool.read_batch(&card.mount, batch).await {
                    Ok((items, errors)) => {
                        captures.extend(items);
                        summary.failed += errors;
                    }
                    Err(error) => {
                        progress.suspend(|| {
                            warn!(
                                "Cannot read metadata on {}: {error:#}",
                                card.mount.display()
                            )
                        });
                        summary.failed += n;
                    }
                }
                progress.inc(n as u64);
            }
        }
        progress.finish_and_clear();
        Ok(captures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::plan::{FilePlan, Group};
    use crate::import::source::{FileKind, Source};
    use serde_json::{Value, json};
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tempfile::tempdir;
    use wiremock::matchers::{body_json, body_string_contains, method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    fn plan(directory: &Path) -> Result<ImportPlan> {
        let file = |name: &str, raw: bool| -> Result<FilePlan> {
            let path = directory.join(name);
            fs::write(&path, name)?;
            Ok(FilePlan {
                source: Source {
                    path,
                    relative: name.into(),
                    modified: "2026-12-02T13:36:03Z".parse()?,
                    kind: if raw {
                        FileKind::SonyRaw
                    } else {
                        FileKind::Jpeg
                    },
                    size_bytes: name.len() as u64,
                },
                created: if raw {
                    "2026-12-02T07:36:03.001-06:00"
                } else {
                    "2026-12-02T07:36:03-06:00"
                }
                .parse()?,
                override_date: raw,
            })
        };
        Ok(ImportPlan {
            groups: vec![
                Group {
                    files: vec![file("first.jpg", false)?, file("first.arw", true)?],
                },
                Group {
                    files: vec![file("next.jpg", false)?],
                },
            ],
        })
    }

    #[tokio::test]
    async fn when_importing_two_groups_then_the_first_stack_should_be_verified_before_checking_the_next_original()
    -> Result<()> {
        let directory = tempdir()?;
        let plan = plan(directory.path())?;
        let server = MockServer::start().await;
        let stacked = Arc::new(AtomicBool::new(false));
        for file in plan.groups.iter().flat_map(|g| &g.files) {
            let id = file.source.relative.to_str().unwrap().to_owned();
            let checksum = file.source.checksum().await?;
            Mock::given(method("POST")).and(path("/api/assets/bulk-upload-check"))
                .and(body_json(json!({"assets":[{"id":checksum,"checksum":checksum}]})))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results":[{"id":checksum,"action":"reject","reason":"duplicate","assetId":id}]})))
                .mount(&server).await;
            let stacked = Arc::clone(&stacked);
            Mock::given(method("GET")).and(path(format!("/api/assets/{id}"))).respond_with(move |_: &Request| {
                let stack = (id != "next.jpg" && stacked.load(Ordering::SeqCst)).then(|| json!({"id":"pair"}));
                ResponseTemplate::new(200).set_body_json(json!({"id":id,"checksum":checksum,"isTrashed":false,"isOffline":false,"fileCreatedAt":"2020-01-01T00:00:00Z","stack":stack}))
            }).mount(&server).await;
        }
        let stack = json!({"id":"pair","primaryAssetId":"first.jpg","assets":[{"id":"first.jpg"},{"id":"first.arw"}]});
        Mock::given(method("GET"))
            .and(path("/api/stacks/pair"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&stack))
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/stacks"))
            .and(body_json(json!({"assetIds":["first.jpg","first.arw"]})))
            .respond_with(move |_: &Request| {
                stacked.store(true, Ordering::SeqCst);
                ResponseTemplate::new(201).set_body_json(&stack)
            })
            .expect(1)
            .mount(&server)
            .await;
        let importer = Importer::new(
            Immich::new(server.uri().parse()?, "key")?,
            ExifTool,
            false,
            false,
            NonZeroUsize::MIN,
        );
        let mut first = ImportSummary::default();
        let mut rerun = ImportSummary::default();

        importer.run_plan(&plan, &mut first).await?;
        assert!(
            plan.groups
                .iter()
                .flat_map(|g| &g.files)
                .all(|f| f.source.path.is_file())
        );
        let requests = server.received_requests().await.unwrap();
        let importer = Importer {
            delete: true,
            ..importer
        };
        importer.run_plan(&plan, &mut rerun).await?;

        let paths: Vec<_> = requests.iter().map(|request| request.url.path()).collect();
        assert_eq!(
            paths,
            [
                "/api/assets/bulk-upload-check",
                "/api/assets/first.jpg",
                "/api/assets/bulk-upload-check",
                "/api/assets/first.arw",
                "/api/stacks",
                "/api/stacks/pair",
                "/api/assets/bulk-upload-check",
                "/api/assets/next.jpg"
            ]
        );
        assert!(first.is_complete() && rerun.is_complete());
        assert_eq!((first.reused, first.created), (3, 1));
        assert_eq!((rerun.reused, rerun.unchanged), (3, 1));
        assert_eq!((rerun.deleted, rerun.deleted_bytes), (3, 26));
        assert!(
            plan.groups
                .iter()
                .flat_map(|g| &g.files)
                .all(|f| !f.source.path.exists())
        );
        Ok(())
    }

    #[tokio::test]
    async fn when_uploads_finish_out_of_order_then_a_stack_should_still_use_plan_order()
    -> Result<()> {
        use std::time::Duration;

        let directory = tempdir()?;
        let plan = plan(directory.path())?;
        let server = MockServer::start().await;
        for file in plan.groups.iter().flat_map(|g| &g.files) {
            let name = file.source.relative.to_str().unwrap();
            let hash = file.source.checksum().await?;
            Mock::given(method("POST"))
                .and(path("/api/assets/bulk-upload-check"))
                .and(body_json(json!({"assets":[{"id":hash,"checksum":hash}]})))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"results":[{"id":hash,"action":"accept"}]})),
                )
                .mount(&server)
                .await;
            let mut upload =
                ResponseTemplate::new(201).set_body_json(json!({"id":name,"status":"created"}));
            if name == "first.jpg" {
                upload = upload.set_delay(Duration::from_millis(80));
            }
            Mock::given(method("POST"))
                .and(path("/api/assets"))
                .and(body_string_contains(name))
                .respond_with(upload)
                .mount(&server)
                .await;
            Mock::given(method("GET")).and(path(format!("/api/assets/{name}"))).respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":name,"checksum":hash,"isTrashed":false,"isOffline":false,"fileCreatedAt":"2026-12-02T13:36:03Z"}))).mount(&server).await;
        }
        let stack = json!({"id":"pair","primaryAssetId":"first.jpg","assets":[{"id":"first.jpg"},{"id":"first.arw"}]});
        let singleton = directory.path().join("next.jpg");
        let created = ResponseTemplate::new(201).set_body_json(&stack);
        Mock::given(method("POST"))
            .and(path("/api/stacks"))
            .and(body_json(json!({"assetIds":["first.jpg","first.arw"]})))
            .respond_with(move |_: &Request| {
                if singleton.exists() {
                    ResponseTemplate::new(409)
                } else {
                    created.clone()
                }
            })
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/stacks/pair"))
            .respond_with(ResponseTemplate::new(200).set_body_json(stack))
            .expect(1)
            .mount(&server)
            .await;
        let importer = Importer::new(
            Immich::new(server.uri().parse()?, "key")?,
            ExifTool,
            false,
            true,
            NonZeroUsize::new(3).unwrap(),
        );
        let mut summary = ImportSummary::default();

        importer.run_plan(&plan, &mut summary).await?;

        let requests = server.received_requests().await.unwrap();
        let verified: Vec<_> = requests
            .iter()
            .filter(|r| r.method.as_str() == "GET")
            .map(|r| r.url.path())
            .collect();
        assert!(
            verified
                .iter()
                .position(|p| *p == "/api/assets/first.arw")
                .unwrap()
                < verified
                    .iter()
                    .position(|p| *p == "/api/assets/first.jpg")
                    .unwrap()
        );
        assert!(summary.is_complete());
        assert_eq!(
            (summary.uploaded, summary.created, summary.deleted),
            (3, 1, 3)
        );
        Ok(())
    }

    #[tokio::test]
    async fn when_dry_running_new_files_then_import_should_only_check_one_checksum_at_a_time()
    -> Result<()> {
        let directory = tempdir()?;
        let plan = plan(directory.path())?;
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/assets/bulk-upload-check"))
            .respond_with(|request: &Request| {
                let body: Value = request.body_json().unwrap();
                let assets = body["assets"].as_array().unwrap();
                assert_eq!(assets.len(), 1);
                ResponseTemplate::new(200)
                    .set_body_json(json!({"results":[{"id":assets[0]["id"],"action":"accept"}]}))
            })
            .expect(3)
            .mount(&server)
            .await;
        let importer = Importer::new(
            Immich::new(server.uri().parse()?, "key")?,
            ExifTool,
            true,
            false,
            NonZeroUsize::new(2).unwrap(),
        );
        let mut summary = ImportSummary {
            dry_run: true,
            ..ImportSummary::default()
        };

        importer.run_plan(&plan, &mut summary).await?;

        assert!(summary.is_complete());
        assert_eq!((summary.uploaded, summary.created), (3, 1));
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
        Ok(())
    }

    #[tokio::test]
    async fn when_metadata_matches_then_preview_and_import_should_upload_only_distinct_contents()
    -> Result<()> {
        for contents in [vec!["raw-A", "raw-A"], vec!["raw-A", "raw-A", "raw-B"]] {
            let directory = tempdir()?;
            let server = MockServer::start().await;
            let date =
                "2026-12-02T07:36:03-06:00".parse::<chrono::DateTime<chrono::FixedOffset>>()?;
            let mut captures = Vec::new();
            let mut ids = Vec::new();
            for (card, &id) in contents.iter().enumerate() {
                let mount = directory.path().join(card.to_string());
                fs::create_dir_all(&mount)?;
                let input = mount.join("DSC1.ARW");
                fs::write(&input, id)?;
                let source = Source {
                    path: input,
                    relative: "DSC1.ARW".into(),
                    modified: date.to_utc(),
                    kind: FileKind::SonyRaw,
                    size_bytes: id.len() as u64,
                };
                let hash = source.checksum().await?;
                captures.push(Capture {
                    source,
                    date: Some(date),
                    camera: "Sony".into(),
                    shutter: Some(451),
                    sequence: Some(1),
                });
                if ids.contains(&id) {
                    continue;
                }
                ids.push(id);
                let stored = Arc::new(AtomicBool::new(false));
                let uploaded = Arc::clone(&stored);
                Mock::given(method("POST"))
                    .and(path("/api/assets"))
                    .and(body_string_contains(id))
                    .respond_with(move |_: &Request| {
                        uploaded.store(true, Ordering::SeqCst);
                        ResponseTemplate::new(201)
                            .set_body_json(json!({"id":id,"status":"created"}))
                    })
                    .expect(1)
                    .mount(&server)
                    .await;
                let checksum = hash.clone();
                let checks = contents.iter().filter(|&&s| s == id).count();
                Mock::given(method("POST")).and(path("/api/assets/bulk-upload-check"))
                    .and(body_json(json!({"assets":[{"id":hash,"checksum":hash}]})))
                    .respond_with(move |_: &Request| {
                        let result = if stored.load(Ordering::SeqCst) { json!({"id":checksum,"action":"reject","reason":"duplicate","assetId":id}) } else { json!({"id":checksum,"action":"accept"}) };
                        ResponseTemplate::new(200).set_body_json(json!({"results":[result]}))
                    }).expect((2*checks) as u64).mount(&server).await;
                Mock::given(method("GET")).and(path(format!("/api/assets/{id}")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":id,"checksum":hash,"isOffline":false,"isTrashed":false,"fileCreatedAt":date})))
                    .expect(checks as u64).mount(&server).await;
            }
            let stacks = usize::from(ids.len() > 1);
            if stacks == 1 {
                let stack = json!({"id":"stack","primaryAssetId":"raw-A","assets":[{"id":"raw-A"},{"id":"raw-B"}]});
                Mock::given(method("POST"))
                    .and(path("/api/stacks"))
                    .and(body_json(json!({"assetIds":["raw-A","raw-B"]})))
                    .respond_with(ResponseTemplate::new(201).set_body_json(&stack))
                    .expect(1)
                    .mount(&server)
                    .await;
                Mock::given(method("GET"))
                    .and(path("/api/stacks/stack"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(stack))
                    .expect(1)
                    .mount(&server)
                    .await;
            }
            let plan = ImportPlan::from_captures(captures);
            let mut preview = ImportSummary {
                dry_run: true,
                ..Default::default()
            };
            let mut live = ImportSummary::default();

            Importer::new(
                Immich::new(server.uri().parse()?, "key")?,
                ExifTool,
                true,
                true,
                NonZeroUsize::new(3).unwrap(),
            )
            .run_plan(&plan, &mut preview)
            .await?;
            assert!(
                plan.groups
                    .iter()
                    .flat_map(|g| &g.files)
                    .all(|f| f.source.path.is_file())
            );
            let preview_requests = server.received_requests().await.unwrap();
            Importer::new(
                Immich::new(server.uri().parse()?, "key")?,
                ExifTool,
                false,
                true,
                NonZeroUsize::MIN,
            )
            .run_plan(&plan, &mut live)
            .await?;

            assert!(
                preview_requests
                    .iter()
                    .all(|request| request.url.path() == "/api/assets/bulk-upload-check")
            );
            assert_eq!(preview_requests.len(), contents.len());
            assert!(preview.is_complete() && live.is_complete());
            assert_eq!(preview.deleted, contents.len());
            assert_eq!(live.deleted, contents.len());
            assert!(
                plan.groups
                    .iter()
                    .flat_map(|g| &g.files)
                    .all(|f| !f.source.path.exists())
            );
            assert_eq!(
                (
                    preview.uploaded,
                    preview.planned_copies,
                    preview.reused,
                    preview.created
                ),
                (ids.len(), 1, 0, stacks)
            );
            assert_eq!(
                (live.uploaded, live.reused, live.created),
                (ids.len(), 1, stacks)
            );
        }
        Ok(())
    }
}
