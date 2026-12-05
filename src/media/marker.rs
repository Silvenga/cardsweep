use anyhow::{Context, Result, bail, ensure};
use procfs_core::{FromRead, process::MountInfos};
use rustix::fd::OwnedFd;
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, StatxAttributes, StatxFlags, makedev, open, openat, statat,
    statx, unlinkat,
};
use rustix::io::Errno;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use tokio::fs::symlink_metadata;

const NAME: &str = ".cardsweep";

/// A marker addressed relative to a verified, open mount root.
pub struct Marker {
    root: OwnedFd,
}

impl Marker {
    pub async fn exists_at(mount: &Path) -> Result<bool> {
        match symlink_metadata(mount.join(NAME)).await {
            Ok(metadata) if metadata.is_file() => Ok(true),
            Ok(_) => bail!("{NAME} is not a regular file"),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Pin the directory and check that it is still the selected filesystem.
    pub fn open(path: &Path, device_number: u64) -> Result<Self> {
        let root = open(
            path,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let stat = statx(
            &root,
            "",
            AtFlags::EMPTY_PATH,
            StatxFlags::BASIC_STATS | StatxFlags::MNT_ID,
        )?;
        if stat
            .stx_attributes_mask
            .contains(StatxAttributes::MOUNT_ROOT)
        {
            ensure!(
                stat.stx_attributes.contains(StatxAttributes::MOUNT_ROOT),
                "card is no longer mounted at this path"
            );
        }
        if makedev(stat.stx_dev_major, stat.stx_dev_minor) != device_number {
            // Btrfs and FUSE mounts can report a different st_dev from their backing block device.
            let source = MountInfos::from_file("/proc/self/mountinfo")?
                .into_iter()
                .find(|mount| mount.mnt_id as u64 == stat.stx_mnt_id)
                .and_then(|mount| mount.mount_source)
                .context("cannot identify the backing device of this mount")?;
            let source = Path::new(&source);
            ensure!(source.is_absolute(), "mount has no backing device path");
            let metadata = fs::metadata(source).context("cannot verify the mount source")?;
            ensure!(
                metadata.file_type().is_block_device() && metadata.rdev() == device_number,
                "path no longer belongs to the selected card"
            );
        }
        Ok(Self { root })
    }

    /// Inspect the directory entry without following a symbolic link.
    pub fn exists(&self) -> Result<bool> {
        match statat(&self.root, NAME, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => Ok(true),
            Ok(_) => bail!("{NAME} is not a regular file"),
            Err(Errno::NOENT) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Create the marker without overwriting an existing entry.
    pub fn create(&self) -> Result<bool> {
        match openat(
            &self.root,
            NAME,
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        ) {
            Ok(_) => Ok(true),
            Err(Errno::EXIST) => {
                ensure!(self.exists()?, "marker disappeared during creation");
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Remove an existing regular marker file.
    pub fn remove(&self) -> Result<bool> {
        if !self.exists()? {
            return Ok(false);
        }
        match unlinkat(&self.root, NAME, AtFlags::empty()) {
            Ok(()) => Ok(true),
            Err(Errno::NOENT) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}
