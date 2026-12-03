use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use nsh_core::prelude::JsObject;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{
    config::{command_rules, save_command_rule},
    permissions::{CommandApproval, CommandRule},
};

use super::turn_input::{FollowUp, TurnInput};

#[derive(JsObject)]
pub struct ApprovalPrompt {
    pub id: String,
    pub tool: String,
    pub summary: String,
    #[prop(skip_none)]
    pub reuse_label: Option<String>,
}

#[derive(Default)]
pub(crate) struct ApprovalRelay {
    state: Mutex<ApprovalState>,
    next_id: AtomicU64,
}

#[derive(Default)]
struct ApprovalState {
    active: Option<Activity>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ApprovalDecision {
    ApproveOnce,
    ApprovePrefix,
    Deny,
}

enum Activity {
    Turn(TurnState),
    Exclusive,
}

struct TurnState {
    cancellation: CancellationToken,
    input: Arc<TurnInput>,
    agent_id: Option<String>,
    events: mpsc::UnboundedSender<ApprovalPrompt>,
    pending: HashMap<String, PendingApproval>,
}

struct PendingApproval {
    answer: oneshot::Sender<ApprovalDecision>,
    can_approve_prefix: bool,
}

pub(super) struct ActivityGuard(Arc<ApprovalRelay>);

impl Drop for ActivityGuard {
    fn drop(&mut self) {
        self.0.state.lock().expect("approval state").active.take();
    }
}

impl ApprovalRelay {
    fn begin(self: &Arc<Self>, activity: Activity) -> Result<ActivityGuard, &'static str> {
        let mut state = self.state.lock().expect("approval state");
        if state.active.is_some() {
            return Err("当前会话正在处理另一项操作。");
        }
        state.active = Some(activity);
        Ok(ActivityGuard(self.clone()))
    }

    pub(super) fn begin_turn(
        self: &Arc<Self>,
        cancellation: CancellationToken,
        input: Arc<TurnInput>,
    ) -> Result<(ActivityGuard, mpsc::UnboundedReceiver<ApprovalPrompt>), &'static str> {
        let (events, receiver) = mpsc::unbounded_channel();
        let guard = self.begin(Activity::Turn(TurnState {
            cancellation,
            input,
            agent_id: None,
            events,
            pending: HashMap::new(),
        }))?;
        Ok((guard, receiver))
    }

    pub(super) fn begin_switch(self: &Arc<Self>) -> Result<ActivityGuard, &'static str> {
        self.begin(Activity::Exclusive)
    }

    pub(super) fn steer(&self, input: FollowUp) -> bool {
        let state = self.state.lock().expect("approval state");
        matches!(state.active.as_ref(), Some(Activity::Turn(turn)) if !turn.cancellation.is_cancelled() && turn.input.submit(input))
    }

    pub(super) fn set_agent(&self, id: &str) {
        if let Some(Activity::Turn(turn)) =
            self.state.lock().expect("approval state").active.as_mut()
        {
            turn.agent_id = Some(id.into());
        }
    }

    pub(super) fn finish_turn(&self) {
        self.state.lock().expect("approval state").active = Some(Activity::Exclusive);
    }

    pub(super) fn interrupt(&self) -> bool {
        let mut state = self.state.lock().expect("approval state");
        let Some(Activity::Turn(turn)) = state.active.as_mut() else {
            return false;
        };
        if turn.cancellation.is_cancelled() {
            return false;
        }
        turn.cancellation.cancel();
        turn.pending.clear();
        true
    }

    pub(super) fn resolve(&self, id: &str, decision: ApprovalDecision) -> bool {
        let mut state = self.state.lock().expect("approval state");
        let Some(Activity::Turn(turn)) = state.active.as_mut() else {
            return false;
        };
        if turn.cancellation.is_cancelled() {
            return false;
        }
        if decision == ApprovalDecision::ApprovePrefix
            && turn
                .pending
                .get(id)
                .is_none_or(|pending| !pending.can_approve_prefix)
        {
            return false;
        }
        let Some(pending) = turn.pending.remove(id) else {
            return false;
        };
        pending.answer.send(decision).is_ok()
    }

    fn request(
        &self,
        agent_id: &str,
        tool: &str,
        summary: String,
        reuse_label: Option<String>,
    ) -> Option<oneshot::Receiver<ApprovalDecision>> {
        let mut state = self.state.lock().expect("approval state");
        let Some(Activity::Turn(turn)) = state.active.as_mut() else {
            return None;
        };
        if turn.cancellation.is_cancelled() || turn.agent_id.as_deref() != Some(agent_id) {
            return None;
        }
        let can_approve_prefix = reuse_label.is_some();
        let (answer, receiver) = oneshot::channel();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        turn.events
            .send(ApprovalPrompt {
                id: id.clone(),
                tool: tool.to_owned(),
                summary,
                reuse_label,
            })
            .ok()?;
        turn.pending.insert(
            id,
            PendingApproval {
                answer,
                can_approve_prefix,
            },
        );
        Some(receiver)
    }

    pub(crate) async fn approve(&self, agent_id: &str, tool: &str, summary: String) -> bool {
        self.review(agent_id, tool, summary, None).await == ApprovalDecision::ApproveOnce
    }

    pub(crate) async fn approve_command(
        &self,
        agent_id: &str,
        directory: &Path,
        command: CommandApproval,
        summary: String,
    ) -> anyhow::Result<bool> {
        let Some(directory) = directory.to_str().map(str::to_owned) else {
            return Ok(self.approve(agent_id, "shell", summary).await);
        };
        let command_directory = directory.clone();
        let exact = matches!(&command, CommandApproval::Exact(_));
        let (reused, suggestion) = tokio::task::spawn_blocking(move || {
            let rules = command_rules(&command_directory).unwrap_or_default();
            let (commands, candidates, scope) = match command {
                CommandApproval::Prefix {
                    commands,
                    candidates,
                    scope,
                } => (commands, candidates, scope),
                CommandApproval::Exact(rule) => return (rules.contains(&rule), Some(rule)),
            };
            let chained = commands.len() > 1;
            let mut missing = commands.into_iter().filter(|words| {
                !rules.iter().any(|rule| {
                    rule.scope == scope
                        && !rule.prefix.is_empty()
                        && words.starts_with(&rule.prefix)
                })
            });
            let Some(first) = missing.next() else {
                return (true, None);
            };
            let prefix = if missing.next().is_some() {
                Some(first)
            } else {
                candidates
                    .into_iter()
                    .find(|prefix| first.starts_with(prefix))
                    .or_else(|| chained.then_some(first))
            };
            let suggestion = prefix.map(|prefix| CommandRule { scope, prefix });
            (false, suggestion)
        })
        .await?;
        if reused {
            return Ok(true);
        }
        let label = suggestion.as_ref().map(|rule| {
            if exact {
                return "以后允许这条完整命令（仅当前项目）".to_owned();
            }
            let prefix = rule
                .prefix
                .iter()
                .map(|arg| {
                    if !arg.is_empty()
                        && arg
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"_./:-".contains(&byte))
                    {
                        arg.clone()
                    } else {
                        format!("{arg:?}")
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            format!("以后允许以 {prefix} 开头的命令（仅当前项目）")
        });
        match self.review(agent_id, "shell", summary, label).await {
            ApprovalDecision::ApproveOnce => Ok(true),
            ApprovalDecision::Deny => Ok(false),
            ApprovalDecision::ApprovePrefix => {
                let rule = suggestion.expect("prefix approval requires a proposal");
                tokio::task::spawn_blocking(move || save_command_rule(&directory, &rule)).await??;
                Ok(true)
            }
        }
    }

    async fn review(
        &self,
        agent_id: &str,
        tool: &str,
        summary: String,
        reuse_label: Option<String>,
    ) -> ApprovalDecision {
        match self.request(agent_id, tool, summary, reuse_label) {
            Some(answer) => answer.await.unwrap_or(ApprovalDecision::Deny),
            None => ApprovalDecision::Deny,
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
        let (activity, mut events) = relay
            .begin_turn(token.clone(), Arc::new(TurnInput::default()))
            .unwrap();
        relay.set_agent("first-agent");
        let Some(mut answer) = relay.request("first-agent", "write", "write file".into(), None)
        else {
            panic!("file approval should be pending");
        };
        let first_id = events.try_recv().unwrap().id;
        assert!(relay.begin_switch().is_err());
        assert!(relay.interrupt());
        assert!(token.is_cancelled());
        assert!(!relay.interrupt());
        assert!(!relay.resolve(&first_id, ApprovalDecision::ApproveOnce));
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
        let (_activity, mut events) = relay
            .begin_turn(next_token.clone(), Arc::new(TurnInput::default()))
            .unwrap();
        relay.set_agent("next-agent");
        assert!(
            relay
                .request("first-agent", "write", "write file".into(), None)
                .is_none()
        );
        let Some(mut answer) = relay.request("next-agent", "write", "write file".into(), None)
        else {
            panic!("file approval should be pending");
        };
        assert!(!next_token.is_cancelled());
        let next_id = events.try_recv().unwrap().id;
        assert_ne!(first_id, next_id);
        assert!(!relay.resolve(&next_id, ApprovalDecision::ApprovePrefix));
        assert!(relay.resolve(&next_id, ApprovalDecision::ApproveOnce));
        assert!(matches!(
            answer.try_recv(),
            Ok(ApprovalDecision::ApproveOnce)
        ));
    }
}
