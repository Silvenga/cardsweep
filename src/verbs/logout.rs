use crate::credentials::Credentials;
use anyhow::Result;
use std::io::{self, Write};

pub fn run() -> Result<()> {
    Credentials::remove(&Credentials::path()?)?;
    writeln!(io::stdout(), "Logged out")?;
    Ok(())
}
