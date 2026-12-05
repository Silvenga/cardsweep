use super::source::{FileKind, Source};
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
                .into_iter()
                .filter_entry(|entry| {
                    let relative = entry
                        .path()
                        .strip_prefix(&mount)
                        .ok()
                        .and_then(Path::to_str);
                    !relative.is_some_and(|path| {
                        path.eq_ignore_ascii_case("PRIVATE/M4ROOT/SUB")
                            || path.eq_ignore_ascii_case("PRIVATE/M4ROOT/THMBNL")
                    })
                })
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
        let kind =
            if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
                FileKind::Jpeg
            } else if extension.eq_ignore_ascii_case("arw") {
                FileKind::SonyRaw
            } else if extension.eq_ignore_ascii_case("mp4")
                && relative
                    .parent()
                    .and_then(Path::to_str)
                    .is_some_and(|path| path.eq_ignore_ascii_case("PRIVATE/M4ROOT/CLIP"))
            {
                FileKind::SonyVideo
            } else {
                return Ok(None);
            };
        ensure!(
            relative.to_str().is_some(),
            "non-UTF-8 filename: {}",
            relative.display()
        );
        let metadata = entry.metadata()?;
        Ok(Some(Source {
            path: entry.path().into(),
            relative: relative.into(),
            kind,
            size_bytes: metadata.len(),
            modified: metadata.modified()?.into(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[tokio::test]
    async fn when_scanning_a_sony_card_then_discovery_should_select_photos_and_original_mp4_clips()
    -> Result<()> {
        let directory = tempdir()?;
        let card = ImportCard {
            mount: directory.path().into(),
        };
        for name in [
            "DCIM/001.JPEG",
            "DCIM/001.ArW",
            "Private/m4root/Clip/C0002.mP4",
            "Private/m4root/Clip/C0002M01.XML",
            "Private/m4root/Clip/nested/C0002.MP4",
            "Private/m4root/sub/C0002S03.MP4",
            "Private/m4root/thmbnl/nested/C0002T01.JPG",
            "DCIM/other.mp4",
            "PRIVATE/AVCHD/BDMV/STREAM/00001.MTS",
        ] {
            let path = card.mount.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, b"fixture")?;
        }

        let (files, errors) = card.discover().await?;

        assert_eq!(errors, 0);
        let found: Vec<_> = files
            .iter()
            .map(|file| (file.relative.as_path(), file.kind))
            .collect();
        assert_eq!(
            found,
            [
                (Path::new("DCIM/001.ArW"), FileKind::SonyRaw),
                (Path::new("DCIM/001.JPEG"), FileKind::Jpeg),
                (
                    Path::new("Private/m4root/Clip/C0002.mP4"),
                    FileKind::SonyVideo
                ),
            ]
        );
        Ok(())
    }
}
