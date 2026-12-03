use anyhow::{Context, Result};
use bytesize::ByteSize;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use tracing::warn;
use udisks2::Client;
use udisks2::zbus::fdo::ManagedObjects;
use udisks2::zbus::names::OwnedInterfaceName;
use udisks2::zbus::{ObjectPath, OwnedVariant};

/// Access to the system's removable media through UDisks2.
pub struct Media {
    client: Client,
}

/// A filesystem on a removable drive.
pub struct Volume {
    pub device: PathBuf,
    pub mount_points: Vec<PathBuf>,
    pub size_bytes: ByteSize,
}

impl Volume {
    fn from_removable_filesystem(
        interfaces: &HashMap<OwnedInterfaceName, HashMap<String, OwnedVariant>>,
        objects: &ManagedObjects,
    ) -> Result<Option<Self>> {
        let Some(filesystem) = interfaces.get("org.freedesktop.UDisks2.Filesystem") else {
            return Ok(None);
        };
        let block = interfaces
            .get("org.freedesktop.UDisks2.Block")
            .context("Missing UDisks2 block interface")?;
        let drive_path =
            <&ObjectPath>::try_from(block.get("Drive").context("Missing block drive")?)
                .context("Invalid block drive")?;
        if drive_path.as_str() == "/" {
            return Ok(None);
        }
        let drive = objects
            .get(drive_path)
            .and_then(|interfaces| interfaces.get("org.freedesktop.UDisks2.Drive"))
            .with_context(|| format!("Missing UDisks2 drive {drive_path}"))?;
        if !bool::try_from(
            drive
                .get("Removable")
                .context("Missing drive removable flag")?,
        )
        .context("Invalid drive removable flag")?
        {
            return Ok(None);
        }

        let device = Vec::<u8>::try_from(
            block
                .get("Device")
                .context("Missing block device")?
                .try_clone()?,
        )
        .context("Invalid block device")?;
        let mounts = Vec::<Vec<u8>>::try_from(
            filesystem
                .get("MountPoints")
                .context("Missing filesystem mount points")?
                .try_clone()?,
        )
        .context("Invalid filesystem mount points")?;
        let size = u64::try_from(block.get("Size").context("Missing block size")?)
            .context("Invalid block size")?;
        Ok(Some(Self {
            device: decode_path(&device),
            mount_points: mounts.iter().map(|mount| decode_path(mount)).collect(),
            size_bytes: ByteSize::b(size),
        }))
    }

    /// The first mount point, or the device node for an unmounted filesystem.
    pub fn display_path(&self) -> &Path {
        self.mount_points.first().unwrap_or(&self.device)
    }
}

impl Media {
    /// Connect to UDisks2 on the system bus.
    pub async fn connect() -> Result<Self> {
        let client = Client::new().await.context("Cannot connect to UDisks2")?;
        Ok(Self { client })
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

fn decode_path(bytes: &[u8]) -> PathBuf {
    OsStr::from_bytes(bytes.strip_suffix(&[0]).unwrap_or(bytes)).into()
}
