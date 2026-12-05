use super::source::{FileKind, Source};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, FixedOffset, NaiveDateTime};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Output;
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
    create_date: Option<String>,
    shutter_count: Option<u64>,
    sequence_image_number: Option<u64>,
}

impl Tags {
    fn capture_date(&self, kind: FileKind) -> Result<Option<DateTime<FixedOffset>>> {
        let naive_format = "%Y:%m:%d %H:%M:%S%.f";
        if kind == FileKind::SonyVideo {
            // XAVC S stores QuickTime:CreateDate in UTC without an offset.
            return self
                .create_date
                .as_deref()
                .map(|value| {
                    NaiveDateTime::parse_from_str(value, naive_format)
                        .map(|date| date.and_utc().fixed_offset())
                })
                .transpose()
                .context("invalid QuickTime capture date");
        }

        let date = self
            .sub_sec_date_time_original
            .as_deref()
            .or(self.date_time_original.as_deref())
            .and_then(|value| {
                let format = "%Y:%m:%d %H:%M:%S%.f%:z";
                DateTime::parse_from_str(value, format)
                    .ok()
                    .or_else(|| {
                        DateTime::parse_from_str(
                            &format!("{value}{}", self.offset_time_original.as_deref()?),
                            format,
                        )
                        .ok()
                    })
                    .or_else(|| {
                        NaiveDateTime::parse_from_str(value, naive_format)
                            .ok()
                            .map(|v| v.and_utc().fixed_offset())
                    })
            });
        Ok(date)
    }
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
                "-Error",
                "-Model",
                "-InternalSerialNumber",
                "-SerialNumber",
                "-SubSecDateTimeOriginal",
                "-DateTimeOriginal",
                "-OffsetTimeOriginal",
                "-QuickTime:CreateDate",
                "-ShutterCount",
                "-SequenceImageNumber",
            ])
            .args(files.iter().map(|file| Path::new(".").join(&file.relative)))
            .output()
            .await
            .context("failed to run ExifTool")?;
        Self::decode_batch(&output, files)
    }

    fn decode_batch(output: &Output, files: Vec<Source>) -> Result<(Vec<Capture>, usize)> {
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
            let date = match tags.capture_date(source.kind) {
                Ok(date) => date,
                Err(error) => {
                    warn!("Invalid metadata for {}: {error:#}", source.path.display());
                    errors += 1;
                    continue;
                }
            };
            let serial = tags.internal_serial_number.or(tags.serial_number);
            let camera = match serial {
                Some(serial) => format!("{}:{serial}", tags.model.unwrap_or_default()),
                None => format!(
                    "{}:{}",
                    tags.model.unwrap_or_default(),
                    source.path.parent().unwrap_or(&source.path).display()
                ),
            };
            captures.push(Capture {
                source,
                camera,
                date,
                shutter: tags.shutter_count,
                sequence: tags.sequence_image_number,
            });
        }
        ensure!(
            output.status.success() || errors > 0,
            "ExifTool failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok((captures, errors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn source(name: &str) -> Source {
        Source {
            path: name.into(),
            relative: name.into(),
            modified: "2026-12-02T13:36:03Z".parse().unwrap(),
            kind: FileKind::Jpeg,
            size_bytes: 0,
        }
    }

    #[test]
    fn when_a_batch_contains_video_and_photos_then_only_the_video_should_use_the_quicktime_utc_date()
    -> Result<()> {
        let output = Output {
            status: ExitStatus::from_raw(0),
            stdout: br#"[{"SourceFile":"./C0002.MP4","CreateDate":"2026:12:04 18:07:32","TimeZone":-360},{"SourceFile":"./photo.jpg","DateTimeOriginal":"2026:12:04 12:07:32","OffsetTimeOriginal":"-06:00","CreateDate":"2000:01:01 00:00:00"}]"#.to_vec(),
            stderr: Vec::new(),
        };
        let video = Source {
            kind: FileKind::SonyVideo,
            ..source("C0002.MP4")
        };

        let (captures, errors) = ExifTool::decode_batch(&output, vec![video, source("photo.jpg")])?;

        assert_eq!(errors, 0);
        assert_eq!(
            captures[0].date.unwrap().to_rfc3339(),
            "2026-12-04T18:07:32+00:00"
        );
        assert_eq!(
            captures[1].date.unwrap().to_rfc3339(),
            "2026-12-04T12:07:32-06:00"
        );
        Ok(())
    }

    #[test]
    fn when_exiftool_fails_without_a_file_error_then_valid_json_should_not_make_the_batch_successful()
     {
        let output = Output {
            status: ExitStatus::from_raw(1 << 8),
            stdout: br#"[{"SourceFile":"./empty.jpg"}]"#.to_vec(),
            stderr: b"Error: File is empty".to_vec(),
        };

        let result = ExifTool::decode_batch(&output, vec![source("empty.jpg")]);

        let error = result.err().expect("expected a batch error");
        assert!(error.to_string().contains("File is empty"));
    }

    #[test]
    fn when_exiftool_identifies_a_bad_file_then_the_batch_should_keep_the_other_captures()
    -> Result<()> {
        let output = Output {status:ExitStatus::from_raw(1 << 8), stdout:br#"[{"SourceFile":"./empty.jpg","Error":"File is empty"},{"SourceFile":"./photo.jpg"}]"#.to_vec(), stderr:Vec::new()};

        let (captures, errors) =
            ExifTool::decode_batch(&output, vec![source("empty.jpg"), source("photo.jpg")])?;

        assert_eq!(errors, 1);
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].source.relative, Path::new("photo.jpg"));
        Ok(())
    }
}
