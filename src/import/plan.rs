use super::exiftool::Capture;
use super::source::{FileKind, Source};
use crate::immich::UploadAssetRequest;
use anyhow::Context;
use chrono::{DateTime, FixedOffset, TimeDelta};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(o2o::o2o)]
#[ref_try_into(UploadAssetRequest, anyhow::Error)]
#[ghosts(
    filename: @.source.path.file_name().and_then(|name| name.to_str()).context("invalid filename")?.to_owned(),
    file_modified_at: @.source.modified
)]
pub struct FilePlan {
    #[into(source_path, ~.path.clone())]
    pub source: Source,
    #[into(file_created_at)]
    pub created: DateTime<FixedOffset>,
    pub override_date: bool,
}

pub struct Group {
    pub files: Vec<FilePlan>,
}

pub struct ImportPlan {
    pub groups: Vec<Group>,
}

impl ImportPlan {
    pub fn from_captures(captures: Vec<Capture>) -> Self {
        let mut frames = BTreeMap::new();
        let mut groups = Vec::new();
        for capture in captures {
            if capture.source.kind == FileKind::SonyVideo {
                let created = capture
                    .date
                    .unwrap_or_else(|| capture.source.modified.fixed_offset());
                groups.push(Group {
                    files: vec![FilePlan {
                        source: capture.source,
                        created,
                        override_date: false,
                    }],
                });
                continue;
            }
            let path = &capture.source.path;
            // Dual-slot cameras may put the JPEG and RAW from one exposure on separate cards.
            let stem = if capture.shutter.is_some() && capture.date.is_some() {
                Path::new(path.file_name().unwrap_or_default()).with_extension("")
            } else {
                path.with_extension("")
            };
            frames
                .entry((stem, capture.camera.clone(), capture.shutter, capture.date))
                .or_insert_with(Vec::new)
                .push(capture);
        }
        let mut bursts = BTreeMap::new();
        for ((_, camera, shutter, date), mut files) in frames {
            files.sort_by_key(|f| (f.source.kind == FileKind::SonyRaw, f.source.path.clone()));
            let sequence = files[0].sequence;
            let consistent = date.is_some() && files.iter().all(|f| f.sequence == sequence);
            let start = sequence
                .and_then(|n| n.checked_sub(1))
                .and_then(|index| shutter?.checked_sub(index));
            if let Some(start) = start.filter(|_| consistent) {
                bursts
                    .entry((camera, start))
                    .or_insert_with(Vec::new)
                    .push(files);
            } else {
                groups.push(Group::from_frames(vec![files]));
            }
        }
        for mut frames in bursts.into_values() {
            frames.sort_by_key(|f| f[0].shutter);
            // Repeated sequence positions or a camera clock going backwards make a burst ambiguous.
            if frames
                .windows(2)
                .any(|p| p[0][0].shutter == p[1][0].shutter || p[0][0].date > p[1][0].date)
            {
                groups.extend(
                    frames
                        .into_iter()
                        .map(|frame| Group::from_frames(vec![frame])),
                );
            } else {
                groups.push(Group::from_frames(frames));
            }
        }
        groups.sort_by(|a, b| a.files[0].source.path.cmp(&b.files[0].source.path));
        Self { groups }
    }

    pub fn stack_count(&self) -> usize {
        self.groups
            .iter()
            .filter(|group| group.files.len() > 1)
            .count()
    }

    pub fn file_count(&self) -> usize {
        self.groups.iter().map(|group| group.files.len()).sum()
    }
}

impl Group {
    fn from_frames(mut frames: Vec<Vec<Capture>>) -> Self {
        if let Some(cover) = frames
            .iter()
            .position(|frame| frame[0].source.kind == FileKind::Jpeg)
        {
            frames[..=cover].rotate_right(1);
        }
        let mut previous = None;
        let mut files = Vec::new();
        for frame in frames {
            let (raws, jpegs): (Vec<_>, Vec<_>) = frame
                .into_iter()
                .partition(|c| c.source.kind == FileKind::SonyRaw);
            for slot in [jpegs, raws] {
                let Some(first) = slot.first() else { continue };
                let original = first
                    .date
                    .unwrap_or_else(|| first.source.modified.fixed_offset());
                let created = match previous {
                    None => original,
                    Some(last) => original.max(last) + TimeDelta::milliseconds(1),
                };
                files.extend(slot.into_iter().map(|capture| FilePlan {
                    source: capture.source,
                    created,
                    override_date: previous.is_some(),
                }));
                previous = Some(created);
            }
        }
        Self { files }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture(path: &str, shutter: u64, sequence: u64) -> Capture {
        let date = DateTime::parse_from_rfc3339("2026-12-02T07:36:03-06:00").unwrap();
        Capture {
            source: Source {
                path: path.into(),
                relative: path.into(),
                modified: date.to_utc(),
                kind: if path.ends_with(".ARW") {
                    FileKind::SonyRaw
                } else {
                    FileKind::Jpeg
                },
                size_bytes: 1,
            },
            date: Some(date),
            camera: "camera A".into(),
            shutter: Some(shutter),
            sequence: Some(sequence),
        }
    }

    #[test]
    fn when_a_video_and_photo_share_capture_metadata_then_the_video_should_remain_standalone() {
        let mut video = capture("PRIVATE/M4ROOT/CLIP/C0002.MP4", 451, 1);
        video.source.kind = FileKind::SonyVideo;
        let plan = ImportPlan::from_captures(vec![video, capture("DCIM/C0002.JPG", 451, 1)]);

        assert_eq!(plan.stack_count(), 0);
        assert_eq!(plan.file_count(), 2);
        assert!(
            plan.groups
                .iter()
                .all(|group| group.files.len() == 1 && !group.files[0].override_date)
        );
    }

    #[test]
    fn when_video_capture_time_is_absent_then_the_plan_should_use_the_file_modification_time() {
        let mut video = capture("PRIVATE/M4ROOT/CLIP/C0002.MP4", 451, 1);
        video.source.kind = FileKind::SonyVideo;
        video.date = None;
        let modified = video.source.modified;

        let plan = ImportPlan::from_captures(vec![video]);

        assert_eq!(plan.groups[0].files[0].created, modified);
        assert!(!plan.groups[0].files[0].override_date);
    }

    #[test]
    fn when_an_exposure_has_a_raw_and_jpeg_then_the_plan_should_put_the_jpeg_first() {
        let captures = vec![capture("DSC1.ARW", 451, 1), capture("DSC1.JPG", 451, 1)];

        let plan = ImportPlan::from_captures(captures);

        let [group] = plan.groups.as_slice() else {
            panic!("expected one group")
        };
        let [jpeg, raw] = group.files.as_slice() else {
            panic!("expected a pair")
        };
        assert_eq!(jpeg.source.path, Path::new("DSC1.JPG"));
        assert!(!jpeg.override_date);
        assert_eq!(raw.source.path, Path::new("DSC1.ARW"));
        assert!(raw.override_date);
        assert_eq!(raw.created - jpeg.created, TimeDelta::milliseconds(1));
    }

    #[test]
    fn when_the_sequence_resets_in_the_same_second_then_the_plan_should_separate_the_bursts() {
        let captures = vec![
            capture("DSC4.JPG", 454, 2),
            capture("DSC3.JPG", 453, 1),
            capture("DSC2.JPG", 452, 2),
            capture("DSC1.JPG", 451, 1),
        ];

        let plan = ImportPlan::from_captures(captures);

        let members: Vec<Vec<_>> = plan
            .groups
            .iter()
            .map(|g| g.files.iter().map(|f| f.source.path.as_path()).collect())
            .collect();
        assert_eq!(
            members,
            [
                [Path::new("DSC1.JPG"), Path::new("DSC2.JPG")],
                [Path::new("DSC3.JPG"), Path::new("DSC4.JPG")]
            ]
        );
    }

    #[test]
    fn when_a_burst_contains_mirrored_paths_then_the_plan_should_preserve_paths_and_slot_times() {
        let captures = vec![
            capture("/card-a/DSC1.ARW", 451, 1),
            capture("/card-b/DSC1.JPG", 451, 1),
            capture("/card-b/DSC1.ARW", 451, 1),
            capture("/card-b/DSC2.JPG", 452, 2),
        ];

        let plan = ImportPlan::from_captures(captures);

        let [group] = plan.groups.as_slice() else {
            panic!("expected one group")
        };
        let members: Vec<_> = group
            .files
            .iter()
            .map(|f| f.source.path.as_path())
            .collect();
        assert_eq!(
            members,
            [
                Path::new("/card-b/DSC1.JPG"),
                Path::new("/card-a/DSC1.ARW"),
                Path::new("/card-b/DSC1.ARW"),
                Path::new("/card-b/DSC2.JPG")
            ]
        );
        let times: Vec<_> = group
            .files
            .iter()
            .map(|f| (f.created.timestamp_subsec_millis(), f.override_date))
            .collect();
        assert_eq!(times, [(0, false), (1, true), (1, true), (2, true)]);
    }
}
