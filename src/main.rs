//! osno2 binary entry point: a thin role dispatcher over one executable.
//!
//! The same binary runs as the session launcher (default, no arguments),
//! the Model service, the Playback service, the passive status UI, and
//! the short-lived shell CLI. Hidden `--alpha-*` flags select the
//! internal roles; the visible music subcommands (`play`, `pause`, ...)
//! are parsed by clap and forwarded to the running Model. See
//! `launcher.rs` and the `alpha` module tree.

mod launcher;
mod platform;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "osno2", version, about = "freeware terminal audio player")]
struct Cli {
    /// Music command to send to the running osno2 session.
    #[command(subcommand)]
    command: Option<osno2::alpha::cli::MusicCommand>,
    /// Internal: launch the passive top-pane status process.
    #[arg(long, hide = true)]
    alpha_ui: bool,

    /// Internal: run the alpha Playback service.
    #[arg(long, hide = true)]
    alpha_playback: bool,

    /// Internal: notify the alpha Model that its shell pane exited.
    #[arg(long, hide = true)]
    alpha_shell_aborted: bool,

    /// Internal: run the alpha Model service.
    #[arg(long, hide = true)]
    alpha_model: bool,

    #[arg(long, hide = true)]
    alpha_playback_service: Option<String>,

    #[arg(long, hide = true)]
    alpha_database: Option<std::path::PathBuf>,

    /// Internal: serve one alpha status request for process-boundary tests.
    #[arg(long, hide = true)]
    alpha_model_once: bool,

    /// Internal: request alpha Model status.
    #[arg(long, hide = true)]
    alpha_status: bool,

    #[arg(long, hide = true)]
    alpha_service: Option<String>,
}

fn main() {
    let cli = Cli::parse();

    let result = if cli.alpha_playback {
        match cli.alpha_service.as_deref() {
            Some(service_name) => osno2::alpha::playback::run_service(service_name),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "--alpha-service is required with --alpha-playback",
            )
            .into()),
        }
    } else if cli.alpha_ui {
        osno2::alpha::ui::run_status_panel()
    } else if cli.alpha_shell_aborted {
        osno2::alpha::ipc::notify_shell_aborted(osno2::alpha::model::MODEL_SERVICE_NAME)
    } else if cli.alpha_model_once {
        match cli.alpha_service.as_deref() {
            Some(service_name) => osno2::alpha::ipc::run_model_once(service_name),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "--alpha-service is required with --alpha-model-once",
            )
            .into()),
        }
    } else if cli.alpha_model {
        match osno2::config::paths::AppPaths::resolve() {
            Ok(paths) => {
                let model_service = cli
                    .alpha_service
                    .as_deref()
                    .unwrap_or(osno2::alpha::model::MODEL_SERVICE_NAME);
                let playback_service = cli
                    .alpha_playback_service
                    .as_deref()
                    .unwrap_or(osno2::alpha::model::PLAYBACK_SERVICE_NAME);
                let database_path = cli.alpha_database.unwrap_or_else(|| paths.index_db());
                osno2::alpha::model::run_service(model_service, playback_service, &database_path)
            }
            Err(error) => Err(error.into()),
        }
    } else if cli.alpha_status {
        let service_name = cli
            .alpha_service
            .as_deref()
            .unwrap_or(osno2::alpha::model::MODEL_SERVICE_NAME);
        osno2::alpha::ipc::print_status(service_name)
    } else if let Some(music_command) = cli.command {
        osno2::alpha::cli::run(music_command)
    } else {
        launcher::run()
    };

    if let Err(e) = result {
        eprintln!("osno2: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::Cli;
    use osno2::alpha::cli::MusicCommand;

    fn parse(arguments: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(arguments)
    }

    #[test]
    fn bare_invocation_parses_to_no_command() {
        let cli = parse(&["osno2"]).expect("bare invocation parses");

        assert_eq!(cli.command, None);
    }

    #[test]
    fn music_verbs_parse_to_their_commands() {
        assert_eq!(
            parse(&["osno2", "play", r"D:\Audio\track.flac"])
                .expect("play parses")
                .command,
            Some(MusicCommand::Play {
                path: r"D:\Audio\track.flac".to_owned(),
            })
        );
        assert_eq!(
            parse(&["osno2", "pause"]).expect("pause parses").command,
            Some(MusicCommand::Pause)
        );
        assert_eq!(
            parse(&["osno2", "resume"]).expect("resume parses").command,
            Some(MusicCommand::Resume)
        );
        assert_eq!(
            parse(&["osno2", "stop"]).expect("stop parses").command,
            Some(MusicCommand::Stop)
        );
        assert_eq!(
            parse(&["osno2", "status"]).expect("status parses").command,
            Some(MusicCommand::Status)
        );
    }

    #[test]
    fn play_without_a_path_is_a_usage_error() {
        let error = parse(&["osno2", "play"]).expect_err("play requires a path");

        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn verb_with_an_unexpected_argument_is_a_usage_error() {
        let error = parse(&["osno2", "pause", "extra"]).expect_err("pause takes no arguments");

        assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
    }

    #[test]
    fn unrecognized_verb_is_an_error_with_a_suggestion() {
        let error = parse(&["osno2", "paly"]).expect_err("unknown verb is rejected");
        let rendered = error.render().to_string();

        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
        assert!(rendered.contains("unrecognized subcommand"), "{rendered}");
        assert!(
            rendered.contains("a similar subcommand exists") && rendered.contains("'play'"),
            "clap's built-in suggestion expected:\n{rendered}"
        );
        assert!(
            rendered.contains("--help"),
            "help hint expected:\n{rendered}"
        );
    }

    #[test]
    fn dash_prefixed_path_parses_after_the_separator() {
        let cli =
            parse(&["osno2", "play", "--", "-odd-filename.wav"]).expect("path after -- parses");

        assert_eq!(
            cli.command,
            Some(MusicCommand::Play {
                path: "-odd-filename.wav".to_owned(),
            })
        );
    }

    #[test]
    fn help_lists_music_verbs_and_hides_internal_flags() {
        let rendered_help = Cli::command().render_help().to_string();

        for verb in ["play", "pause", "resume", "stop", "status"] {
            assert!(rendered_help.contains(verb), "help should list {verb}");
        }
        assert!(
            !rendered_help.contains("--alpha-"),
            "internal flags stay hidden:\n{rendered_help}"
        );
    }

    #[test]
    fn version_flag_is_available() {
        let error = parse(&["osno2", "--version"]).expect_err("--version exits via clap");
        let rendered = error.render().to_string();

        assert_eq!(error.kind(), clap::error::ErrorKind::DisplayVersion);
        assert!(rendered.starts_with("osno2 "), "{rendered}");
    }

    #[test]
    fn hidden_internal_flags_still_parse() {
        let cli = parse(&["osno2", "--alpha-ui"]).expect("internal role flag parses");

        assert!(cli.alpha_ui);
        assert_eq!(cli.command, None);
    }
}
