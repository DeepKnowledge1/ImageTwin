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
}

impl ScanControl {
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
