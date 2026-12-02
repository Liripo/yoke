pub(crate) mod approvals;
mod attachments;
mod file_picker;
mod model_cache;
mod prompt_history;
mod sessions;
mod usage;

use std::{
    env,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use clap::ValueEnum;
use nsh_core::prelude::{Callback, Instance, JsObject, class};
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::agent::{Agent, Attachment, ReasoningEffort, ToolActivity, TurnObserver, TurnUpdate};
use crate::config::{
    ModelCatalog, ProviderSettings, TerminalProject, config_path, config_revision,
    load_agent_config, load_draft_model_listing_config, load_model_catalog, load_provider_config,
    load_provider_settings, load_top_level_config, save_default_model, save_project_trust,
    save_provider, terminal_project,
};
use crate::permissions::InteractivePermissions;
use crate::skills::{self, SkillSummary};

use approvals::{ActivityGuard, ApprovalDecision, ApprovalPrompt, ApprovalRelay};
use model_cache::ModelDiscovery;
use sessions::{
    Exchange, OpenedSession, ProjectCatalog, RecentSession, SessionStore, SessionSummary,
    Transcript,
};
use usage::{TurnUsage, UsageDay};

static TERMINAL_EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn take_terminal_exit_request() -> bool {
    TERMINAL_EXIT_REQUESTED.swap(false, Ordering::Relaxed)
}

fn launch_directory() -> std::io::Result<PathBuf> {
    env::current_dir().and_then(|cwd| cwd.canonicalize())
}

#[derive(PartialEq, Eq)]
struct Settings {
    model: Option<String>,
    provider: Option<String>,
    permissions: InteractivePermissions,
    reasoning: Option<ReasoningEffort>,
    config_revision: u64,
}

struct Prompt {
    text: String,
    display: String,
    skill: Option<String>,
    attachments: Vec<String>,
    updates: mpsc::UnboundedSender<TurnUpdate>,
}

#[derive(JsObject)]
pub struct Project {
    pub path: String,
    pub name: String,
    pub display_path: String,
}

#[derive(JsObject)]
pub struct TerminalPermissions {
    pub mode: String,
    #[prop(skip_none)]
    pub review_folder: Option<String>,
}

impl Project {
    fn for_directory(directory: &Path) -> Self {
        let path = directory.to_string_lossy().into_owned();
        Self {
            name: directory
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone()),
            display_path: crate::config::display_path(directory),
            path,
        }
    }
}

#[derive(JsObject)]
pub struct AttachmentFile {
    pub path: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize, JsObject)]
pub struct ContextUsage {
    pub used_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub window_tokens: Option<u64>,
}

struct InferredReply {
    text: String,
    reasoning: Option<String>,
    reported_effort: Option<String>,
    tools: Vec<ToolActivity>,
    context: Option<ContextUsage>,
    usage: Option<TurnUsage>,
}

#[derive(Default, JsObject)]
pub struct TurnResult {
    #[prop(skip_none)]
    pub reply: Option<String>,
    #[prop(skip_none)]
    pub reasoning: Option<String>,
    #[prop(skip_none)]
    pub reported_effort: Option<String>,
    pub tools: Vec<ToolActivity>,
    #[prop(skip_none)]
    pub warning: Option<String>,
    #[prop(skip_none)]
    pub session_id: Option<String>,
    #[prop(skip_none)]
    pub context: Option<ContextUsage>,
    #[prop(skip_none)]
    pub usage: Option<TurnUsage>,
}

enum Request {
    Send {
        settings: Settings,
        prompt: Prompt,
        cancellation: CancellationToken,
        activity: ActivityGuard,
        reply: oneshot::Sender<Result<TurnResult>>,
    },
    List {
        reply: oneshot::Sender<Result<Vec<SessionSummary>>>,
    },
    Open {
        id: Option<String>,
        activity: ActivityGuard,
        reply: oneshot::Sender<Result<OpenedSession>>,
    },
}

/// An interactive conversation tied to its working directory.
#[class]
pub struct Conversation {
    runtime: Option<Runtime>,
    directory: PathBuf,
    requests: mpsc::Sender<Request>,
    approvals: Arc<ApprovalRelay>,
}

#[class]
impl Conversation {
    pub fn new(directory: Option<String>, adding: Option<bool>) -> Result<Self, String> {
        let explicit = directory.is_some();
        let directory = match directory {
            Some(directory) => {
                let directory = PathBuf::from(directory)
                    .canonicalize()
                    .map_err(|err| format!("无法打开项目文件夹。{err}"))?;
                if !directory.is_dir() {
                    return Err("请选择项目文件夹。".into());
                }
                if directory.to_str().is_none() {
                    return Err("项目文件夹路径必须为有效的 UTF-8。".into());
                }
                directory
            }
            None => launch_directory().map_err(|err| format!("无法解析当前工作目录。{err}"))?,
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        if explicit {
            SessionStore::for_workspace(&directory)
                .and_then(|store| store.register_project(adding.unwrap_or(false)))
                .map_err(|err| format!("无法保存项目。{err:#}"))?;
        }
        let (requests, inbox) = mpsc::channel(1);
        let approvals = Arc::new(ApprovalRelay::default());
        runtime.spawn(run_session(directory.clone(), inbox, approvals.clone()));
        Ok(Self {
            runtime: Some(runtime),
            directory,
            requests,
            approvals,
        })
    }

    pub fn project(&self) -> Project {
        Project::for_directory(&self.directory)
    }

    pub fn request_terminal_exit() {
        TERMINAL_EXIT_REQUESTED.store(true, Ordering::Relaxed);
    }

    pub fn terminal_permissions(&self) -> Result<TerminalPermissions, String> {
        let project = terminal_project(&self.directory).map_err(|error| error.to_string())?;
        let (mode, review_folder) = match project {
            TerminalProject::Standalone => (InteractivePermissions::Workspace, None),
            TerminalProject::TrustRequired(path) => (InteractivePermissions::ReadOnly, Some(path)),
            TerminalProject::Trusted(_) => (InteractivePermissions::Ask, None),
            TerminalProject::Untrusted(path) => (InteractivePermissions::Untrusted, Some(path)),
        };
        Ok(TerminalPermissions {
            mode: mode
                .to_possible_value()
                .expect("permission has a name")
                .get_name()
                .to_owned(),
            review_folder: review_folder.map(|path| path.to_string_lossy().into_owned()),
        })
    }

    pub fn trust_terminal_project(&self, directory: String) -> Result<(), String> {
        let trust = || -> Result<()> {
            match terminal_project(&self.directory)? {
                TerminalProject::TrustRequired(path) if path.to_str() == Some(&directory) => {
                    save_project_trust(&path)
                }
                TerminalProject::Trusted(path) if path.to_str() == Some(&directory) => Ok(()),
                _ => anyhow::bail!("目录或信任设置已变化，请重新打开 Yoke。"),
            }
        };
        trust().map_err(|error| format!("保存目录信任失败。{error:#}"))
    }

    pub async fn list_projects(this: Instance<Self>) -> Result<ProjectCatalog, String> {
        let task = this.with(|conversation| {
            let directory = conversation.directory.clone();
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn_blocking(move || {
                SessionStore::for_workspace(&directory)?
                    .project_catalog(launch_directory().ok().as_deref())
            })
        });
        task.await
            .map_err(|err| format!("无法读取项目列表。{err}"))?
            .map_err(|err| format!("无法读取项目列表。{err:#}"))
    }

    pub async fn set_project_archived(
        this: Instance<Self>,
        path: String,
        archived: bool,
    ) -> Result<(), String> {
        let directory = PathBuf::from(path);
        if !directory.is_absolute() {
            return Err("项目文件夹路径必须是绝对路径。".into());
        }
        let task = this.with(|conversation| {
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn_blocking(move || {
                let is_launch = launch_directory()
                    .is_ok_and(|launch| launch.as_os_str() == directory.as_os_str());
                SessionStore::for_workspace(&directory)?.set_project_archived(archived, is_launch)
            })
        });
        task.await
            .map_err(|err| format!("无法更改项目归档状态。{err}"))?
            .map_err(|err| format!("无法更改项目归档状态。{err:#}"))
    }

    pub async fn delete_archived_project(
        this: Instance<Self>,
        path: String,
        expected_chats: u64,
        expected_generation: i64,
    ) -> Result<(), String> {
        let directory = PathBuf::from(path);
        if !directory.is_absolute() {
            return Err("项目文件夹路径必须是绝对路径。".into());
        }
        let task = this.with(|conversation| {
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn_blocking(move || {
                SessionStore::for_workspace(&directory)?
                    .delete_archived_project(expected_chats, expected_generation)
            })
        });
        task.await
            .map_err(|err| format!("无法永久删除项目。{err}"))?
            .map_err(|err| format!("无法永久删除项目。{err:#}"))
    }

    pub async fn list_recent_sessions(this: Instance<Self>) -> Result<Vec<RecentSession>, String> {
        let task = this.with(|conversation| {
            let directory = conversation.directory.clone();
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn_blocking(move || SessionStore::for_workspace(&directory)?.list_recent())
        });
        task.await
            .map_err(|err| format!("无法读取最近会话。{err}"))?
            .map_err(|err| format!("无法读取最近会话。{err:#}"))
    }

    pub async fn select_project_folder(this: Instance<Self>) -> Result<Option<String>, String> {
        let directory = this.with(|conversation| conversation.directory.clone());
        Ok(
            file_picker::select(directory, file_picker::Selection::Project)
                .await?
                .pop(),
        )
    }

    pub async fn open_project_folder(directory: String) -> Result<(), String> {
        file_picker::open_folder(directory).await
    }

    pub async fn open_config_file() -> Result<(), String> {
        let path = config_path().ok_or("找不到用户主目录。")?;
        if !path.is_file() {
            return Err("还没有配置文件。保存模型设置后即可打开。".into());
        }
        nsh_core::element::open_path(path).await
    }

    pub async fn usage_by_day(
        this: Instance<Self>,
        boundaries: Vec<u64>,
    ) -> Result<Vec<UsageDay>, String> {
        let task = this.with(|conversation| {
            let directory = conversation.directory.clone();
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn_blocking(move || {
                SessionStore::for_workspace(&directory)?.usage_by_day(&boundaries)
            })
        });
        task.await
            .map_err(|err| format!("无法读取用量统计。{err}"))?
            .map_err(|err| format!("无法读取用量统计。{err:#}"))
    }

    pub async fn select_attachment_files(
        this: Instance<Self>,
    ) -> Result<Vec<AttachmentFile>, String> {
        let directory = this.with(|conversation| conversation.directory.clone());
        file_picker::select(directory, file_picker::Selection::Attachments)
            .await?
            .into_iter()
            .map(|path| {
                let name = Path::new(&path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or("无法读取所选文件名。")?
                    .to_owned();
                Ok(AttachmentFile { path, name })
            })
            .collect()
    }

    /// The configured model name for the status line. Sending reports configuration errors.
    pub fn configured_model() -> Option<String> {
        load_agent_config(None, env::current_dir().ok()?)
            .ok()
            .map(|config| config.model)
    }

    pub fn model_catalog() -> Result<ModelCatalog, String> {
        load_model_catalog().map_err(|err| format!("{err:#}"))
    }

    pub fn provider_settings() -> Result<ProviderSettings, String> {
        load_provider_settings().map_err(|err| format!("{err:#}"))
    }

    pub fn save_provider(
        name: String,
        base_url: String,
        model: String,
        models: Vec<String>,
        api_key: Option<String>,
        create: bool,
        make_default: Option<bool>,
    ) -> Result<ProviderSettings, String> {
        save_provider(
            &name,
            &base_url,
            &model,
            &models,
            api_key.as_deref(),
            create,
            make_default.unwrap_or(false),
        )
        .map_err(|err| format!("{err:#}"))
    }

    pub fn save_default_model(provider: String, model: String) -> Result<ProviderSettings, String> {
        save_default_model(&provider, &model).map_err(|err| format!("{err:#}"))
    }

    pub async fn fetch_provider_models(
        this: Instance<Self>,
        base_url: String,
        api_key: Option<String>,
        saved_provider: Option<String>,
    ) -> Result<Vec<String>, String> {
        let task = this.with(|conversation| {
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn(async move {
                let (endpoint, key) = load_draft_model_listing_config(
                    &base_url,
                    api_key.as_deref(),
                    saved_provider.as_deref(),
                )
                .map_err(|error| format!("{error:#}"))?;
                model_cache::fetch_ids(&endpoint, &key).await
            })
        });
        task.await.map_err(|_| "无法获取模型列表。".to_owned())?
    }

    pub async fn fetch_models(
        this: Instance<Self>,
        provider: Option<String>,
        refresh: Option<bool>,
    ) -> Result<ModelDiscovery, String> {
        let task = this.with(|conversation| {
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn(model_cache::fetch(provider, refresh.unwrap_or(false)))
        });
        task.await.map_err(|_| "无法获取模型列表。".into())
    }

    pub fn working_directory() -> String {
        env::current_dir()
            .map(|cwd| crate::config::display_path(&cwd))
            .unwrap_or_default()
    }

    pub fn prompt_history() -> Result<Vec<String>, String> {
        prompt_history::load().map_err(|error| format!("无法读取输入历史。{error:#}"))
    }

    pub fn remember_prompt(prompt: String) -> Result<Vec<String>, String> {
        prompt_history::remember(prompt).map_err(|error| format!("无法保存输入历史。{error:#}"))
    }

    pub fn list_skills() -> Result<Vec<SkillSummary>, String> {
        env::current_dir()
            .map(|cwd| skills::list(&cwd))
            .map_err(|err| format!("{err:#}"))
    }

    pub fn resolve_approval(&self, id: String, approved: bool, for_prefix: Option<bool>) -> bool {
        let decision = match (approved, for_prefix.unwrap_or(false)) {
            (true, false) => ApprovalDecision::ApproveOnce,
            (true, true) => ApprovalDecision::ApprovePrefix,
            (false, false) => ApprovalDecision::Deny,
            (false, true) => return false,
        };
        self.approvals.resolve(&id, decision)
    }

    pub fn interrupt(&self) -> bool {
        self.approvals.interrupt()
    }

    pub async fn list_sessions(this: Instance<Self>) -> Result<Vec<SessionSummary>, String> {
        let requests = this.with(|conversation| conversation.requests.clone());
        let (reply, result) = oneshot::channel();
        requests
            .send(Request::List { reply })
            .await
            .map_err(|_| "会话已结束。")?;
        result
            .await
            .map_err(|_| "会话已结束。")?
            .map_err(|err| format!("无法读取会话列表。{err:#}"))
    }

    pub async fn open_session(
        this: Instance<Self>,
        id: Option<String>,
    ) -> Result<OpenedSession, String> {
        let (requests, activity) = this.with(|conversation| {
            (
                conversation.requests.clone(),
                conversation.approvals.begin_switch(),
            )
        });
        let (reply, result) = oneshot::channel();
        requests
            .send(Request::Open {
                id,
                activity: activity?,
                reply,
            })
            .await
            .map_err(|_| "会话已结束。")?;
        result
            .await
            .map_err(|_| "会话已结束。")?
            .map_err(|err| format!("无法打开会话。{err:#}"))
    }

    pub async fn send(
        this: Instance<Self>,
        prompt: String,
        model: String,
        permissions: String,
        on_approval: Callback<ApprovalPrompt>,
        skill: Option<String>,
        display_prompt: Option<String>,
        provider: Option<String>,
        reasoning: Option<String>,
        attachments: Option<Vec<String>>,
        on_reasoning: Option<Callback<String>>,
        on_tool: Option<Callback<ToolActivity>>,
    ) -> Result<TurnResult, String> {
        if prompt.trim().is_empty() {
            return Err("请输入消息。".into());
        }
        let reasoning = match reasoning.as_deref() {
            None => None,
            Some("low") => Some(ReasoningEffort::Low),
            Some("medium") => Some(ReasoningEffort::Medium),
            Some("high") => Some(ReasoningEffort::High),
            _ => return Err("推理深度必须为低、中或高。".into()),
        };
        let settings = Settings {
            model: (!model.is_empty()).then_some(model),
            provider,
            permissions: InteractivePermissions::from_str(&permissions, false)?,
            reasoning,
            config_revision: config_revision(),
        };
        let (updates, mut turn_events) = mpsc::unbounded_channel();
        let prompt = Prompt {
            display: display_prompt.unwrap_or_else(|| prompt.clone()),
            text: prompt,
            skill,
            attachments: attachments.unwrap_or_default(),
            updates,
        };
        let (requests, approvals) = this.with(|conversation| {
            (
                conversation.requests.clone(),
                conversation.approvals.clone(),
            )
        });
        let cancellation = CancellationToken::new();
        let (activity, mut events) = approvals.begin_turn(cancellation.clone())?;
        let (reply, mut result) = oneshot::channel();
        requests
            .send(Request::Send {
                settings,
                prompt,
                cancellation: cancellation.clone(),
                activity,
                reply,
            })
            .await
            .map_err(|_| "会话已结束。")?;
        loop {
            tokio::select! {
                biased;
                result = &mut result => {
                    return result
                        .map_err(|_| "会话已结束。")?
                        .map_err(|err| format!("{err:#}"));
                }
                Some(prompt) = events.recv() => if !cancellation.is_cancelled() {
                    on_approval.post(prompt);
                },
                Some(update) = turn_events.recv() => if !cancellation.is_cancelled() {
                    match update {
                        TurnUpdate::Reasoning(text) => {
                            if let Some(callback) = &on_reasoning {
                                callback.post(text);
                            }
                        }
                        TurnUpdate::Tool(tool) => {
                            if let Some(callback) = &on_tool {
                                callback.post(tool);
                            }
                        }
                    }
                },
            }
        }
    }
}

impl Drop for Conversation {
    fn drop(&mut self) {
        self.approvals.interrupt();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

struct ActiveAgent {
    settings: Settings,
    id: String,
    agent: Agent,
}

#[derive(Default)]
struct Session {
    agent: Option<ActiveAgent>,
    // Within one process a replacement agent receives the expanded skill prompts.
    history: Vec<(String, String)>,
    transcript: Transcript,
}

impl Session {
    fn restore(transcript: Transcript) -> Self {
        let history = transcript
            .messages
            .iter()
            .filter_map(|exchange| {
                let reply = exchange.reply.as_ref()?;
                Some((exchange.prompt.clone(), reply.clone()))
            })
            .flat_map(|(prompt, reply)| [("user".into(), prompt), ("assistant".into(), reply)])
            .collect();
        Self {
            agent: None,
            history,
            transcript,
        }
    }

    async fn infer(
        &mut self,
        prompt: &str,
        user_request: &str,
        attachments: Vec<Attachment>,
        settings: Settings,
        cwd: &Path,
        approvals: &Arc<ApprovalRelay>,
        cancellation: &CancellationToken,
        updates: &mut TurnObserver<'_>,
    ) -> Result<Option<InferredReply>> {
        if self
            .agent
            .as_ref()
            .is_some_and(|active| active.settings != settings)
        {
            self.agent = None;
        }
        let active = match &mut self.agent {
            Some(active) => active,
            slot @ None => {
                static NEXT_AGENT: AtomicU64 = AtomicU64::new(1);
                let id = format!(
                    "yoke-{}-{}",
                    std::process::id(),
                    NEXT_AGENT.fetch_add(1, Ordering::Relaxed),
                );
                let model = settings.model.clone();
                let config = match settings.provider.as_deref() {
                    Some("") => load_top_level_config(model, cwd.to_owned())?,
                    _ => load_provider_config(settings.provider.clone(), model, cwd.to_owned())?.0,
                };
                let agent = tokio::select! {
                    biased;
                    _ = cancellation.cancelled() => return Ok(None),
                    agent = Agent::start_interactive(
                        config, settings.permissions, settings.reasoning, &id, approvals.clone(),
                    ) => {
                        agent.context("start yoke agent")?
                    }
                };
                slot.insert(ActiveAgent {
                    settings,
                    id,
                    agent,
                })
            }
        };
        approvals.set_agent(&active.id);
        let outcome = Box::pin(active.agent.conversation_turn(
            prompt,
            user_request,
            &self.history,
            attachments,
            cancellation.clone(),
            updates,
        ))
        .await;
        Ok(outcome?.map(|outcome| InferredReply {
            text: outcome.reply,
            reasoning: outcome.reasoning,
            reported_effort: outcome.reported_effort,
            tools: outcome.tools,
            usage: outcome.usage.map(TurnUsage::from),
            context: outcome.context_tokens.map(|used_tokens| ContextUsage {
                used_tokens,
                window_tokens: outcome.context_window,
            }),
        }))
    }

    async fn send(
        &mut self,
        prompt: Prompt,
        settings: Settings,
        cwd: &Path,
        approvals: &Arc<ApprovalRelay>,
        cancellation: CancellationToken,
    ) -> Result<TurnResult> {
        let mut partial_reasoning = String::new();
        let mut partial_tools = Vec::<ToolActivity>::new();
        let outcome = async {
            let expanded = match &prompt.skill {
                Some(name) => skills::prompt_for(cwd, name, &prompt.text),
                None => Ok(prompt.text.clone()),
            };
            if cancellation.is_cancelled() {
                return Ok(None);
            }
            let mut expanded = expanded?;
            SessionStore::for_workspace(cwd)?.prepare_to_send(&mut self.transcript)?;
            let Some(files) = attachments::load(prompt.attachments, &cancellation).await? else {
                return Ok(None);
            };
            let filenames = files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>()
                .join("、");
            let mut observe = |update| {
                match &update {
                    TurnUpdate::Reasoning(text) => partial_reasoning.push_str(text),
                    TurnUpdate::Tool(tool) => {
                        if let Some(current) = partial_tools.get_mut(tool.index as usize) {
                            *current = tool.clone();
                        } else {
                            partial_tools.push(tool.clone());
                        }
                    }
                }
                let _ = prompt.updates.send(update);
            };
            let reply = Box::pin(self.infer(
                &expanded,
                &prompt.text,
                files,
                settings,
                cwd,
                approvals,
                &cancellation,
                &mut observe,
            ))
            .await?;
            if !filenames.is_empty() {
                expanded.push_str("\n\n附件：");
                expanded.push_str(&filenames);
            }
            Ok(reply.map(|reply| (expanded, reply)))
        }
        .await;
        approvals.finish_turn();
        let (expanded, inferred) = match outcome {
            Ok(Some(exchange)) if !cancellation.is_cancelled() => exchange,
            Err(error) if !cancellation.is_cancelled() => return Err(error),
            _ => {
                self.agent = None;
                let reasoning = (!partial_reasoning.is_empty()).then_some(partial_reasoning);
                let (session_id, warning) = self.record_exchange(
                    cwd,
                    Exchange {
                        prompt: prompt.display,
                        reply: None,
                        reasoning: reasoning.clone(),
                        tools: partial_tools.clone(),
                        context: None,
                        usage: None,
                        completed_at_ms: None,
                    },
                );
                return Ok(TurnResult {
                    reasoning,
                    tools: partial_tools,
                    session_id,
                    warning,
                    ..TurnResult::default()
                });
            }
        };

        let InferredReply {
            text: reply,
            reasoning,
            reported_effort,
            tools,
            context,
            usage,
        } = inferred;
        self.history.push(("user".into(), expanded));
        self.history.push(("assistant".into(), reply.clone()));
        let (session_id, warning) = self.record_exchange(
            cwd,
            Exchange {
                prompt: prompt.display,
                reply: Some(reply.clone()),
                reasoning: reasoning.clone(),
                tools: tools.clone(),
                context,
                usage,
                completed_at_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .and_then(|duration| u64::try_from(duration.as_millis()).ok()),
            },
        );
        Ok(TurnResult {
            reply: Some(reply),
            reasoning,
            reported_effort,
            tools,
            warning,
            session_id,
            context,
            usage,
        })
    }

    fn record_exchange(
        &mut self,
        cwd: &Path,
        exchange: Exchange,
    ) -> (Option<String>, Option<String>) {
        self.transcript.messages.push(exchange);
        match SessionStore::for_workspace(cwd).and_then(|store| store.save(&mut self.transcript)) {
            Ok(id) => (Some(id), None),
            Err(error) => (None, Some(format!("无法保存会话。{error:#}"))),
        }
    }
}

async fn run_session(
    cwd: PathBuf,
    mut inbox: mpsc::Receiver<Request>,
    approvals: Arc<ApprovalRelay>,
) {
    let mut session = Session::default();
    while let Some(request) = inbox.recv().await {
        match request {
            Request::Send {
                settings,
                prompt,
                cancellation,
                activity,
                reply,
            } => {
                let result =
                    Box::pin(session.send(prompt, settings, &cwd, &approvals, cancellation)).await;
                drop(activity);
                let _ = reply.send(result);
            }
            Request::List { reply } => {
                let result = SessionStore::for_workspace(&cwd).and_then(|store| store.list());
                let _ = reply.send(result);
            }
            Request::Open {
                id,
                activity,
                reply,
            } => {
                let result = match id {
                    Some(id) => SessionStore::for_workspace(&cwd).and_then(|store| store.load(&id)),
                    None => Ok(Transcript::default()),
                }
                .map(|transcript| {
                    session = Session::restore(transcript);
                    OpenedSession {
                        messages: session.transcript.messages.clone(),
                    }
                });
                drop(activity);
                let _ = reply.send(result);
            }
        }
    }
}
