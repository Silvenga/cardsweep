use super::source::Source;
use crate::media::{Marker, Media};
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use tokio::task::spawn_blocking;
use tracing::warn;
use walkdir::{DirEntry, WalkDir};

pub struct ImportCard {
    pub mount: PathBuf,
}

impl ImportCard {
    pub async fn select(path: Option<&Path>) -> Result<(Vec<Self>, usize)> {
        let mut cards = Vec::new();
        let (volumes, inventory_errors) = Media::connect().await?.list_removable().await?;
        let mut errors = if path.is_none() { inventory_errors } else { 0 };
        for volume in volumes {
            let mount = match path {
                Some(path) => volume.mount_points.iter().find(|mount| *mount == path),
                None => volume.mount_points.first(),
            };
            let Some(mount) = mount else { continue };
            match Marker::at(mount).exists().await {
                Ok(true) => cards.push(Self {
                    mount: mount.clone(),
                }),
                Ok(false) if path.is_some() => bail!("{} is not marked", mount.display()),
                Ok(false) => (),
                Err(error) if path.is_some() => {
                    return Err(error)
                        .with_context(|| format!("Cannot check card at {}", mount.display()));
                }
                Err(error) => {
                    warn!("Cannot check card at {}: {error:#}", mount.display());
                    errors += 1;
                }
            }
        }
        if cards.is_empty()
            && let Some(path) = path
        {
            bail!("No mounted, marked card at {}", path.display());
        }
        Ok((cards, errors))
    }

    pub async fn discover(&self) -> Result<(Vec<Source>, usize)> {
        let mount = self.mount.clone();
        let result = spawn_blocking(move || {
            let mut files = Vec::new();
            let mut errors = 0;
            for entry in WalkDir::new(&mount)
                .same_file_system(true)
                .sort_by_file_name()
            {
                let source = entry
                    .map_err(anyhow::Error::from)
                    .and_then(|entry| Self::source(entry, &mount));
                match source {
                    Ok(Some(file)) => files.push(file),
                    Ok(None) => (),
                    Err(error) => {
                        errors += 1;
                        warn!("Discovery on {}: {error:#}", mount.display());
                    }
                }
            }
            (files, errors)
        })
        .await?;
        Ok(result)
    }

    fn source(entry: DirEntry, mount: &Path) -> Result<Option<Source>> {
        #[expect(
            clippy::filetype_is_file,
            reason = "only regular files are import candidates"
        )]
        if !entry.file_type().is_file() {
            return Ok(None);
        }
        let relative = entry.path().strip_prefix(mount)?;
        let extension = relative
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default();
        let raw = extension.eq_ignore_ascii_case("arw");
        if !(raw || extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg"))
        {
            return Ok(None);
        }
        ensure!(
            relative.to_str().is_some(),
            "non-UTF-8 filename: {}",
            relative.display()
        );
        let metadata = entry.metadata()?;
        Ok(Some(Source {
            path: entry.path().into(),
            relative: relative.into(),
            raw,
            size_bytes: metadata.len(),
            modified: metadata.modified()?.into(),
        }))
    }
}
