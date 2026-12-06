use crate::verbs::{import, login, logout, ls, mark, unmark};
use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use std::env;
use std::process::{ExitCode, exit};

#[derive(Parser)]
#[command(version, about)]
pub struct Cli {
    /// Enable Cardsweep debug logs.
    #[arg(long, global = true)]
    pub verbose: bool,
    #[command(subcommand)]
    verb: Option<Verb>,
}

#[derive(Subcommand)]
enum Verb {
    /// Import all marked cards into Immich.
    Import(import::Options),
    /// Save the Immich connection for future imports.
    Login(login::Options),
    /// Remove the saved Immich connection.
    Logout,
    /// List connected cards.
    Ls(ls::Options),
    /// Mark a card for automatic import.
    Mark(mark::Options),
    /// Unmark a card for automatic import.
    Unmark(unmark::Options),
}

impl Cli {
    pub fn from_args() -> Self {
        match Self::try_parse() {
            Ok(cli) => cli,
            Err(error)
                if error.use_stderr()
                    && matches!(
                        env::args_os()
                            .skip(1)
                            .find(|arg| arg != "--verbose")
                            .as_ref()
                            .and_then(|arg| arg.to_str()),
                        Some("mark" | "unmark")
                    ) =>
            {
                let _ = error.print();
                exit(1);
            }
            Err(error) => error.exit(),
        }
    }

    pub async fn run(self) -> Result<ExitCode> {
        match self.verb {
            Some(Verb::Import(options)) => return import::run(options).await,
            Some(Verb::Login(options)) => login::run(options)?,
            Some(Verb::Logout) => logout::run()?,
            Some(Verb::Ls(options)) => ls::run(options).await?,
            Some(Verb::Mark(options)) => {
                return mark::run(&options)
                    .await
                    .with_context(|| format!("Failed to mark {}", options.path.display()));
            }
            Some(Verb::Unmark(options)) => {
                return unmark::run(&options)
                    .await
                    .with_context(|| format!("Failed to unmark {}", options.path.display()));
            }
            None => Cli::command().print_help()?,
        }
        Ok(ExitCode::SUCCESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroUsize;

    #[test]
    fn when_verbose_is_on_either_side_of_the_verb_then_the_root_flag_should_be_set() {
        for args in [
            ["cardsweep", "--verbose", "ls"],
            ["cardsweep", "ls", "--verbose"],
        ] {
            assert!(Cli::try_parse_from(args).unwrap().verbose);
        }
        assert!(!Cli::try_parse_from(["cardsweep", "ls"]).unwrap().verbose);
    }

    #[test]
    fn when_parsing_import_then_concurrency_should_default_to_sixteen_and_accept_positive_limits() {
        for (args, expected) in [
            (vec!["cardsweep", "import"], 16),
            (vec!["cardsweep", "import", "--concurrency", "1"], 1),
            (vec!["cardsweep", "import", "--concurrency", "7"], 7),
        ] {
            let matches = Cli::command().try_get_matches_from(args).unwrap();
            let import = matches.subcommand_matches("import").unwrap();
            assert_eq!(
                import.get_one::<NonZeroUsize>("concurrency").unwrap().get(),
                expected
            );
        }
        assert!(Cli::try_parse_from(["cardsweep", "import", "--concurrency", "0"]).is_err());
    }

    #[test]
    fn when_parsing_import_then_the_buffer_should_default_to_4_kib_and_accept_positive_sizes() {
        for (value, expected) in [
            (None, 4096),
            (Some("128KiB"), 131072),
            (Some("1MiB"), 1048576),
        ] {
            let mut args = vec!["cardsweep", "import"];
            if let Some(size) = value {
                args.extend(["--upload-request-buffer", size]);
            }

            let matches = Cli::command().try_get_matches_from(args).unwrap();

            let buffer = matches
                .subcommand_matches("import")
                .unwrap()
                .get_one::<NonZeroUsize>("upload_request_buffer")
                .unwrap();
            assert_eq!(buffer.get(), expected);
        }
        for size in ["0B", "invalid"] {
            assert!(
                Cli::try_parse_from(["cardsweep", "import", "--upload-request-buffer", size])
                    .is_err()
            );
        }
    }
}
