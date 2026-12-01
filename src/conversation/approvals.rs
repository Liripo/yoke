use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use nsh_core::prelude::JsObject;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

#[derive(JsObject)]
pub struct ApprovalPrompt {
    pub id: String,
    pub tool: String,
    pub summary: String,
}

#[derive(Default)]
pub(crate) struct ApprovalRelay {
    active: Mutex<Option<Activity>>,
    next_id: AtomicU64,
}

enum Activity {
    Turn(TurnState),
    Exclusive,
}

struct TurnState {
    cancellation: CancellationToken,
    agent_id: Option<String>,
    events: mpsc::UnboundedSender<ApprovalPrompt>,
    pending: HashMap<String, oneshot::Sender<bool>>,
}

pub(super) struct ActivityGuard(Arc<ApprovalRelay>);

impl Drop for ActivityGuard {
    fn drop(&mut self) {
        self.0.active.lock().expect("approval state").take();
    }
}

impl ApprovalRelay {
    fn begin(self: &Arc<Self>, activity: Activity) -> Result<ActivityGuard, &'static str> {
        let mut active = self.active.lock().expect("approval state");
        if active.is_some() {
            return Err("当前会话正在处理另一项操作。");
        }
        *active = Some(activity);
        Ok(ActivityGuard(self.clone()))
    }

    pub(super) fn begin_turn(
        self: &Arc<Self>,
        cancellation: CancellationToken,
    ) -> Result<(ActivityGuard, mpsc::UnboundedReceiver<ApprovalPrompt>), &'static str> {
        let (events, receiver) = mpsc::unbounded_channel();
        let guard = self.begin(Activity::Turn(TurnState {
            cancellation,
            agent_id: None,
            events,
            pending: HashMap::new(),
        }))?;
        Ok((guard, receiver))
    }

    pub(super) fn begin_switch(self: &Arc<Self>) -> Result<ActivityGuard, &'static str> {
        self.begin(Activity::Exclusive)
    }

    pub(super) fn set_agent(&self, id: &str) {
        if let Some(Activity::Turn(turn)) = self.active.lock().expect("approval state").as_mut() {
            turn.agent_id = Some(id.into());
        }
    }

    pub(super) fn finish_turn(&self) {
        *self.active.lock().expect("approval state") = Some(Activity::Exclusive);
    }

    pub(super) fn interrupt(&self) -> bool {
        let mut active = self.active.lock().expect("approval state");
        let Some(Activity::Turn(turn)) = active.as_mut() else {
            return false;
        };
        if turn.cancellation.is_cancelled() {
            return false;
        }
        turn.cancellation.cancel();
        turn.pending.clear();
        true
    }

    pub(super) fn resolve(&self, id: &str, approved: bool) -> bool {
        let mut active = self.active.lock().expect("approval state");
        let Some(Activity::Turn(turn)) = active.as_mut() else {
            return false;
        };
        if turn.cancellation.is_cancelled() {
            return false;
        }
        turn.pending
            .remove(id)
            .is_some_and(|answer| answer.send(approved).is_ok())
    }

    fn publish(
        &self,
        agent_id: &str,
        tool: &str,
        summary: String,
    ) -> Option<oneshot::Receiver<bool>> {
        let mut active = self.active.lock().expect("approval state");
        let Some(Activity::Turn(turn)) = active.as_mut() else {
            return None;
        };
        if turn.cancellation.is_cancelled() || turn.agent_id.as_deref() != Some(agent_id) {
            return None;
        }
        let (answer, receiver) = oneshot::channel();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        turn.events
            .send(ApprovalPrompt {
                id: id.clone(),
                tool: tool.to_owned(),
                summary,
            })
            .ok()?;
        turn.pending.insert(id, answer);
        Some(receiver)
    }
    pub(crate) async fn approve(&self, agent_id: &str, tool: &str, summary: String) -> bool {
        match self.publish(agent_id, tool, summary) {
            Some(answer) => answer.await.unwrap_or(false),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupt_releases_pending_approval_and_leaves_the_next_turn_usable() {
        let relay = Arc::new(ApprovalRelay::default());
        assert!(!relay.interrupt());
        let token = CancellationToken::new();
        let (activity, mut events) = relay.begin_turn(token.clone()).unwrap();
        relay.set_agent("first-agent");
        let mut answer = relay
            .publish("first-agent", "write", "write file".into())
            .unwrap();
        let first_id = events.try_recv().unwrap().id;
        assert!(relay.begin_switch().is_err());
        assert!(relay.interrupt());
        assert!(token.is_cancelled());
        assert!(!relay.interrupt());
        assert!(!relay.resolve(&first_id, true));
        assert!(matches!(
            answer.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));

        relay.finish_turn();
        assert!(relay.begin_switch().is_err());
        drop(activity);
        let switch = relay.begin_switch().unwrap();
        assert!(!relay.interrupt());
        drop(switch);
        let next_token = CancellationToken::new();
        let (_activity, mut events) = relay.begin_turn(next_token.clone()).unwrap();
        relay.set_agent("next-agent");
        assert!(
            relay
                .publish("first-agent", "write", "write file".into())
                .is_none()
        );
        let mut answer = relay
            .publish("next-agent", "write", "write file".into())
            .unwrap();
        assert!(!next_token.is_cancelled());
        let next_id = events.try_recv().unwrap().id;
        assert_ne!(first_id, next_id);
        assert!(relay.resolve(&next_id, true));
        assert!(matches!(answer.try_recv(), Ok(true)));
    }
}
