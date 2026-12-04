use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use rig_core::{
    completion::Message,
    conversation::{Conversation, Entry},
};
use rig_memory::{
    CompactionSettings, SummaryState, apply_summary, estimate_tokens, prepare_compaction_at,
    summary_author, summary_request, summary_state, summary_text,
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{AgentModel, provider_error};

/// The summary and the number of completed turns it replaces in the model's history.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub(crate) struct ContextCheckpoint {
    pub(crate) turns: usize,
    summary: String,
}

pub(crate) type ContextTurn = Vec<Arc<Message>>;

#[derive(Clone, Default)]
pub(crate) struct ContextHistory {
    turns: Vec<ContextTurn>,
    pub(crate) checkpoint: Option<ContextCheckpoint>,
}

pub(super) enum Compaction {
    NearLimit,
    Overflow,
    Manual,
}

pub(super) fn settings(input_limit: Option<u64>) -> CompactionSettings {
    let mut settings = CompactionSettings::default();
    if let Some(limit) = input_limit {
        settings.reserve_tokens = settings.reserve_tokens.min(limit / 4);
        settings.keep_recent_tokens = settings.keep_recent_tokens.min(limit / 2);
    }
    settings
}

impl ContextHistory {
    pub(crate) fn restore(turns: &[ContextTurn], checkpoint: Option<ContextCheckpoint>) -> Self {
        let skipped = checkpoint.as_ref().map_or(0, |checkpoint| checkpoint.turns);
        Self {
            turns: turns[skipped..].to_vec(),
            checkpoint,
        }
    }

    pub(super) fn push(&mut self, turn: ContextTurn) {
        self.turns.push(turn);
    }

    pub(super) fn messages(&self) -> impl Iterator<Item = Arc<Message>> + '_ {
        self.checkpoint
            .iter()
            .map(|checkpoint| Arc::new(Message::user(&checkpoint.summary)))
            .chain(self.turns.iter().flatten().cloned())
    }

    pub(super) async fn compact(
        &mut self,
        model: &AgentModel,
        pending: &[Arc<Message>],
        mode: Compaction,
        cancellation: &CancellationToken,
    ) -> Result<bool> {
        let keep = settings(model.input_limit()).keep_recent_tokens;
        let mut recent = estimate_tokens(pending);
        let mut count = self.turns.len();
        for turn in self.turns.iter().rev() {
            if recent >= keep {
                break;
            }
            recent += estimate_tokens(turn);
            count -= 1;
        }
        if count == 0 {
            count = match mode {
                Compaction::NearLimit if recent > keep.saturating_mul(2) => {
                    usize::from(!self.turns.is_empty())
                }
                Compaction::NearLimit => 0,
                Compaction::Manual if self.turns.len() == 1 && recent > keep => 1,
                Compaction::Manual => self.turns.len().saturating_sub(1),
                Compaction::Overflow => self.turns.len().div_ceil(2),
            };
        }
        if count == 0 {
            return Ok(false);
        }

        let mut conversation = Conversation::new();
        if let Some(checkpoint) = &self.checkpoint {
            conversation.push(Entry::new(Message::user(&checkpoint.summary)).by(summary_author()));
        }
        let first_kept =
            conversation.messages().len() + self.turns[..count].iter().map(Vec::len).sum::<usize>();
        conversation.extend(self.turns.iter().flatten().chain(pending).cloned());
        let plan = prepare_compaction_at(&conversation, first_kept)
            .context("找不到可以安全压缩的会话边界。")?;
        let older: Vec<_> = plan
            .to_summarize
            .iter()
            .chain(&plan.turn_prefix)
            .cloned()
            .collect();
        let spec = model.summary_spec();
        let max_tokens = spec
            .output_limit()
            .map_or(4096, |limit| u64::from(limit).min(4096))
            .min(model.input_limit().map_or(4096, |limit| (limit / 4).max(1)));
        let request = summary_request(&older, (plan.previous.as_ref(), ""), &spec, None)?;
        let max_tokens = request
            .max_tokens
            .map_or(max_tokens, |limit| limit.min(max_tokens));
        let request = request.max_tokens(max_tokens);
        let response = tokio::select! {
            biased;
            _ = cancellation.cancelled() => return Ok(false),
            result = tokio::time::timeout(Duration::from_secs(180), async {
                model.stream(request, None)?.finish().await
            }) => result.context("上下文压缩超时。")?.map_err(provider_error)?,
        };
        let summary = summary_text(&response, "上下文压缩")?;
        let state = SummaryState {
            summary,
            read_files: plan.files.read_files,
            modified_files: plan.files.modified_files,
        };
        apply_summary(&mut conversation, &plan.replaces, &state).context("无法应用会话摘要。")?;
        let summary = summary_state(&conversation)
            .message()
            .context("模型没有生成有效摘要。")?;
        ensure!(
            estimate_tokens(&[Message::user(&summary)]) < estimate_tokens(&plan.replaces),
            "摘要没有缩小上下文。"
        );
        let turns = self.checkpoint.as_ref().map_or(0, |item| item.turns) + count;
        self.turns.drain(..count);
        self.checkpoint = Some(ContextCheckpoint { turns, summary });
        Ok(true)
    }
}
