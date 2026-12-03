use super::Volume;
use super::marker::Marker;
use anyhow::{Context, Result, bail};
use std::path::Path;
use tokio::task::spawn_blocking;
use tracing::warn;
use udisks2::Client;

/// Access to the system's removable media through UDisks2.
pub struct Media {
    client: Client,
}

impl Media {
    /// Connect to UDisks2 on the system bus.
    pub async fn connect() -> Result<Self> {
        let client = Client::new().await.context("Cannot connect to UDisks2")?;
        Ok(Self { client })
    }

    /// Create the volume marker, returning true if it was created.
    pub async fn mark(&self, path: &Path) -> Result<bool> {
        self.change_marker(path, Marker::create).await
    }

    /// Remove the volume marker, returning true if it was removed.
    pub async fn unmark(&self, path: &Path) -> Result<bool> {
        self.change_marker(path, Marker::remove).await
    }

    async fn change_marker(
        &self,
        path: &Path,
        change: fn(&Marker) -> Result<bool>,
    ) -> Result<bool> {
        for volume in self.list_removable().await? {
            if volume.device == path && volume.mount_points.is_empty() {
                bail!("filesystem is not mounted");
            }
            if let Some(mount) = volume.mount_points.into_iter().find(|mount| mount == path) {
                return spawn_blocking(move || {
                    change(&Marker::open(&mount, volume.device_number)?)
                })
                .await?;
            }
        }
        bail!("path is not the mount root of a removable filesystem")
    }

    /// Read one snapshot of the filesystems and their parent drives.
    pub async fn list_removable(&self) -> Result<Vec<Volume>> {
        let objects = self
            .client
            .object_manager()
            .get_managed_objects()
            .await
            .context("Cannot enumerate devices with UDisks2")?;
        let mut volumes = Vec::new();
        #[expect(
            clippy::iter_over_hash_type,
            reason = "volumes are sorted by path before returning"
        )]
        for (path, interfaces) in &objects {
            match Volume::from_removable_filesystem(interfaces, &objects) {
                Ok(Some(volume)) => volumes.push(volume),
                Ok(None) => (),
                Err(error) => {
                    warn!(object = %path, %error, "Skipping unreadable UDisks2 filesystem")
                }
            }
        }
        volumes.sort_by(|a, b| {
            a.display_path()
                .cmp(b.display_path())
                .then(a.device.cmp(&b.device))
        });
        Ok(volumes)
    }
}
