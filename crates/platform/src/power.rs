//! Suspend and resume notifications.
//!
//! The engine pauses polling when the machine sleeps and re-enumerates devices
//! on resume. This module only defines the contract. v1 has no working backend:
//! Linux will use logind's `PrepareForSleep` signal over D-Bus and Windows will
//! use `WM_POWERBROADCAST`.
//!
//! No background thread is started by this crate. A real implementation owns
//! its event source and forwards events into the channel it handed out.

use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};

/// A machine power transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerEvent {
    /// The system is about to suspend.
    Suspend,
    /// The system has resumed.
    Resume,
}

/// A source of [`PowerEvent`]s.
pub trait PowerEvents {
    /// Return a receiver for future power transitions.
    ///
    /// Each call returns an independent subscription. The receiver ends when
    /// the producer is dropped.
    fn subscribe(&self) -> Receiver<PowerEvent>;
}

/// A [`PowerEvents`] implementation that never emits.
///
/// The sender is kept alive inside the value, so receivers block instead of
/// disconnecting immediately. This is the v1 default.
#[derive(Debug, Default)]
pub struct NoopPowerEvents {
    sender: Mutex<Vec<Sender<PowerEvent>>>,
}

impl NoopPowerEvents {
    /// Create a power source that never fires.
    pub fn new() -> Self {
        Self::default()
    }
}

impl PowerEvents for NoopPowerEvents {
    fn subscribe(&self) -> Receiver<PowerEvent> {
        let (sender, receiver) = mpsc::channel();
        // Retaining the sender keeps the receiver open, so it waits forever
        // instead of observing an immediate disconnect.
        self.sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(sender);
        receiver
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn noop_never_emits() {
        let power = NoopPowerEvents::new();
        let receiver = power.subscribe();
        assert!(receiver.try_recv().is_err());
        assert!(receiver.recv_timeout(Duration::from_millis(10)).is_err());
    }

    #[test]
    fn subscriptions_are_independent() {
        let power = NoopPowerEvents::new();
        let first = power.subscribe();
        let second = power.subscribe();
        drop(first);
        // Dropping one receiver must not affect another subscription.
        assert!(second.try_recv().is_err());
    }
}
