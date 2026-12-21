//! In-memory session state and its transition rules.
//!
//! Intent ("the user asked to play") is tracked separately from reported
//! status ("Playback says it is playing") so a failed request can never
//! manufacture a Playing state. Only the explicit protocol representation
//! of this state crosses process boundaries.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Paused,
    Playing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackIntent {
    #[default]
    Stop,
    Pause,
    Play,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShellStatus {
    #[default]
    Running,
    Aborted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiLeaseStatus {
    #[default]
    Starting,
    Connected,
    Lost,
}

/// In-memory model state. Only its explicit protocol representation should cross IPC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionState {
    selected_track: Option<String>,
    playback_status: PlaybackStatus,
    playback_intent: PlaybackIntent,
    shell_status: ShellStatus,
    ui_lease_status: UiLeaseStatus,
}

impl SessionState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Restores the last selection paused; startup never requests playback.
    pub fn restore(last_track: Option<String>) -> Self {
        match last_track {
            Some(track) => Self {
                selected_track: Some(track),
                playback_status: PlaybackStatus::Paused,
                playback_intent: PlaybackIntent::Pause,
                ..Self::default()
            },
            None => Self::default(),
        }
    }

    pub fn selected_track(&self) -> Option<&str> {
        self.selected_track.as_deref()
    }

    pub fn playback_status(&self) -> PlaybackStatus {
        self.playback_status
    }

    pub fn playback_intent(&self) -> PlaybackIntent {
        self.playback_intent
    }

    pub fn shell_status(&self) -> ShellStatus {
        self.shell_status
    }

    pub fn ui_lease_status(&self) -> UiLeaseStatus {
        self.ui_lease_status
    }

    /// Records a request without claiming that playback has started.
    pub fn request_play(&mut self, track: impl Into<String>) {
        self.selected_track = Some(track.into());
        self.playback_intent = PlaybackIntent::Play;
    }

    pub fn request_pause(&mut self) {
        self.playback_intent = PlaybackIntent::Pause;
    }

    pub fn request_resume(&mut self) {
        self.playback_intent = PlaybackIntent::Play;
    }

    pub fn request_stop(&mut self) {
        self.playback_intent = PlaybackIntent::Stop;
    }

    /// A failed request must not manufacture a Playing status.
    pub fn playback_request_failed(&mut self) {
        self.playback_intent = PlaybackIntent::Stop;
    }

    /// Playback status is only changed from a report by the Playback process.
    pub fn report_playback_status(&mut self, status: PlaybackStatus) {
        self.playback_status = status;
    }

    /// Requests a stop but leaves the reported status unchanged until Playback confirms it.
    pub fn ui_lease_lost(&mut self) {
        self.ui_lease_status = UiLeaseStatus::Lost;
        self.request_stop();
    }

    /// Records a returning UI without restoring playback intent.
    pub fn ui_lease_restored(&mut self) {
        self.ui_lease_status = UiLeaseStatus::Connected;
    }

    /// Marks the shell as aborted and requests a stop; actual output is still reported by Playback.
    pub fn shell_exited(&mut self) {
        self.shell_status = ShellStatus::Aborted;
        self.request_stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_track_is_paused_and_never_resumes_automatically() {
        let state = SessionState::restore(Some("C:\\Music\\last.flac".to_owned()));

        assert_eq!(state.selected_track(), Some("C:\\Music\\last.flac"));
        assert_eq!(state.playback_status(), PlaybackStatus::Paused);
        assert_eq!(state.playback_intent(), PlaybackIntent::Pause);
    }

    #[test]
    fn no_saved_track_restores_stopped() {
        let state = SessionState::restore(None);

        assert_eq!(state.selected_track(), None);
        assert_eq!(state.playback_status(), PlaybackStatus::Stopped);
        assert_eq!(state.playback_intent(), PlaybackIntent::Stop);
    }

    #[test]
    fn ui_lease_loss_requests_stop_without_claiming_it_succeeded() {
        let mut state = SessionState::new();
        state.report_playback_status(PlaybackStatus::Playing);

        state.ui_lease_lost();

        assert_eq!(state.ui_lease_status(), UiLeaseStatus::Lost);
        assert_eq!(state.playback_intent(), PlaybackIntent::Stop);
        assert_eq!(state.playback_status(), PlaybackStatus::Playing);

        state.report_playback_status(PlaybackStatus::Stopped);
        assert_eq!(state.playback_status(), PlaybackStatus::Stopped);
    }

    #[test]
    fn ui_reconnection_does_not_resume_playback() {
        let mut state = SessionState::new();
        state.request_play("song.flac");
        state.report_playback_status(PlaybackStatus::Playing);
        state.ui_lease_lost();
        state.report_playback_status(PlaybackStatus::Stopped);

        state.ui_lease_restored();

        assert_eq!(state.ui_lease_status(), UiLeaseStatus::Connected);
        assert_eq!(state.playback_status(), PlaybackStatus::Stopped);
        assert_eq!(state.playback_intent(), PlaybackIntent::Stop);
    }

    #[test]
    fn shell_exit_marks_session_aborted_and_requests_stop() {
        let mut state = SessionState::new();
        state.report_playback_status(PlaybackStatus::Playing);

        state.shell_exited();

        assert_eq!(state.shell_status(), ShellStatus::Aborted);
        assert_eq!(state.playback_intent(), PlaybackIntent::Stop);
        assert_eq!(state.playback_status(), PlaybackStatus::Playing);

        state.report_playback_status(PlaybackStatus::Stopped);
        assert_eq!(state.playback_status(), PlaybackStatus::Stopped);
    }

    #[test]
    fn requesting_or_failing_to_play_does_not_report_playing() {
        let mut state = SessionState::new();

        state.request_play("C:\\Music\\requested.flac");
        assert_eq!(state.playback_intent(), PlaybackIntent::Play);
        assert_eq!(state.playback_status(), PlaybackStatus::Stopped);

        state.playback_request_failed();
        assert_eq!(state.playback_intent(), PlaybackIntent::Stop);
        assert_eq!(state.playback_status(), PlaybackStatus::Stopped);
    }
}
