//! osno2's user interface: the passive top pane of the dedicated
//! WezTerm window, decomposed into components.
//!
//! One file per component, each a ratatui `Widget` with explicit
//! props — the Rust-idiomatic shape of a component tree:
//!
//! - `VisualContainer` — root layout; draws the single bottom border
//! - `VisualBox` — square tile: spectrum bars while playing, shimmer
//!   animation otherwise, album art later
//! - `SpectrumVisualizer` — band-level bars inside the VisualBox
//! - `TrackMetadata` — title / artist–album / path lines
//! - `TrackBar` — transport icon + progress + times row
//! - `StatusIndicators` — shell/UI health dots, bottom-right
//! - `PanelStatus` — the snapshot data every component reads
//!
//! The runner keeps two cadences: the Model heartbeat poll (750 ms,
//! also the UI liveness lease) and a 100 ms render tick that drains
//! the spectrum pub/sub topic and redraws. Spectrum data flows
//! Playback → UI directly; the Model never carries realtime frames.

pub mod panel_status;
pub mod spectrum_visualizer;
pub mod status_indicators;
pub mod track_bar;
pub mod track_metadata;
pub mod visual_box;
pub mod visual_container;

use std::{
    error::Error,
    io, thread,
    time::{Duration, Instant},
};

use ratatui::{Terminal, backend::CrosstermBackend};

use crate::alpha::{
    ipc::{
        VISUALIZER_SERVICE_NAME, VisualizerSubscriber, create_visualizer_subscriber,
        request_model_command,
    },
    model::MODEL_SERVICE_NAME,
    protocol::Command,
    spectrum::SPECTRUM_BAND_COUNT,
};

use panel_status::{PanelStatus, parse_status};
use visual_container::VisualContainer;

const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(750);
const RENDER_INTERVAL: Duration = Duration::from_millis(100);
const SPECTRUM_FRESHNESS: Duration = Duration::from_millis(500);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(1);

/// Runs the passive status pane for the lifetime of the process.
///
/// The process owns no playback or library state: if it dies, the
/// Model's lease expiry stops playback while the shell stays usable.
pub fn run_status_panel() -> Result<(), Box<dyn Error>> {
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;

    let pane_started_at = Instant::now();
    let mut next_heartbeat_at = Instant::now();
    let mut latest_status: Result<PanelStatus, String> = Err("connecting…".to_owned());
    let mut visualizer_subscriber: Option<VisualizerSubscriber> = None;
    let mut latest_spectrum: Option<([u8; SPECTRUM_BAND_COUNT], Instant)> = None;

    loop {
        if Instant::now() >= next_heartbeat_at {
            latest_status =
                request_model_command(MODEL_SERVICE_NAME, Command::UiHeartbeat, REQUEST_TIMEOUT)
                    .map_err(|error| error.to_string())
                    .and_then(|message| {
                        parse_status(&message)
                            .ok_or_else(|| "Model returned an invalid status snapshot".to_owned())
                    });
            next_heartbeat_at = Instant::now() + HEARTBEAT_INTERVAL;

            if visualizer_subscriber.is_none() {
                visualizer_subscriber = create_visualizer_subscriber(VISUALIZER_SERVICE_NAME).ok();
            }
        }

        if let Some(subscriber) = &mut visualizer_subscriber
            && let Ok(Some(band_levels)) = subscriber.receive_latest_band_levels()
        {
            latest_spectrum = Some((band_levels, Instant::now()));
        }

        let (panel_status, model_error) = match &latest_status {
            Ok(status) => (Some(status), None),
            Err(error) => (None, Some(error.as_str())),
        };
        let fresh_spectrum_levels = latest_spectrum
            .as_ref()
            .filter(|(_, received_at)| received_at.elapsed() <= SPECTRUM_FRESHNESS)
            .map(|(band_levels, _)| band_levels);

        terminal.draw(|frame| {
            frame.render_widget(
                VisualContainer {
                    panel_status,
                    model_error,
                    spectrum_band_levels: fresh_spectrum_levels,
                    animation_elapsed: pane_started_at.elapsed(),
                },
                frame.area(),
            );
        })?;

        thread::sleep(RENDER_INTERVAL);
    }
}
