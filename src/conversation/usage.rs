use nsh_core::prelude::JsObject;
use rig_core::completion::Usage;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize, JsObject)]
pub struct TurnUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub reasoning_tokens: Option<u64>,
    /// Whether at least one model call missed a token count.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

impl From<Usage> for TurnUsage {
    fn from(usage: Usage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cached_input_tokens: usage.cached_input_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            partial: !usage.tokens_complete(),
        }
    }
}

impl TurnUsage {
    fn add(&mut self, usage: Self) {
        fn add_count(total: &mut Option<u64>, count: Option<u64>) {
            if let Some(value) = count {
                *total = Some(total.unwrap_or_default().saturating_add(value));
            }
        }
        add_count(&mut self.input_tokens, usage.input_tokens);
        add_count(&mut self.output_tokens, usage.output_tokens);
        add_count(&mut self.cached_input_tokens, usage.cached_input_tokens);
        add_count(&mut self.reasoning_tokens, usage.reasoning_tokens);
        self.partial |= usage.partial;
    }
}

#[derive(Debug, Default, PartialEq, Eq, JsObject)]
pub struct UsageDay {
    pub start_ms: u64,
    pub turns: u64,
    pub metered_turns: u64,
    pub usage: TurnUsage,
}

impl UsageDay {
    pub(super) fn record(&mut self, usage: Option<TurnUsage>) {
        self.turns += 1;
        if let Some(usage) = usage {
            if !usage.partial && usage.input_tokens.is_some() && usage.output_tokens.is_some() {
                self.metered_turns += 1;
            }
            self.usage.add(usage);
        }
    }
}
