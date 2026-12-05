use super::source::Source;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, FixedOffset, NaiveDateTime};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use tokio::process::Command;
use tracing::warn;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Tags {
    error: Option<String>,
    model: Option<String>,
    internal_serial_number: Option<Value>,
    serial_number: Option<Value>,
    sub_sec_date_time_original: Option<String>,
    date_time_original: Option<String>,
    offset_time_original: Option<String>,
    shutter_count: Option<u64>,
    sequence_image_number: Option<u64>,
}

pub struct Capture {
    pub source: Source,
    pub date: Option<DateTime<FixedOffset>>,
    pub camera: String,
    pub shutter: Option<u64>,
    pub sequence: Option<u64>,
}

pub struct ExifTool;

impl ExifTool {
    pub async fn open() -> Result<Self> {
        let version = Command::new("exiftool")
            .args(["-config", "", "-ver"])
            .kill_on_drop(true)
            .output()
            .await
            .context("Import requires exiftool. Make sure it is installed and on PATH")?;
        ensure!(
            version.status.success(),
            "exiftool version check failed ({}): {}",
            version.status,
            String::from_utf8_lossy(&version.stderr).trim()
        );
        Ok(Self)
    }

    pub async fn read_batch(
        &self,
        directory: &Path,
        files: Vec<Source>,
    ) -> Result<(Vec<Capture>, usize)> {
        let output = Command::new("exiftool")
            .current_dir(directory)
            .kill_on_drop(true)
            .args([
                "-config",
                "",
                "-j",
                "-n",
                "-Model",
                "-InternalSerialNumber",
                "-SerialNumber",
                "-SubSecDateTimeOriginal",
                "-DateTimeOriginal",
                "-OffsetTimeOriginal",
                "-ShutterCount",
                "-SequenceImageNumber",
            ])
            .args(files.iter().map(|file| Path::new(".").join(&file.relative)))
            .output()
            .await
            .context("failed to run ExifTool")?;
        let records: Vec<Value> = serde_json::from_slice(&output.stdout).with_context(|| {
            format!(
                "ExifTool returned invalid metadata: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )
        })?;
        let mut records: BTreeMap<_, _> = records
            .into_iter()
            .filter_map(|record| {
                let path = Path::new(record["SourceFile"].as_str()?);
                Some((path.strip_prefix(".").unwrap_or(path).to_owned(), record))
            })
            .collect();
        let mut captures = Vec::new();
        let mut errors = 0;
        for source in files {
            let Some(record) = records.remove(&source.relative) else {
                warn!("Missing metadata result for {}", source.path.display());
                errors += 1;
                continue;
            };
            let tags: Tags = match serde_json::from_value(record) {
                Ok(tags) => tags,
                Err(error) => {
                    warn!("Invalid metadata for {}: {error}", source.path.display());
                    errors += 1;
                    continue;
                }
            };
            if let Some(error) = tags.error {
                warn!("Cannot read {}: {error}", source.path.display());
                errors += 1;
                continue;
            }
            let serial = tags.internal_serial_number.or(tags.serial_number);
            let camera = match serial {
                Some(serial) => format!("{}:{serial}", tags.model.unwrap_or_default()),
                None => format!(
                    "{}:{}",
                    tags.model.unwrap_or_default(),
                    source.path.parent().unwrap_or(&source.path).display()
                ),
            };
            let date = tags
                .sub_sec_date_time_original
                .or(tags.date_time_original)
                .and_then(|value| {
                    let format = "%Y:%m:%d %H:%M:%S%.f%:z";
                    DateTime::parse_from_str(&value, format)
                        .ok()
                        .or_else(|| {
                            DateTime::parse_from_str(
                                &format!("{value}{}", tags.offset_time_original.as_deref()?),
                                format,
                            )
                            .ok()
                        })
                        .or_else(|| {
                            NaiveDateTime::parse_from_str(&value, "%Y:%m:%d %H:%M:%S%.f")
                                .ok()
                                .map(|v| v.and_utc().fixed_offset())
                        })
                });
            captures.push(Capture {
                source,
                camera,
                date,
                shutter: tags.shutter_count,
                sequence: tags.sequence_image_number,
            });
        }
        Ok((captures, errors))
    }
}
