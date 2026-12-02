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
    Model,
    completion::{
        CompletionRequest, Usage, UsageTotals,
        message::{
            DocumentContent, DocumentData, DocumentMediaType, DocumentSourceKind, Image,
            ImageMediaType, Message, StopReason, ToolResultContent, UserContent,
        },
    },
    providers::openai::{OpenAIConfig, responses_api::wire::Responses},
    streaming::{Item, StreamEvent},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::conversation::approvals::ApprovalRelay;
use crate::permissions::{
    InteractivePermissions, Permissions, ToolApproval, ToolPolicy, ToolResult, ToolSet,
};

const MAX_ITERATIONS: usize = 200;
const PREAMBLE: &str = "You are Yoke, a coding agent. Use the supplied tools to work on the current project. Follow the user's instructions and respect the active permissions. Report refused or failed actions accurately.";

pub struct AgentConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub work_dir: PathBuf,
}

pub struct Agent {
    model: Model<Responses>,
    tools: ToolSet,
    messages: Vec<Arc<Message>>,
    reasoning: Option<ReasoningEffort>,
    approvals: Option<(String, Arc<ApprovalRelay>)>,
    auto_review: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReasoningEffort {
    Low,
    Medium,
    High,
}

impl ReasoningEffort {
    fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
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
    pub context_tokens: Option<u64>,
    pub context_window: Option<u64>,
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
        Self::new(config, ToolPolicy::Exec(permissions), None, None)
    }

    pub(crate) async fn start_interactive(
        config: AgentConfig,
        permissions: InteractivePermissions,
        reasoning: Option<ReasoningEffort>,
        id: &str,
        approvals: Arc<ApprovalRelay>,
    ) -> Result<Self> {
        Self::new(
            config,
            ToolPolicy::Interactive(permissions),
            reasoning,
            Some((id.to_owned(), approvals)),
        )
    }

    fn new(
        config: AgentConfig,
        policy: ToolPolicy,
        reasoning: Option<ReasoningEffort>,
        approvals: Option<(String, Arc<ApprovalRelay>)>,
    ) -> Result<Self> {
        let workspace = config
            .work_dir
            .canonicalize()
            .context("resolve working directory")?;
        ensure!(workspace.is_dir(), "working directory must be a directory");
        let http = rig_reqwest::reqwest::Client::builder()
            .redirect(rig_reqwest::reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .context("create model transport")?;
        let model = OpenAIConfig::new(config.api_key)
            .with_base_url(config.base_url)
            .connect(rig_reqwest::ReqwestClient::from(http))
            .responses(config.model);
        Ok(Self {
            model,
            auto_review: matches!(
                policy,
                ToolPolicy::Interactive(InteractivePermissions::ApproveForMe)
            ),
            tools: ToolSet::new(policy, workspace).context("open workspace tools")?,
            messages: Vec::new(),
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
        self.complete(
            Message::user(prompt),
            &[],
            CancellationToken::new(),
            on_progress,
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
        seed: &[(String, String)],
        attachments: Vec<Attachment>,
        cancellation: CancellationToken,
        updates: &mut TurnObserver<'_>,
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
            seed,
            cancellation,
            None,
            Some(updates),
            Some(user_request),
        )
        .await
    }

    async fn complete(
        &mut self,
        input: Message,
        seed: &[(String, String)],
        cancellation: CancellationToken,
        on_progress: Option<fn(AgentProgress)>,
        mut updates: Option<&mut TurnObserver<'_>>,
        user_request: Option<&str>,
    ) -> Result<Option<TurnOutcome>> {
        let mut messages = self.messages.clone();
        if messages.is_empty() {
            messages.extend(seed.iter().map(|(role, text)| {
                Arc::new(if role == "assistant" {
                    Message::assistant(text)
                } else {
                    Message::user(text)
                })
            }));
        }
        messages.push(Arc::new(input));
        let definitions = self.tools.definitions();
        let preamble = match self.tools.shell_approval_instructions() {
            Some(instructions) => format!("{PREAMBLE}\n\n{instructions}"),
            None => PREAMBLE.to_owned(),
        };
        let mut totals = UsageTotals::default();
        let mut reasoning_parts = Vec::new();
        let mut tools = Vec::new();
        let mut params = json!({"store": false});
        if let Some(reasoning) = self.reasoning {
            params["reasoning"] = json!({"effort": reasoning.as_str()});
        }
        let approval = self.approvals.as_ref().map(|(id, relay)| ToolApproval {
            agent_id: id,
            relay,
            reviewer: self
                .auto_review
                .then(|| (&self.model, user_request.unwrap_or_default())),
        });

        for iteration in 1..=MAX_ITERATIONS {
            if let Some(progress) = on_progress {
                progress(AgentProgress::IterationStarted {
                    iteration,
                    max_iterations: MAX_ITERATIONS,
                });
            }
            let (last, history) = messages.split_last().expect("a turn starts with input");
            let request = CompletionRequest::new(last.as_ref().clone())
                .preamble(preamble.as_str())
                .messages(history.iter().cloned())
                .tools(definitions.clone())
                .additional_params(params.clone());
            let mut stream = self.model.stream(request).map_err(provider_error)?;
            let finish = async {
                if let Some(post) = updates.as_deref_mut() {
                    let mut pending = if reasoning_parts.is_empty() {
                        String::new()
                    } else {
                        "\n\n".into()
                    };
                    let mut last = None::<Instant>;
                    while let Some(event) = stream.next().await {
                        if let Item::Event(StreamEvent::Reasoning { text, .. }) = event? {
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
                _ = cancellation.cancelled() => return Ok(None),
                response = tokio::time::timeout(Duration::from_secs(180), finish) => {
                    response.context("模型服务回复超时，请重试。")?.map_err(provider_error)?
                }
            };
            ensure!(!response.stop().is_failure(), "模型服务未能完成回复。");
            totals.record(&response.usage);
            let reasoning = response.reasoning();
            if !reasoning.trim().is_empty() {
                reasoning_parts.push(reasoning);
            }
            let context_tokens = response.usage.context_tokens();
            let message = response.message().context("模型服务返回空回复")?;
            messages.push(Arc::new(message));

            let mut results = Vec::new();
            for call in response.tool_calls() {
                if cancellation.is_cancelled() {
                    return Ok(None);
                }
                let tool_name = call.function.name.to_string();
                let activity = updates.as_deref_mut().map(|post| {
                    let activity = ToolActivity {
                        index: tools.len() as u32,
                        name: tool_name.clone(),
                        target: tool_target(&tool_name, &call.function.arguments),
                        success: None,
                    };
                    post(TurnUpdate::Tool(activity.clone()));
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
                    self.tools
                        .call(
                            &tool_name,
                            serde_json::Value::Object(call.function.arguments.clone()),
                            approval.as_ref(),
                            &cancellation,
                        )
                        .await
                };
                if cancellation.is_cancelled() {
                    return Ok(None);
                }
                if let Some(progress) = on_progress {
                    progress(AgentProgress::ToolCallCompleted {
                        tool_name,
                        success: !result.is_error,
                    });
                }
                let is_error = result.is_error;
                if let (Some(post), Some(mut activity)) = (updates.as_deref_mut(), activity) {
                    activity.success = Some(!is_error);
                    post(TurnUpdate::Tool(activity.clone()));
                    tools.push(activity);
                }
                let mut answer = call.result(vec![ToolResultContent::text(result.text())]);
                answer.is_error = is_error;
                results.push(answer);
            }
            if results.is_empty() {
                let reply = response.text();
                ensure!(!reply.trim().is_empty(), "模型服务返回空回复。");
                self.messages = messages;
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
                        .and_then(|effort| match effort {
                            "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" => {
                                Some(effort.to_owned())
                            }
                            _ => None,
                        }),
                    tools,
                    usage,
                    context_tokens,
                    context_window: None,
                }));
            }
            messages.push(Arc::new(Message::tool_results(results)));
        }
        bail!("Reached the tool-call limit ({MAX_ITERATIONS}).")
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
        "模型服务请求失败（{:?}）。请检查 Provider 配置和 Responses API 支持。",
        error.kind()
    )
}
