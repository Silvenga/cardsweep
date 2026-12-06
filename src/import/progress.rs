use super::source::Source;
use indicatif::{DecimalBytes, ProgressBar};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::sync::Mutex;

pub fn transfer_row(columns: u16, fraction: f32, bytes_per_second: u64) -> String {
    let columns = usize::from(columns.min(80));
    let rate = format!("{}/s", DecimalBytes(bytes_per_second));
    let Some(width) = columns.checked_sub(rate.len() + "[]  overall".len()) else {
        return rate.chars().take(columns).collect();
    };
    let filled = (fraction * width as f32) as usize;
    let head = if filled < width && fraction > 0.0 {
        ">"
    } else {
        ""
    };
    let empty = width - filled - head.len();
    format!(
        "[{}{head}{}] {rate} overall",
        "=".repeat(filled),
        "-".repeat(empty)
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Checking,
    Uploading,
}

pub struct ActiveFiles<'a> {
    bar: ProgressBar,
    files: Mutex<BTreeMap<&'a Path, (Activity, &'a Path)>>,
}

impl<'a> ActiveFiles<'a> {
    pub fn new(bar: ProgressBar) -> Self {
        Self {
            bar,
            files: Mutex::default(),
        }
    }

    pub fn set(&self, source: &'a Source, activity: Activity) {
        if self.bar.is_hidden() {
            return;
        }
        let mut files = self.files.lock().unwrap();
        files.insert(&source.path, (activity, &source.relative));
        self.bar.set_message(Self::message(&files));
    }

    pub fn finish(&self, source: &Source) {
        if self.bar.is_hidden() {
            return;
        }
        let mut files = self.files.lock().unwrap();
        files.remove(source.path.as_path());
        self.bar.set_message(Self::message(&files));
    }

    pub fn refresh(&self) {
        if !self.bar.is_hidden() {
            self.bar
                .set_message(Self::message(&self.files.lock().unwrap()));
        }
    }

    fn message(files: &BTreeMap<&Path, (Activity, &Path)>) -> String {
        let mut lines = Vec::new();
        for (activity, label) in [
            (Activity::Checking, "Checking"),
            (Activity::Uploading, "Uploading"),
        ] {
            let mut matches = files.values().filter(|(stage, _)| *stage == activity);
            if let Some((_, path)) = matches.next() {
                let mut line = format!("{label} {}", path.display());
                let others = matches.count();
                if others > 0 {
                    write!(line, " (+{others} more)").unwrap();
                }
                lines.push(line);
            }
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_terminal_width_varies_then_the_transfer_row_should_fit_within_eighty_columns() {
        for columns in [60, 80, 160] {
            let row = transfer_row(columns, 0.5, 1_000_000);

            assert_eq!(row.len(), usize::from(columns.min(80)));
            assert!(row.contains("=>-") && row.ends_with(" MB/s overall"));
        }
    }

    #[test]
    fn when_multiple_cards_are_active_then_progress_should_show_one_relative_path_per_stage() {
        let jpg = Path::new("DCIM/DSC1.JPG");
        let raw = Path::new("DCIM/DSC1.ARW");
        let files = BTreeMap::from([
            (
                Path::new("/card-a/DCIM/DSC1.JPG"),
                (Activity::Checking, jpg),
            ),
            (
                Path::new("/card-a/DCIM/DSC1.ARW"),
                (Activity::Uploading, raw),
            ),
            (
                Path::new("/card-b/DCIM/DSC1.ARW"),
                (Activity::Uploading, raw),
            ),
        ]);

        let message = ActiveFiles::message(&files);

        assert_eq!(
            message,
            "Checking DCIM/DSC1.JPG\nUploading DCIM/DSC1.ARW (+1 more)"
        );
    }
}
