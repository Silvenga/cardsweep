use super::source::Source;
use crate::media::Media;
use anyhow::{Context, Result, bail, ensure};
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use tokio::task::spawn_blocking;
use tracing::warn;
use walkdir::{DirEntry, WalkDir};

pub struct ImportCard {
    pub mount: PathBuf,
    directory: OwnedFd,
}

impl ImportCard {
    pub async fn select(path: Option<&Path>) -> Result<(Vec<Self>, usize)> {
        let mut cards = Vec::new();
        let mut errors = 0;
        for volume in Media::connect().await?.list_removable().await? {
            let mount = match path {
                Some(path) => volume.mount_points.iter().find(|mount| *mount == path),
                None => volume.mount_points.first(),
            };
            let Some(mount) = mount else { continue };
            match volume.marked_directory(mount.clone()).await {
                Ok(Some(directory)) => cards.push(Self {
                    mount: mount.clone(),
                    directory,
                }),
                Ok(None) if path.is_some() => bail!("{} is not marked", mount.display()),
                Ok(None) => (),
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

    pub fn directory_path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}/.", self.directory.as_raw_fd()))
    }

    pub async fn discover(&self) -> Result<(Vec<Source>, usize)> {
        let directory = self.directory_path();
        let mount = self.mount.clone();
        let result = spawn_blocking(move || {
            let mut files = Vec::new();
            let mut errors = 0;
            for entry in WalkDir::new(&directory)
                .same_file_system(true)
                .sort_by_file_name()
            {
                let source = entry
                    .map_err(anyhow::Error::from)
                    .and_then(|entry| Self::source(entry, &mount, &directory));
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

    fn source(entry: DirEntry, mount: &Path, directory: &Path) -> Result<Option<Source>> {
        #[expect(
            clippy::filetype_is_file,
            reason = "only regular files are import candidates"
        )]
        if !entry.file_type().is_file() {
            return Ok(None);
        }
        let relative = entry.path().strip_prefix(directory)?;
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
            path: mount.join(relative),
            input: entry.path().into(),
            relative: relative.into(),
            raw,
            size_bytes: metadata.len(),
            modified: metadata.modified()?.into(),
        }))
    }
}
