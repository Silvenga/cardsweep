use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs::{self, DirBuilder, File};
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use url::Url;

#[derive(Serialize, Deserialize)]
pub struct Credentials {
    pub url: Url,
    pub api_key: String,
}

impl Credentials {
    pub fn path() -> Result<PathBuf> {
        let config = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::home_dir().map(|home| home.join(".config")))
            .context("Cannot determine the user config directory")?;
        Ok(config.join("cardsweep/credentials.json"))
    }

    pub fn load(path: &Path) -> Result<Option<Self>> {
        let file = match File::open(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            result => result.with_context(|| format!("Cannot open {}", path.display()))?,
        };
        serde_json::from_reader(file)
            .map(Some)
            .with_context(|| format!("Cannot read credentials from {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let directory = path.parent().context("Missing credentials directory")?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let mut file = NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(file.as_file_mut(), self)?;
        file.persist(path)?;
        Ok(())
    }

    pub fn remove(path: &Path) -> Result<()> {
        match fs::remove_file(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            result => result.with_context(|| format!("Cannot remove {}", path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::tempdir;

    #[test]
    fn when_logging_in_again_then_the_new_credentials_should_replace_the_old_login() -> Result<()> {
        let directory = tempdir()?;
        let path = directory.path().join("cardsweep/credentials.json");
        let mut login = Credentials {
            url: "http://immich/photos".parse()?,
            api_key: "old".into(),
        };
        login.save(&path)?;
        login.api_key = "new".into();

        login.save(&path)?;
        let saved = Credentials::load(&path)?.unwrap();

        assert_eq!((saved.url, saved.api_key), (login.url, login.api_key));
        assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);
        Ok(())
    }

    #[test]
    fn when_logging_out_twice_then_both_calls_should_succeed() -> Result<()> {
        let directory = tempdir()?;
        let path = directory.path().join("credentials.json");
        fs::write(&path, "malformed")?;

        Credentials::remove(&path)?;
        Credentials::remove(&path)?;

        assert!(Credentials::load(&path)?.is_none());
        Ok(())
    }
}
