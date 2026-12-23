//! Whether a program may control the pointer and keyboard. Only the user moves
//! this to [`RemoteInputState::Active`], and their own input takes it away.

use serde::{Deserialize, Serialize};

/// Pointer travel that counts as the user taking over, in logical pixels.
/// Below it is a bumped desk or sensor jitter.
const TAKEOVER_DISTANCE: f64 = 10.0;
/// Travel older than this no longer counts towards [`TAKEOVER_DISTANCE`].
const TAKEOVER_WINDOW_MS: u64 = 500;

/// What the user can ask for, over IPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteInputCommand {
    Start,
    Pause,
    Resume,
    Stop,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteInputState {
    #[default]
    Off,
    Active,
    Paused,
}

/// Every method that can change the state returns whether it did.
#[derive(Debug, Default)]
pub struct RemoteInput {
    state: RemoteInputState,
    travel: f64,
    travel_since_ms: u64,
}

impl RemoteInput {
    pub fn state(&self) -> RemoteInputState {
        self.state
    }

    pub fn is_active(&self) -> bool {
        self.state == RemoteInputState::Active
    }

    pub fn start(&mut self) -> bool {
        self.set(RemoteInputState::Active)
    }

    pub fn stop(&mut self) -> bool {
        self.set(RemoteInputState::Off)
    }

    pub fn pause(&mut self) -> bool {
        self.is_active() && self.set(RemoteInputState::Paused)
    }

    pub fn resume(&mut self) -> bool {
        self.state == RemoteInputState::Paused && self.set(RemoteInputState::Active)
    }

    pub fn toggle(&mut self) -> bool {
        self.pause() || self.resume()
    }

    /// The user moved a physical pointer by `(dx, dy)` logical pixels.
    pub fn note_motion(&mut self, dx: f64, dy: f64, now_ms: u64) -> bool {
        if !self.is_active() {
            return false;
        }
        if now_ms.saturating_sub(self.travel_since_ms) > TAKEOVER_WINDOW_MS {
            self.travel = 0.0;
            self.travel_since_ms = now_ms;
        }
        self.travel += dx.hypot(dy);
        self.travel >= TAKEOVER_DISTANCE && self.pause()
    }

    fn set(&mut self, state: RemoteInputState) -> bool {
        self.travel = 0.0;
        self.travel_since_ms = 0;
        std::mem::replace(&mut self.state, state) != state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active() -> RemoteInput {
        let mut remote = RemoteInput::default();
        assert!(remote.start());
        remote
    }

    #[test]
    fn it_starts_off_and_only_start_leaves_off() {
        let mut remote = RemoteInput::default();
        assert!(!remote.pause() && !remote.resume() && !remote.toggle());
        assert!(!remote.note_motion(500.0, 0.0, 1));
        assert_eq!(remote.state(), RemoteInputState::Off);
        assert!(remote.start());
        assert!(!remote.start(), "already active");
    }

    #[test]
    fn pause_resume_toggle_and_stop() {
        let mut remote = active();
        assert!(remote.pause());
        assert!(!remote.pause());
        assert!(remote.resume());
        assert!(remote.toggle());
        assert_eq!(remote.state(), RemoteInputState::Paused);
        assert!(remote.toggle());
        assert!(remote.is_active());
        assert!(remote.pause() && remote.stop());
        assert_eq!(remote.state(), RemoteInputState::Off);
    }

    #[test]
    fn ten_pixels_within_the_window_take_over_and_nine_do_not() {
        let mut remote = active();
        assert!(!remote.note_motion(9.0, 0.0, 1000));
        assert!(remote.note_motion(0.0, -1.0, 1500));
        assert_eq!(remote.state(), RemoteInputState::Paused);
    }

    #[test]
    fn slow_jitter_never_adds_up() {
        let mut remote = active();
        assert!(!remote.note_motion(6.0, 0.0, 1000));
        assert!(!remote.note_motion(6.0, 0.0, 1501));
        assert!(remote.is_active());
    }

    #[test]
    fn travel_before_a_pause_does_not_count_after_resuming() {
        let mut remote = active();
        assert!(!remote.note_motion(9.0, 0.0, 1000));
        assert!(remote.pause() && remote.resume());
        assert!(!remote.note_motion(2.0, 0.0, 1001));
    }
}
