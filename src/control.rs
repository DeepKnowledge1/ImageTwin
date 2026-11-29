use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Condvar, Mutex,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    Running,
    Paused,
    Cancelled,
}

#[derive(Default)]
pub struct ScanControl {
    state: Mutex<State>,
    changed: Condvar,
    pub completed: AtomicUsize,
    pub total: AtomicUsize,
    pub scanned: AtomicUsize,
    pub skipped: AtomicUsize,
    pub found: AtomicUsize,
    pub review_completed: AtomicUsize,
    pub review_total: AtomicUsize,
    phase: AtomicUsize,
}

impl ScanControl {
    pub fn phase(&self) -> &'static str {
        match self.phase.load(Ordering::Relaxed) {
            1 => "Finding exact duplicates",
            2 => "Comparing visual signatures",
            3 => "Preparing comparison",
            4 => "Checking images for people",
            5 => "Inspecting Windows shortcuts",
            6 => "Checking for damaged images",
            _ => "Discovering images",
        }
    }

    pub(crate) fn set_phase(&self, phase: usize) {
        self.phase.store(phase, Ordering::Relaxed);
    }

    pub fn toggle_pause(&self) {
        let mut state = self.state.lock().unwrap();
        *state = match *state {
            State::Running => State::Paused,
            State::Paused => State::Running,
            State::Cancelled => State::Cancelled,
        };
        self.changed.notify_all();
    }

    pub fn paused(&self) -> bool {
        *self.state.lock().unwrap() == State::Paused
    }

    pub fn cancel(&self) {
        *self.state.lock().unwrap() = State::Cancelled;
        self.changed.notify_all();
    }

    pub(crate) fn ready(&self) -> bool {
        let state = self.state.lock().unwrap();
        *self
            .changed
            .wait_while(state, |state| *state == State::Paused)
            .unwrap()
            == State::Running
    }

    pub(crate) fn advance(&self) {
        self.completed.fetch_add(1, Ordering::Relaxed);
    }
}
