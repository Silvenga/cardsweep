use crate::media::Media;
use anyhow::Result;
use clap::Args;
use comfy_table::{ContentArrangement, Table, presets::NOTHING};
use std::io::{self, Write};
use tracing::warn;

/// Options for ls.
#[derive(Args)]
pub struct Options;

/// List connected cards.
pub async fn run(_options: Options) -> Result<()> {
    let media = Media::connect().await?;
    let (volumes, _) = media.list_removable().await?;

    let mut table = Table::new();
    table
        .load_style(NOTHING)
        .set_header(["PATH", "SIZE", "MARKED"]);
    if table.is_tty() {
        table.set_content_arrangement(ContentArrangement::Dynamic);
    }
    for volume in volumes {
        let mut path = volume.display_path().display().to_string();
        if volume.mount_points.is_empty() {
            path.push_str(" (unmounted)");
        }
        let size = format!("{:.0}", volume.size_bytes.display().si());
        let marked = match volume.marked().await {
            Ok(Some(true)) => "YES",
            Ok(Some(false)) => "NO",
            Ok(None) => "-",
            Err(error) => {
                warn!("Cannot check card at {path}: {error:#}");
                "-"
            }
        };
        table.add_row([path.as_str(), &size, marked]);
    }
    writeln!(io::stdout().lock(), "{}", table.trim_fmt())?;
    Ok(())
}
