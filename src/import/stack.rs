use super::plan::{FilePlan, Group};
use super::summary::ImportSummary;
use super::transfer::Transfer;
use crate::immich::Immich;
use anyhow::{Result, ensure};
use indicatif::ProgressBar;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use tracing::{Level, debug, enabled, info, warn};

pub struct StackReconciler<'a> {
    pub api: &'a Immich,
    pub dry_run: bool,
}

impl StackReconciler<'_> {
    pub async fn reconcile(
        &self,
        group: &Group,
        transfers: &[Transfer],
        summary: &mut ImportSummary,
        progress: &ProgressBar,
    ) -> Result<bool> {
        let cover = &group.files[0].source;
        let mut ids = Vec::new();
        let mut existing = BTreeSet::new();
        let mut member_times = BTreeMap::new();
        let mut missing = BTreeSet::new();
        let mut files = Vec::new();
        for (file, transfer) in group.files.iter().zip(transfers) {
            match transfer {
                Transfer::WouldUpload(hash) | Transfer::PlannedCopy(hash) => {
                    if missing.insert(hash) {
                        files.push(file);
                    }
                }
                Transfer::Uploaded(asset) | Transfer::Reused(asset) => {
                    if let Some(stack) = &asset.stack {
                        existing.insert(stack.id.as_str());
                    }
                    if let Entry::Vacant(member) = member_times.entry(asset.id.as_str()) {
                        member.insert(file.created);
                        ids.push(asset.id.as_str());
                        files.push(file);
                    }
                }
            }
        }
        if files.len() < 2 {
            return Ok(false);
        }
        ensure!(
            existing.len() <= 1,
            "files already belong to different stacks"
        );
        let current = match existing.first() {
            Some(id) => {
                progress.set_message(format!("Checking stack {}", cover.relative.display()));
                Some(self.api.get_stack(id).await?)
            }
            None => None,
        };
        if let Some(stack) = &current {
            ensure!(
                stack
                    .assets
                    .iter()
                    .all(|a| member_times.contains_key(a.id.as_str())),
                "the stack in Immich contains other files"
            );
        }
        let action = match current.as_ref() {
            None => StackAction::Create,
            Some(stack) if stack.assets.len() != files.len() => StackAction::Complete,
            Some(stack) if Some(stack.primary_asset_id.as_str()) != ids.first().copied() => {
                StackAction::SetCover(stack.id.clone())
            }
            Some(_) => StackAction::Keep,
        };
        if self.dry_run && (!matches!(action, StackAction::Keep) || enabled!(Level::DEBUG)) {
            progress.suspend(|| action.log_preview(&files));
        }
        let observed = match &action {
            StackAction::Keep => current,
            _ if self.dry_run => None,
            StackAction::Create | StackAction::Complete => {
                let activity = if matches!(action, StackAction::Create) {
                    "Creating"
                } else {
                    "Updating"
                };
                progress.set_message(format!("{activity} stack {}", cover.relative.display()));
                let created = self.api.create_stack(&ids).await?;
                Some(self.api.get_stack(&created.id).await?)
            }
            StackAction::SetCover(id) => {
                progress.set_message(format!("Updating stack {}", cover.relative.display()));
                self.api.update_stack_primary(id, ids[0]).await?;
                Some(self.api.get_stack(id).await?)
            }
        };
        if let Some(stack) = observed {
            let actual: BTreeSet<_> = stack.assets.iter().map(|a| a.id.as_str()).collect();
            ensure!(
                stack.primary_asset_id == ids[0]
                    && stack.assets.len() == ids.len()
                    && actual.iter().eq(member_times.keys()),
                "the stack in Immich has different files or a different cover"
            );
            if !stack
                .assets
                .iter()
                .map(|a| member_times[a.id.as_str()])
                .is_sorted()
            {
                progress.suspend(|| {
                    warn!(
                        "Files are in a different order in Immich for stack with cover {}",
                        cover.path.display()
                    )
                });
            }
        }
        match action {
            StackAction::Create => summary.created += 1,
            StackAction::Complete | StackAction::SetCover(_) => summary.updated += 1,
            StackAction::Keep => summary.unchanged += 1,
        }
        Ok(true)
    }
}

enum StackAction {
    Create,
    Complete,
    SetCover(String),
    Keep,
}

impl StackAction {
    fn log_preview(&self, files: &[&FilePlan]) {
        let cover = files[0].source.path.display();
        match self {
            Self::Keep => debug!("Stack unchanged: cover {cover}"),
            Self::SetCover(_) => info!("Would set stack cover to {cover}"),
            Self::Create | Self::Complete => {
                let verb = if matches!(self, Self::Create) {
                    "create"
                } else {
                    "update"
                };
                info!(
                    "Would {verb} stack of {} files with cover {cover}",
                    files.len()
                );
                debug!(
                    "Stack files in order: {}",
                    files
                        .iter()
                        .map(|f| f.source.path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
        }
    }
}
