pub mod audio;
mod config;
pub mod core;
pub mod fs;
mod launcher;
pub mod library;
mod tty;
pub mod ui;
mod worker;

use clap::Parser;

#[derive(Parser)]
#[command(name = "osno2", about = "freeware terminal audio player")]
struct Cli {
    #[arg(long, hide = true)]
    worker: bool,

    /// Internal: becomes the pty's shell, bound to the worker's lifetime.
    #[arg(long, hide = true)]
    pty_helper: bool,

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

    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    shell_args: Vec<String>,
}

fn main() {
    let cli = Cli::parse();

    if cli.pty_helper {
        tty::pty_helper::run(cli.shell_args); // diverges
    }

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
        let paths = config::paths::AppPaths::resolve();
        let model_service = cli
            .alpha_service
            .as_deref()
            .unwrap_or(osno2::alpha::model::MODEL_SERVICE_NAME);
        let playback_service = cli
            .alpha_playback_service
            .as_deref()
            .unwrap_or(osno2::alpha::model::PLAYBACK_SERVICE_NAME);
        let database_path = cli.alpha_database.unwrap_or_else(|| paths._index_db());
        osno2::alpha::model::run_service(model_service, playback_service, &database_path)
    } else if cli.alpha_status {
        let service_name = cli
            .alpha_service
            .as_deref()
            .unwrap_or(osno2::alpha::model::MODEL_SERVICE_NAME);
        osno2::alpha::ipc::print_status(service_name)
    } else if !cli.shell_args.is_empty() {
        osno2::alpha::cli::dispatch(&cli.shell_args)
    } else if cli.worker {
        worker::run()
    } else {
        launcher::run()
    };

    if let Err(e) = result {
        eprintln!("osno2: {e}");
        std::process::exit(1);
    }
}

// #[derive(Parser)]
// #[command(name = "osno2", about = "freeware terminal audio player")]
// struct Cli {
//     /// Internal flag: run as TUI worker inside a WezTerm window
//     #[arg(long, hide = true)]
//     worker: bool,
// }

// fn main() {
//     let cli = Cli::parse();

//     let result = if cli.worker {
//         worker::run()
//     } else {
//         launcher::run()
//     };

//     if let Err(e) = result {
//         eprintln!("osno2: {e}");
//         std::process::exit(1);
//     }
// }
