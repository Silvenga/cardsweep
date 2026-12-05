use super::marker::Marker;
use anyhow::{Context, Result};
use bytesize::ByteSize;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use tokio::task::spawn_blocking;
use udisks2::zbus::fdo::ManagedObjects;
use udisks2::zbus::names::OwnedInterfaceName;
use udisks2::zbus::{ObjectPath, OwnedVariant};

/// A filesystem on a removable drive.
pub struct Volume {
    pub device_number: u64,
    pub device: PathBuf,
    pub mount_points: Vec<PathBuf>,
    pub size_bytes: ByteSize,
}

impl Volume {
    /// Pin a selected mount only when it has a regular marker file.
    pub async fn marked_directory(&self, path: PathBuf) -> Result<Option<OwnedFd>> {
        let device = self.device_number;
        spawn_blocking(move || {
            let marker = Marker::open(&path, device)?;
            Ok(marker.exists()?.then(|| marker.into_directory()))
        })
        .await?
    }

    /// Decode a filesystem backed by a removable drive in the UDisks2 snapshot.
    pub fn from_removable_filesystem(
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
            device_number: u64::try_from(
                block.get("DeviceNumber").context("Missing device number")?,
            )
            .context("Invalid device number")?,
            device: decode_path(&device),
            mount_points: mounts.iter().map(|mount| decode_path(mount)).collect(),
            size_bytes: ByteSize::b(size),
        }))
    }

    /// The first mount point, or the device node for an unmounted filesystem.
    pub fn display_path(&self) -> &Path {
        self.mount_points.first().unwrap_or(&self.device)
    }

    /// Return the marker state, or None if the volume is unmounted.
    pub async fn marked(&self) -> Result<Option<bool>> {
        let Some(path) = self.mount_points.first().cloned() else {
            return Ok(None);
        };
        let device_number = self.device_number;
        spawn_blocking(move || Marker::open(&path, device_number)?.exists())
            .await?
            .map(Some)
    }
}

fn decode_path(bytes: &[u8]) -> PathBuf {
    OsStr::from_bytes(bytes.strip_suffix(&[0]).unwrap_or(bytes)).into()
}
