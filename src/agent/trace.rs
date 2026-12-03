use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use nsh_core::prelude::{JsObject, PropEnum};
use rig_core::{
    completion::message::AssistantContent,
    streaming::{Part, StreamEvent},
};
use serde::{Deserialize, Serialize};

use super::{TurnObserver, TurnUpdate};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PropEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceKind {
    User,
    Assistant,
    Reasoning,
    Tool,
    Answer,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PropEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStage {
    Preparing,
    Reviewing,
    Running,
    Completed,
    Failed,
    Denied,
    Interrupted,
}

impl ToolStage {
    pub(crate) fn is_pending(self) -> bool {
        matches!(self, Self::Preparing | Self::Reviewing | Self::Running)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsObject)]
pub struct TraceTool {
    pub name: String,
    pub stage: ToolStage,
    pub output: String,
    pub omitted_lines: u32,
    pub clipped_line: bool,
}

impl TraceTool {
    pub(super) fn finish(&mut self, stage: ToolStage, output: &str) {
        const MAX_LINES: usize = 60;
        const MAX_LINE_CHARS: usize = 240;
        self.stage = stage;
        self.omitted_lines = output.lines().count().saturating_sub(MAX_LINES) as u32;
        for (index, line) in output.lines().take(MAX_LINES).enumerate() {
            if index > 0 {
                self.output.push('\n');
            }
            let mut chars = line.chars();
            self.output.extend(
                chars.by_ref().take(MAX_LINE_CHARS).map(
                    |ch| {
                        if ch.is_control() { ' ' } else { ch }
                    },
                ),
            );
            if chars.next().is_some() {
                self.output.push('…');
                self.clipped_line = true;
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsObject)]
pub struct TraceItem {
    pub index: u32,
    pub kind: TraceKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub tool: Option<TraceTool>,
}

impl TraceItem {
    pub(crate) fn user(index: u32, text: String) -> Self {
        Self {
            index,
            kind: TraceKind::User,
            text,
            tool: None,
        }
    }
}

struct StreamPart {
    item: TraceItem,
    has_phase: bool,
    last_sent: Option<Instant>,
    dirty: bool,
}

#[derive(Default)]
pub(super) struct ResponseTrace {
    indices: HashMap<Part, usize>,
    parts: Vec<StreamPart>,
}

impl ResponseTrace {
    pub(super) fn push(
        &mut self,
        event: &StreamEvent,
        index: &mut u32,
        post: &mut TurnObserver<'_>,
    ) {
        let (part, kind, text, phase, complete) = match event {
            StreamEvent::Text { part, text } => (*part, TraceKind::Assistant, text, None, false),
            StreamEvent::Reasoning { part, text } => {
                (*part, TraceKind::Reasoning, text, None, false)
            }
            StreamEvent::End { part, content } => match content {
                AssistantContent::Text(text) => {
                    let phase = text
                        .native
                        .as_ref()
                        .and_then(|native| native.item.get("phase"))
                        .and_then(serde_json::Value::as_str);
                    let kind = if phase == Some("final_answer") {
                        TraceKind::Answer
                    } else {
                        TraceKind::Assistant
                    };
                    (*part, kind, &text.text, phase, true)
                }
                AssistantContent::Reasoning(reasoning) => {
                    (*part, TraceKind::Reasoning, &reasoning.text, None, true)
                }
                _ => return,
            },
            _ => return,
        };
        if text.is_empty() {
            return;
        }
        let slot = *self.indices.entry(part).or_insert_with(|| {
            let slot = self.parts.len();
            self.parts.push(StreamPart {
                item: TraceItem {
                    index: *index,
                    kind,
                    text: String::new(),
                    tool: None,
                },
                has_phase: false,
                last_sent: None,
                dirty: false,
            });
            *index += 1;
            slot
        });
        let part = &mut self.parts[slot];
        if complete {
            part.has_phase = phase.is_some();
            part.dirty |= part.item.text != *text || part.item.kind != kind;
            part.item.text.clone_from(text);
            part.item.kind = kind;
        } else {
            part.item.text.push_str(text);
            part.dirty = true;
        }
        if !part.dirty {
            return;
        }
        if part
            .last_sent
            .is_none_or(|at| at.elapsed() >= Duration::from_millis(50))
        {
            Self::send(part, post);
        }
    }

    pub(super) fn flush(&mut self, post: &mut TurnObserver<'_>) {
        for part in &mut self.parts {
            if part.dirty {
                Self::send(part, post);
            }
        }
    }

    pub(super) fn finish_answer(&mut self, post: &mut TurnObserver<'_>) {
        if self
            .parts
            .iter()
            .any(|part| part.item.kind == TraceKind::Answer)
        {
            return;
        }
        if let Some(part) = self
            .parts
            .iter_mut()
            .rev()
            .find(|p| p.item.kind == TraceKind::Assistant && !p.has_phase)
        {
            part.item.kind = TraceKind::Answer;
            Self::send(part, post);
        }
    }

    fn send(part: &mut StreamPart, post: &mut TurnObserver<'_>) {
        post(TurnUpdate::Trace(part.item.clone()));
        part.last_sent = Some(Instant::now());
        part.dirty = false;
    }
}
