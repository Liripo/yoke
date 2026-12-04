use std::time::{Duration, Instant};

use nsh_core::prelude::JsObject;
use rig_core::completion::{
    ToolDefinition, Usage,
    message::{AssistantContent, DocumentData, Message, ToolResultContent, UserContent},
};
use serde::{Deserialize, Serialize};

/// The estimated composition of the model's context in tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsObject)]
pub struct ContextBreakdown {
    pub system_tokens: u64,
    pub tool_tokens: u64,
    pub message_tokens: u64,
}

/// The context size measured after the last completed model request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsObject)]
pub struct ContextUsage {
    pub used_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub window_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub breakdown: Option<ContextBreakdown>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub estimated: bool,
}

impl ContextBreakdown {
    pub(super) fn measure(preamble: &str, tools: &[ToolDefinition], message_tokens: u64) -> Self {
        let tool_tokens = tools
            .iter()
            .map(|tool| {
                4 + text_tokens(tool.name.as_str())
                    + text_tokens(&tool.description)
                    + text_tokens(&tool.parameters.to_string())
            })
            .sum();
        Self {
            system_tokens: text_tokens(preamble),
            tool_tokens,
            message_tokens,
        }
    }

    pub(super) fn snapshot(self, usage: &Usage, window_tokens: Option<u64>) -> ContextUsage {
        let reported = usage.context_tokens();
        ContextUsage {
            used_tokens: reported
                .unwrap_or_else(|| self.system_tokens + self.tool_tokens + self.message_tokens),
            window_tokens,
            breakdown: Some(self),
            estimated: reported.is_none(),
        }
    }
}

fn text_tokens(text: &str) -> u64 {
    text.len().div_ceil(4) as u64
}

pub(super) fn message_tokens(message: &Message) -> u64 {
    let body = match message {
        Message::System { content } => text_tokens(content),
        Message::User { content } => content
            .iter()
            .map(|item| {
                4 + match item {
                    UserContent::Text(text) => text_tokens(&text.text),
                    UserContent::ToolResult(result) => result
                        .content
                        .iter()
                        .map(|part| match part {
                            ToolResultContent::Text(text) => text_tokens(&text.text),
                            ToolResultContent::Json { value } => text_tokens(&value.to_string()),
                            ToolResultContent::Image(_) => 0,
                        })
                        .sum(),
                    UserContent::Document(document) => match &document.data {
                        DocumentData::Text(text) => text_tokens(text),
                        DocumentData::File(_) => 0,
                    },
                    UserContent::Image(_) | UserContent::Audio(_) | UserContent::Video(_) => 0,
                }
            })
            .sum(),
        Message::Assistant(message) => message
            .content
            .iter()
            .map(|item| {
                4 + match item {
                    AssistantContent::Text(text) => text_tokens(&text.text),
                    AssistantContent::Reasoning(reasoning) => text_tokens(&reasoning.text),
                    AssistantContent::ToolCall(call) => {
                        text_tokens(call.function.name.as_str())
                            + text_tokens(&call.function.raw_arguments())
                    }
                    AssistantContent::Opaque(item) if item.replay => {
                        text_tokens(&item.item.to_string())
                    }
                    _ => 0,
                }
            })
            .sum(),
    };
    4 + body
}

/// Timing and cache samples from the model steps of a completed turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsObject)]
pub struct TurnMetrics {
    pub steps: u64,
    pub model_ms: u64,
    pub tool_ms: u64,
    pub ttft_ms: u64,
    pub ttft_steps: u64,
    pub decode_ms: u64,
    pub decode_tokens: u64,
    pub cache_input_tokens: u64,
    pub cache_read_tokens: u64,
}

impl TurnMetrics {
    pub(super) fn record_response(
        &mut self,
        start: Instant,
        first_token: Option<Instant>,
        end: Instant,
        usage: &Usage,
    ) {
        self.steps += 1;
        self.model_ms += milliseconds(end.duration_since(start));
        if let Some(first_token) = first_token {
            self.ttft_ms += milliseconds(first_token.duration_since(start));
            self.ttft_steps += 1;
            let decode_ms = milliseconds(end.duration_since(first_token));
            if let Some(tokens) = usage.output_tokens.filter(|_| decode_ms > 0) {
                self.decode_ms += decode_ms;
                self.decode_tokens = self.decode_tokens.saturating_add(tokens);
            }
        }
        if let (Some(input), Some(cached)) = (usage.input_tokens, usage.cached_input_tokens)
            && cached <= input
        {
            self.cache_input_tokens = self.cache_input_tokens.saturating_add(input);
            self.cache_read_tokens = self.cache_read_tokens.saturating_add(cached);
        }
    }

    pub(super) fn record_tool(&mut self, duration: Duration) {
        self.tool_ms += milliseconds(duration);
    }
}

fn milliseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_provider_tokens_for_the_total_and_estimates_the_parts_separately() {
        let breakdown =
            ContextBreakdown::measure("system", &[], message_tokens(&Message::user("你好")));
        assert_eq!(
            (
                breakdown.system_tokens,
                breakdown.tool_tokens,
                breakdown.message_tokens
            ),
            (2, 0, 10)
        );
        let estimate = breakdown.snapshot(&Usage::new(), None);
        assert!(estimate.estimated);
        assert_eq!(estimate.used_tokens, 12);
        let reported = breakdown.snapshot(
            &Usage::new().input_tokens(100).output_tokens(20),
            Some(1000),
        );
        assert_eq!(reported.used_tokens, 120);
        assert_eq!(reported.breakdown, Some(breakdown));
        assert!(!reported.estimated);
    }

    #[test]
    fn pairs_decode_and_cache_counters_with_their_own_samples() {
        let start = Instant::now();
        let first = start + Duration::from_millis(250);
        let end = start + Duration::from_millis(1250);
        let mut metrics = TurnMetrics::default();
        metrics.record_response(
            start,
            Some(first),
            end,
            &Usage::new()
                .input_tokens(100)
                .cached_input_tokens(70)
                .output_tokens(50),
        );
        metrics.record_response(
            start,
            None,
            end,
            &Usage::new().input_tokens(200).output_tokens(20),
        );
        assert_eq!(
            (
                metrics.steps,
                metrics.model_ms,
                metrics.ttft_ms,
                metrics.ttft_steps
            ),
            (2, 2500, 250, 1)
        );
        assert_eq!((metrics.decode_tokens, metrics.decode_ms), (50, 1000));
        assert_eq!(
            (metrics.cache_read_tokens, metrics.cache_input_tokens),
            (70, 100)
        );
    }
}
