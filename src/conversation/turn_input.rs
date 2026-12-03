use std::{mem, sync::Mutex};

use tokio::sync::Notify;

pub(crate) struct FollowUp {
    pub(crate) text: String,
    pub(crate) display: String,
}

pub(crate) struct TurnInput {
    pending: Mutex<Option<Vec<FollowUp>>>,
    arrived: Notify,
}

impl Default for TurnInput {
    fn default() -> Self {
        Self {
            pending: Mutex::new(Some(Vec::new())),
            arrived: Notify::new(),
        }
    }
}

impl TurnInput {
    pub(super) fn submit(&self, input: FollowUp) -> bool {
        let mut pending = self.pending.lock().expect("turn input lock");
        let Some(queue) = pending.as_mut() else {
            return false;
        };
        queue.push(input);
        self.arrived.notify_one();
        true
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.pending
            .lock()
            .expect("turn input lock")
            .as_ref()
            .is_some_and(|queue| !queue.is_empty())
    }

    pub(crate) async fn wait(&self) {
        while !self.has_pending() {
            self.arrived.notified().await;
        }
    }

    pub(crate) fn drain(&self) -> Vec<FollowUp> {
        self.pending
            .lock()
            .expect("turn input lock")
            .as_mut()
            .map(mem::take)
            .unwrap_or_default()
    }

    /// Decide whether the turn can finish under the same lock used to accept input.
    pub(crate) fn finish_if_idle(&self) -> bool {
        let mut pending = self.pending.lock().expect("turn input lock");
        if pending.as_ref().is_some_and(|queue| !queue.is_empty()) {
            return false;
        }
        *pending = None;
        true
    }

    pub(super) fn close(&self) -> Vec<FollowUp> {
        self.pending
            .lock()
            .expect("turn input lock")
            .take()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_input_keeps_the_turn_open_until_drained() {
        let input = TurnInput::default();
        let follow_up = |text: &str| FollowUp {
            text: text.into(),
            display: text.into(),
        };
        assert!(input.submit(follow_up("first")));
        assert!(!input.finish_if_idle());
        assert!(input.submit(follow_up("second")));
        let drained = input.drain();
        assert_eq!(
            drained
                .into_iter()
                .map(|item| item.text)
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert!(input.finish_if_idle());
        assert!(!input.submit(follow_up("too late")));
    }
}
