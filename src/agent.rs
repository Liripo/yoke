use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use nsh_core::prelude::JsObject;
use rig_core::{
    completion::{
        CompletionRequest, Reasoning, Usage, UsageTotals,
        message::{
            DocumentContent, DocumentData, DocumentMediaType, DocumentSourceKind, Image,
            ImageMediaType, Message, StopReason, ToolResultContent, UserContent,
        },
    },
    streaming::{Item, StreamEvent},
};
use rig_memory::estimate_message_tokens;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::config::ProviderApi;
use crate::conversation::approvals::ApprovalRelay;
use crate::conversation::turn_input::TurnInput;
use crate::permissions::{
    InteractivePermissions, Permissions, ToolApproval, ToolOutcome, ToolPolicy, ToolResult, ToolSet,
};

mod compaction;
mod metrics;
mod model;
mod trace;

use compaction::{Compaction, settings as compaction_settings};
pub(crate) use compaction::{ContextCheckpoint, ContextHistory, ContextTurn};
use metrics::message_tokens;
pub use metrics::{ContextBreakdown, ContextUsage, TurnMetrics};
pub(crate) use model::AgentModel;
pub use model::ModelReasoning;
use trace::{ResponseTrace, TraceTool};
pub use trace::{ToolStage, TraceItem, TraceKind};

const MAX_ITERATIONS: usize = 200;
const PREAMBLE: &str = "You are Yoke, a coding agent. Use the supplied tools to work on the current project. Follow the user's instructions and respect the active permissions. Report refused or failed actions accurately.";

pub struct AgentConfig {
    pub api: ProviderApi,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub work_dir: PathBuf,
    pub context_window: Option<u64>,
}

pub struct Agent {
    model: AgentModel,
    tools: ToolSet,
    pub(crate) history: ContextHistory,
    context_window: Option<u64>,
    reasoning: Option<Reasoning>,
    approvals: Option<(String, Arc<ApprovalRelay>)>,
    auto_review: bool,
}

pub(crate) struct Attachment {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
    pub name: String,
}

pub struct TurnOutcome {
    pub reply: String,
    pub reasoning: Option<String>,
    pub(crate) reported_effort: Option<String>,
    pub tools: Vec<ToolActivity>,
    pub usage: Option<Usage>,
    pub context: Option<ContextUsage>,
    pub metrics: Option<TurnMetrics>,
    pub(crate) follow_ups: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsObject)]
pub struct ToolActivity {
    pub index: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub success: Option<bool>,
}

pub(crate) enum TurnUpdate {
    Reasoning(String),
    Tool(ToolActivity),
    Trace(TraceItem),
}

pub(crate) type TurnObserver<'a> = dyn FnMut(TurnUpdate) + Send + 'a;

pub enum AgentProgress {
    IterationStarted {
        iteration: usize,
        max_iterations: usize,
    },
    ToolCallStarted {
        tool_name: String,
    },
    ToolCallCompleted {
        tool_name: String,
        success: bool,
    },
}

impl Agent {
    pub async fn start(config: AgentConfig) -> Result<Self> {
        Self::start_with_permissions(config, Permissions::ReadOnly).await
    }

    pub async fn start_with_permissions(
        config: AgentConfig,
        permissions: Permissions,
    ) -> Result<Self> {
        Self::new(config, ToolPolicy::Exec(permissions), None, None, None)
    }

    pub(crate) async fn start_interactive(
        config: AgentConfig,
        permissions: InteractivePermissions,
        reasoning: Option<&str>,
        id: &str,
        provider_session_key: &str,
        approvals: Arc<ApprovalRelay>,
    ) -> Result<Self> {
        Self::new(
            config,
            ToolPolicy::Interactive(permissions),
            reasoning,
            Some((id.to_owned(), approvals)),
            Some(provider_session_key),
        )
    }

    fn new(
        config: AgentConfig,
        policy: ToolPolicy,
        reasoning: Option<&str>,
        approvals: Option<(String, Arc<ApprovalRelay>)>,
        provider_session_key: Option<&str>,
    ) -> Result<Self> {
        let workspace = config
            .work_dir
            .canonicalize()
            .context("resolve working directory")?;
        ensure!(workspace.is_dir(), "working directory must be a directory");
        let model = AgentModel::new(config, provider_session_key)?;
        let context_window = model.context_window();
        let reasoning = model.resolve_reasoning(reasoning)?;
        Ok(Self {
            model,
            auto_review: matches!(
                policy,
                ToolPolicy::Interactive(InteractivePermissions::ApproveForMe)
            ),
            tools: ToolSet::new(policy, workspace).context("open workspace tools")?,
            history: ContextHistory::default(),
            context_window,
            reasoning,
            approvals,
        })
    }

    pub async fn run(&mut self, prompt: &str) -> Result<String> {
        Ok(self.run_turn(prompt, None).await?.reply)
    }

    pub async fn run_turn(
        &mut self,
        prompt: &str,
        on_progress: Option<fn(AgentProgress)>,
    ) -> Result<TurnOutcome> {
        let prompt = crate::skills::expand_prompt(self.tools.workspace(), None, prompt)?;
        self.complete(
            Message::user(prompt),
            CancellationToken::new(),
            on_progress,
            None,
            None,
            None,
        )
        .await?
        .context("model turn cancelled")
    }

    pub(crate) async fn conversation_turn(
        &mut self,
        prompt: &str,
        user_request: &str,
        attachments: Vec<Attachment>,
        cancellation: CancellationToken,
        updates: &mut TurnObserver<'_>,
        input: &TurnInput,
    ) -> Result<Option<TurnOutcome>> {
        let mut content = vec![UserContent::text(prompt)];
        for attachment in attachments {
            content.push(UserContent::text(format!("附件：{}", attachment.name)));
            match attachment.mime_type {
                "application/pdf" => content.push(UserContent::Document(DocumentContent {
                    data: DocumentData::File(DocumentSourceKind::Base64(
                        STANDARD.encode(attachment.bytes),
                    )),
                    media_type: Some(DocumentMediaType::PDF),
                    additional_params: None,
                })),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp" => {
                    let media_type = match attachment.mime_type {
                        "image/png" => ImageMediaType::PNG,
                        "image/jpeg" => ImageMediaType::JPEG,
                        "image/gif" => ImageMediaType::GIF,
                        _ => ImageMediaType::WEBP,
                    };
                    content.push(UserContent::Image(Image {
                        data: DocumentSourceKind::Base64(STANDARD.encode(attachment.bytes)),
                        media_type: Some(media_type),
                        ..Image::default()
                    }));
                }
                _ => content.push(UserContent::text(
                    String::from_utf8(attachment.bytes)
                        .context("附件必须为 UTF-8 文本")?
                        .chars()
                        .take(50_000)
                        .collect::<String>(),
                )),
            }
        }
        self.complete(
            Message::User { content },
            cancellation,
            None,
            Some(updates),
            Some(user_request),
            Some(input),
        )
        .await
    }

    async fn complete(
        &mut self,
        message: Message,
        cancellation: CancellationToken,
        on_progress: Option<fn(AgentProgress)>,
        mut updates: Option<&mut TurnObserver<'_>>,
        user_request: Option<&str>,
        input: Option<&TurnInput>,
    ) -> Result<Option<TurnOutcome>> {
        enum Sample<T> {
            Response(T),
            Interrupted,
            Steered,
        }

        let mut history = self.history.clone();
        let mut messages = vec![Arc::new(message)];
        let definitions = self.tools.definitions();
        let preamble = self.preamble();
        let overhead = ContextBreakdown::measure(&preamble, &definitions, 0);
        let input_limit = self.model.input_limit();
        let settings = compaction_settings(input_limit);
        let mut auto_checked = false;
        let mut overflow_retried = false;
        let mut totals = UsageTotals::default();
        let mut metrics = TurnMetrics::default();
        let mut reasoning_parts = Vec::new();
        let mut tools = Vec::new();
        let mut follow_ups = Vec::new();
        let mut reviewer_request = user_request.unwrap_or_default().to_owned();
        let mut trace_index = 0;
        for iteration in 1..=MAX_ITERATIONS {
            if cancellation.is_cancelled() {
                return Ok(None);
            }
            if let Some(input) = input {
                for follow_up in input.drain() {
                    if let Some(post) = updates.as_deref_mut() {
                        post(TurnUpdate::Trace(TraceItem::user(
                            trace_index,
                            follow_up.display.clone(),
                        )));
                        trace_index += 1;
                    }
                    reviewer_request.push_str("\n\n");
                    reviewer_request.push_str(&follow_up.display);
                    messages.push(Arc::new(Message::user(&follow_up.text)));
                    follow_ups.push(follow_up.text);
                }
            }
            if let Some(progress) = on_progress {
                progress(AgentProgress::IterationStarted {
                    iteration,
                    max_iterations: MAX_ITERATIONS,
                });
            }
            if updates.is_some()
                && !auto_checked
                && let Some(limit) = input_limit
            {
                let tokens = overhead.system_tokens
                    + overhead.tool_tokens
                    + history
                        .messages()
                        .chain(messages.iter().cloned())
                        .map(|message| estimate_message_tokens(&message))
                        .sum::<u64>();
                if settings.should_compact(tokens, limit) {
                    auto_checked = true;
                    // The estimate leaves room to try the original request if summarization fails.
                    let _ = history
                        .compact(&self.model, &messages, Compaction::NearLimit, &cancellation)
                        .await;
                    if cancellation.is_cancelled() {
                        return Ok(None);
                    }
                }
            }
            let (last, earlier) = messages.split_last().expect("a turn starts with input");
            let request = CompletionRequest::new(last.as_ref().clone())
                .preamble(preamble.as_str())
                .messages(history.messages().chain(earlier.iter().cloned()))
                .tools(definitions.clone());
            let model_start = Instant::now();
            let mut first_token = None;
            let mut trace = ResponseTrace::default();
            let finish = async {
                let mut stream = self.model.stream(request, self.reasoning)?;
                if let Some(post) = updates.as_deref_mut() {
                    let mut pending = if reasoning_parts.is_empty() {
                        String::new()
                    } else {
                        "\n\n".into()
                    };
                    let mut last = None::<Instant>;
                    while let Some(event) = stream.next().await {
                        let Item::Event(event) = event? else { continue };
                        if first_token.is_none()
                            && match &event {
                                StreamEvent::Text { text, .. }
                                | StreamEvent::Reasoning { text, .. } => !text.is_empty(),
                                StreamEvent::Arguments { json, .. } => !json.is_empty(),
                                _ => false,
                            }
                        {
                            first_token = Some(Instant::now());
                        }
                        trace.push(&event, &mut trace_index, post);
                        if let StreamEvent::Reasoning { text, .. } = event {
                            pending.push_str(&text);
                            if last.is_none_or(|at| at.elapsed() >= Duration::from_millis(50)) {
                                post(TurnUpdate::Reasoning(std::mem::take(&mut pending)));
                                last = Some(Instant::now());
                            }
                        }
                    }
                    if last.is_some() && !pending.is_empty() {
                        post(TurnUpdate::Reasoning(pending));
                    }
                }
                stream.finish().await
            };
            let response = tokio::select! {
                biased;
                _ = cancellation.cancelled() => Sample::Interrupted,
                _ = async { input.expect("enabled steering").wait().await }, if input.is_some() => Sample::Steered,
                response = tokio::time::timeout(Duration::from_secs(180), finish) => Sample::Response(response),
            };
            let model_end = Instant::now();
            if let Some(post) = updates.as_deref_mut() {
                trace.flush(post);
            }
            let response = match response {
                Sample::Response(response) => response,
                Sample::Interrupted => return Ok(None),
                Sample::Steered => continue,
            };
            let response = match response.context("模型服务回复超时，请重试。")? {
                Ok(response) => response,
                Err(error) if updates.is_some() && error.report().is_context_overflow() => {
                    if !overflow_retried {
                        overflow_retried = true;
                        if history
                            .compact(&self.model, &messages, Compaction::Overflow, &cancellation)
                            .await
                            .context("模型上下文超出上限，压缩失败。")?
                        {
                            continue;
                        }
                        if cancellation.is_cancelled() {
                            return Ok(None);
                        }
                    }
                    bail!("模型上下文超出上限，请缩短当前消息或开始新会话。");
                }
                Err(error) => return Err(provider_error(error)),
            };
            ensure!(!response.stop().is_failure(), "模型服务未能完成回复。");
            metrics.record_response(model_start, first_token, model_end, &response.usage);
            totals.record(&response.usage);
            let reasoning = response.reasoning();
            if !reasoning.trim().is_empty() {
                reasoning_parts.push(reasoning);
            }
            let message = response.message().context("模型服务返回空回复")?;
            messages.push(Arc::new(message));

            let mut results = Vec::new();
            let approval = self.approvals.as_ref().map(|(id, relay)| ToolApproval {
                agent_id: id,
                relay,
                reviewer: self
                    .auto_review
                    .then_some((&self.model, reviewer_request.as_str())),
            });
            for call in response.tool_calls() {
                if cancellation.is_cancelled() {
                    return Ok(None);
                }
                if input.is_some_and(TurnInput::has_pending) {
                    let mut answer = call.result(vec![ToolResultContent::text(
                        "Skipped because the user sent a follow-up before this tool started. Reassess before retrying.",
                    )]);
                    answer.is_error = true;
                    results.push(answer);
                    continue;
                }
                let tool_name = call.function.name.to_string();
                let mut trace_entry = updates.is_some().then(|| {
                    let entry = TraceItem {
                        index: trace_index,
                        kind: TraceKind::Tool,
                        text: tool_target(&tool_name, &call.function.arguments).unwrap_or_default(),
                        tool: Some(TraceTool {
                            name: tool_name.clone(),
                            stage: ToolStage::Preparing,
                            output: String::new(),
                            omitted_lines: 0,
                            clipped_line: false,
                        }),
                    };
                    trace_index += 1;
                    entry
                });
                let activity = updates.as_deref_mut().map(|post| {
                    let activity = ToolActivity {
                        index: tools.len() as u32,
                        name: tool_name.clone(),
                        target: trace_entry
                            .as_ref()
                            .and_then(|entry| (!entry.text.is_empty()).then(|| entry.text.clone())),
                        success: None,
                    };
                    post(TurnUpdate::Tool(activity.clone()));
                    if let Some(entry) = &trace_entry {
                        post(TurnUpdate::Trace(entry.clone()));
                    }
                    activity
                });
                if let Some(progress) = on_progress {
                    progress(AgentProgress::ToolCallStarted {
                        tool_name: tool_name.clone(),
                    });
                }
                let result = if matches!(response.stop(), StopReason::Length)
                    || call.function.invalid_arguments.is_some()
                {
                    ToolResult::error("Incomplete tool arguments. Submit a complete call.")
                } else {
                    let mut running_since = None;
                    let mut progress = |stage| {
                        if stage == ToolStage::Running {
                            running_since.get_or_insert_with(Instant::now);
                        }
                        if let (Some(post), Some(entry)) =
                            (updates.as_deref_mut(), trace_entry.as_mut())
                        {
                            if let Some(tool) = &mut entry.tool {
                                tool.stage = stage;
                            }
                            post(TurnUpdate::Trace(entry.clone()));
                        }
                    };
                    let result = self
                        .tools
                        .call(
                            &tool_name,
                            serde_json::Value::Object(call.function.arguments.clone()),
                            approval.as_ref(),
                            &cancellation,
                            &mut progress,
                        )
                        .await;
                    if let Some(start) = running_since {
                        metrics.record_tool(start.elapsed());
                    }
                    result
                };
                if cancellation.is_cancelled() {
                    return Ok(None);
                }
                let is_error = result.outcome != ToolOutcome::Completed;
                if let Some(progress) = on_progress {
                    progress(AgentProgress::ToolCallCompleted {
                        tool_name,
                        success: !is_error,
                    });
                }
                let stage = match result.outcome {
                    ToolOutcome::Completed => ToolStage::Completed,
                    ToolOutcome::Failed => ToolStage::Failed,
                    ToolOutcome::Denied => ToolStage::Denied,
                };
                let output = result.text();
                if let (Some(post), Some(mut entry)) = (updates.as_deref_mut(), trace_entry) {
                    if let Some(tool) = &mut entry.tool {
                        tool.finish(stage, &output);
                    }
                    post(TurnUpdate::Trace(entry));
                }
                if let (Some(post), Some(mut activity)) = (updates.as_deref_mut(), activity) {
                    activity.success = Some(!is_error);
                    post(TurnUpdate::Tool(activity.clone()));
                    tools.push(activity);
                }
                let mut answer = call.result(vec![ToolResultContent::text(output)]);
                answer.is_error = is_error;
                results.push(answer);
            }
            if results.is_empty() {
                if input.is_some_and(|input| !input.finish_if_idle()) {
                    continue;
                }
                let reply = response.text();
                ensure!(!reply.trim().is_empty(), "模型服务返回空回复。");
                if let Some(post) = updates.as_deref_mut() {
                    trace.finish_answer(post);
                }
                history.push(messages);
                let context = updates
                    .is_some()
                    .then(|| self.context_usage(&history, &response.usage));
                self.history = history;
                let usage = (totals.tokens.input_tokens.is_some()
                    || totals.tokens.output_tokens.is_some()
                    || totals.tokens.reasoning_tokens.is_some())
                .then_some(totals.tokens);
                return Ok(Some(TurnOutcome {
                    reply,
                    reasoning: (!reasoning_parts.is_empty()).then(|| reasoning_parts.join("\n\n")),
                    reported_effort: response
                        .raw
                        .pointer("/reasoning/effort")
                        .and_then(Value::as_str)
                        .filter(|effort| {
                            !effort.trim().is_empty() && !effort.chars().any(char::is_control)
                        })
                        .map(str::to_owned),
                    tools,
                    usage,
                    context,
                    metrics: updates.is_some().then_some(metrics),
                    follow_ups,
                }));
            }
            messages.push(Arc::new(Message::tool_results(results)));
        }
        bail!("Reached the tool-call limit ({MAX_ITERATIONS}).")
    }

    fn preamble(&self) -> String {
        match self.tools.shell_approval_instructions() {
            Some(instructions) => format!("{PREAMBLE}\n\n{instructions}"),
            None => PREAMBLE.to_owned(),
        }
    }

    fn context_usage(&self, history: &ContextHistory, usage: &Usage) -> ContextUsage {
        let tokens = history
            .messages()
            .map(|message| message_tokens(&message))
            .sum();
        ContextBreakdown::measure(&self.preamble(), &self.tools.definitions(), tokens)
            .snapshot(usage, self.context_window)
    }

    pub(crate) async fn compact_history(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<Option<(ContextHistory, ContextUsage)>> {
        let mut history = self.history.clone();
        if history
            .compact(&self.model, &[], Compaction::Manual, cancellation)
            .await?
        {
            let usage = self.context_usage(&history, &Usage::default());
            Ok(Some((history, usage)))
        } else {
            Ok(None)
        }
    }
}

fn tool_target(name: &str, arguments: &Map<String, Value>) -> Option<String> {
    let field = match name {
        "shell" => "command",
        "grep" | "glob" => "pattern",
        "csv_export" => "filename",
        "file_read" | "file_write" | "edit" | "apply_patch" | "list" => "path",
        _ => return None,
    };
    let text = arguments.get(field).and_then(Value::as_str)?;
    let mut chars = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch });
    let mut target: String = chars.by_ref().take(240).collect();
    if chars.next().is_some() {
        target.push('…');
    }
    Some(target)
}

fn provider_error(error: rig_core::error::ProviderError) -> anyhow::Error {
    anyhow::anyhow!(
        "模型服务请求失败（{:?}）。请检查服务商的连接配置和 API 协议。",
        error.kind()
    )
}
