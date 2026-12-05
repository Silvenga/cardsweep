use anyhow::{Result, bail, ensure};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use tokio::fs::{OpenOptions, remove_file, symlink_metadata};

const NAME: &str = ".cardsweep";

pub struct Marker {
    path: PathBuf,
}

impl Marker {
    pub fn at(mount: &Path) -> Self {
        Self {
            path: mount.join(NAME),
        }
    }

    pub async fn exists(&self) -> Result<bool> {
        match symlink_metadata(&self.path).await {
            Ok(metadata) if metadata.is_file() => Ok(true),
            Ok(_) => bail!("{NAME} is not a regular file"),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn create(&self) -> Result<bool> {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.path)
            .await
        {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                ensure!(self.exists().await?, "marker disappeared during creation");
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    pub async fn remove(&self) -> Result<bool> {
        if !self.exists().await? {
            return Ok(false);
        }
        match remove_file(&self.path).await {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[tokio::test]
    async fn when_marking_twice_then_the_marker_should_keep_its_contents() -> Result<()> {
        let directory = tempdir()?;
        let marker = Marker::at(directory.path());

        assert!(marker.create().await?);
        fs::write(directory.path().join(NAME), b"existing marker")?;
        assert!(!marker.create().await?);

        assert_eq!(fs::read(directory.path().join(NAME))?, b"existing marker");
        assert!(marker.remove().await?);
        assert!(!marker.remove().await?);
        Ok(())
    }

    #[tokio::test]
    async fn when_the_marker_is_a_symlink_then_marker_operations_should_leave_it_alone()
    -> Result<()> {
        let directory = tempdir()?;
        let path = directory.path().join(NAME);
        symlink("missing", &path)?;
        let marker = Marker::at(directory.path());

        assert!(marker.exists().await.is_err());
        assert!(marker.create().await.is_err());
        assert!(marker.remove().await.is_err());
        assert!(path.is_symlink());
        Ok(())
    }
}
