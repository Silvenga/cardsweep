use indicatif::DecimalBytes;
use std::io::{self, Write};

#[derive(Default)]
pub struct ImportSummary {
    pub discovery_errors: usize,
    pub uploaded: usize,
    pub planned_copies: usize,
    pub reused: usize,
    pub failed: usize,
    pub created: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub pending: usize,
    pub deleted: usize,
    pub deleted_bytes: u64,
    pub cleanup_errors: usize,
    pub interrupted: bool,
    pub dry_run: bool,
}

impl ImportSummary {
    pub fn progress_label(
        &self,
        files: usize,
        stacks: usize,
        bytes: u64,
        total_bytes: u64,
    ) -> String {
        let completed_files = self.uploaded + self.reused + self.planned_copies;
        let completed_stacks = self.created + self.updated + self.unchanged;
        let file_unit = if files == 1 { "file" } else { "files" };
        let stack_unit = if stacks == 1 { "stack" } else { "stacks" };
        let files = format!(
            "{completed_files}/{files} {file_unit} | {}/{}",
            DecimalBytes(bytes),
            DecimalBytes(total_bytes)
        );
        if stacks == 0 {
            files
        } else {
            format!("{files} | {completed_stacks}/{stacks} {stack_unit}")
        }
    }

    pub fn is_complete(&self) -> bool {
        self.discovery_errors == 0
            && self.failed == 0
            && self.pending == 0
            && self.cleanup_errors == 0
            && !self.interrupted
    }

    pub fn write_to(&self, mut out: impl Write) -> io::Result<()> {
        if self.interrupted {
            writeln!(out, "Import interrupted.")?;
        }
        if self.is_complete()
            && self.uploaded == 0
            && self.created == 0
            && self.updated == 0
            && self.deleted == 0
        {
            return match self.reused {
                0 => writeln!(out, "No files to import."),
                1 => writeln!(out, "1 file already in Immich. No changes needed."),
                count => writeln!(out, "{count} files already in Immich. No changes needed."),
            };
        }
        let files = [
            (
                self.uploaded,
                if self.dry_run {
                    "to upload"
                } else {
                    "uploaded"
                },
            ),
            (self.reused, "already in Immich"),
            (self.planned_copies, "matching a planned upload"),
            (self.failed, "failed"),
        ];
        let stacks = [
            (
                self.created,
                if self.dry_run { "to create" } else { "created" },
            ),
            (
                self.updated,
                if self.dry_run { "to update" } else { "updated" },
            ),
            (self.unchanged, "unchanged"),
            (self.pending, "incomplete"),
        ];
        for (label, counts) in [("Files", files.as_slice()), ("Stacks", stacks.as_slice())] {
            let outcomes: Vec<_> = counts
                .iter()
                .filter(|(count, _)| *count != 0)
                .map(|(count, outcome)| format!("{count} {outcome}"))
                .collect();
            if !outcomes.is_empty() {
                writeln!(out, "{label}: {}", outcomes.join(", "))?;
            }
        }
        if self.discovery_errors > 0 {
            writeln!(out, "Discovery errors: {}", self.discovery_errors)?;
        }
        if self.deleted > 0 {
            let label = if self.dry_run {
                "Would delete"
            } else {
                "Deleted"
            };
            let unit = if self.deleted == 1 { "file" } else { "files" };
            writeln!(
                out,
                "{label}: {} {unit} ({})",
                self.deleted,
                DecimalBytes(self.deleted_bytes)
            )?;
        }
        if self.cleanup_errors > 0 {
            writeln!(out, "Cleanup errors: {}", self.cleanup_errors)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_everything_is_already_in_immich_then_preview_should_print_only_the_no_change_summary()
    -> io::Result<()> {
        let summary = ImportSummary {
            reused: 104,
            unchanged: 7,
            dry_run: true,
            ..Default::default()
        };
        let mut output = Vec::new();

        summary.write_to(&mut output)?;

        assert_eq!(output, b"104 files already in Immich. No changes needed.\n");
        Ok(())
    }

    #[test]
    fn when_discovery_or_import_fails_then_the_summary_should_include_each_failure_count()
    -> io::Result<()> {
        let summary = ImportSummary {
            reused: 4,
            discovery_errors: 1,
            failed: 1,
            pending: 1,
            ..Default::default()
        };
        let mut output = Vec::new();

        summary.write_to(&mut output)?;

        assert_eq!(
            output,
            b"Files: 4 already in Immich, 1 failed\nStacks: 1 incomplete\nDiscovery errors: 1\n"
        );
        Ok(())
    }
}
