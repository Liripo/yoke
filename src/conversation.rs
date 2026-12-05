pub(crate) mod approvals;
mod attachments;
mod file_picker;
mod git;
pub(crate) mod model_cache;
mod pasted_images;
mod prompt_history;
mod sessions;
pub(crate) mod turn_input;
mod usage;
mod workspace_files;

use std::{
    env, fs,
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
use rig_core::completion::Message;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

pub use crate::agent::ContextUsage;
use crate::agent::{
    Agent, AgentModel, Attachment, ContextHistory, ContextTurn, ModelReasoning, ToolActivity,
    ToolStage, TraceItem, TraceKind, TurnMetrics, TurnObserver, TurnUpdate,
};
use crate::config::{
    ModelCatalog, ProviderSettings, TerminalProject, config_path, config_revision,
    load_agent_config, load_draft_model_listing_config, load_model_catalog, load_provider_config,
    load_provider_settings, load_top_level_config, remove_provider, save_default_model,
    save_project_trust, save_provider, terminal_project,
};
use crate::permissions::InteractivePermissions;
use crate::skills::{self, SkillSummary};

use approvals::{ActivityGuard, ApprovalDecision, ApprovalPrompt, ApprovalRelay};
use git::{GitDiff, GitStatus};
use model_cache::ModelDiscovery;
use sessions::{
    Exchange, OpenedSession, ProjectCatalog, RecentSession, SavedContext, SessionStore,
    SessionSummary, Transcript,
};
use turn_input::{FollowUp, TurnInput};
use usage::{TurnUsage, UsageDay};
use workspace_files::{WorkspaceFileList, WorkspaceFilePreview};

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
    reasoning: Option<String>,
    config_revision: u64,
}

struct Prompt {
    text: String,
    display: String,
    skill: Option<String>,
    attachments: Vec<String>,
    updates: mpsc::UnboundedSender<TurnUpdate>,
    input: Arc<TurnInput>,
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

struct InferredReply {
    text: String,
    reasoning: Option<String>,
    reported_effort: Option<String>,
    tools: Vec<ToolActivity>,
    context: Option<ContextUsage>,
    usage: Option<TurnUsage>,
    metrics: Option<TurnMetrics>,
    follow_ups: Vec<String>,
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
    pub trace: Vec<TraceItem>,
    #[prop(skip_none)]
    pub warning: Option<String>,
    #[prop(skip_none)]
    pub session_id: Option<String>,
    #[prop(skip_none)]
    pub context: Option<ContextUsage>,
    #[prop(skip_none)]
    pub usage: Option<TurnUsage>,
    /// Metrics recorded for this completed turn's model and tool calls.
    #[prop(skip_none)]
    pub metrics: Option<TurnMetrics>,
    /// The wall-clock completion time as Unix milliseconds.
    #[prop(skip_none)]
    pub completed_at_ms: Option<u64>,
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
    Compact {
        settings: Settings,
        cancellation: CancellationToken,
        activity: ActivityGuard,
        reply: oneshot::Sender<Result<Option<ContextUsage>>>,
    },
}

/// An interactive conversation tied to its working directory.
#[class]
pub struct Conversation {
    runtime: Option<Runtime>,
    directory: PathBuf,
    independent: bool,
    workspace_directory: Result<Arc<cap_std::fs::Dir>, String>,
    requests: mpsc::Sender<Request>,
    approvals: Arc<ApprovalRelay>,
    pasted_images: Arc<pasted_images::PastedImages>,
}

/// Start or resume a chat in an app-managed directory outside the project list.
#[derive(JsObject)]
pub struct IndependentChatOptions {
    /// The saved independent chat to reopen, if any.
    #[prop(skip_none)]
    pub session_id: Option<String>,
}

#[class]
impl Conversation {
    /// Start a project conversation, a launch-directory conversation, or an independent chat.
    pub fn new(
        directory: Option<String>,
        adding: Option<bool>,
        chat: Option<IndependentChatOptions>,
    ) -> Result<Self, String> {
        let explicit = directory.is_some();
        let independent = chat.is_some();
        if explicit && independent {
            return Err("独立聊天不能关联项目目录。".into());
        }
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
            None => match chat {
                Some(chat) => SessionStore::independent_directory(chat.session_id.as_deref())
                    .map_err(|err| format!("无法准备独立聊天。{err:#}"))?,
                None => launch_directory().map_err(|err| format!("无法解析当前工作目录。{err}"))?,
            },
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
        runtime.spawn(run_session(
            directory.clone(),
            independent,
            inbox,
            approvals.clone(),
        ));
        let workspace_directory = if independent {
            Err("此聊天未关联项目。".into())
        } else {
            workspace_files::open_root(&directory)
                .map(Arc::new)
                .map_err(|error| format!("无法浏览项目目录。{error}"))
        };
        Ok(Self {
            runtime: Some(runtime),
            directory,
            independent,
            workspace_directory,
            requests,
            approvals,
            pasted_images: pasted_images::shared(),
        })
    }

    /// Return the project that owns this conversation.
    pub fn project(&self) -> Project {
        Project::for_directory(&self.directory)
    }

    /// List the immediate children of a workspace-relative directory, or the workspace root.
    pub async fn workspace_files(
        this: Instance<Self>,
        path: Option<String>,
    ) -> Result<WorkspaceFileList, String> {
        let task = this.with(|conversation| {
            let directory = conversation.files_directory()?;
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            Ok::<_, String>(runtime.spawn_blocking(move || {
                workspace_files::list(&directory, path.as_deref().unwrap_or_default())
            }))
        })?;
        task.await
            .map_err(|error| format!("无法读取文件列表。{error}"))?
            .map_err(|error| format!("无法读取文件列表。{error}"))
    }

    /// Read a bounded text preview of a workspace-relative regular file.
    pub async fn workspace_file_preview(
        this: Instance<Self>,
        path: String,
    ) -> Result<WorkspaceFilePreview, String> {
        let task = this.with(|conversation| {
            let directory = conversation.files_directory()?;
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            Ok::<_, String>(
                runtime.spawn_blocking(move || workspace_files::preview(&directory, &path)),
            )
        })?;
        task.await
            .map_err(|error| format!("无法预览文件。{error}"))?
            .map_err(|error| format!("无法预览文件。{error}"))
    }

    /// Read the project's current Git branch and local changes, if it is in a repository.
    pub async fn git_status(this: Instance<Self>) -> Result<Option<GitStatus>, String> {
        let task = this.with(|conversation| {
            let directory = conversation.directory.clone();
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn_blocking(move || git::status(&directory))
        });
        task.await
            .map_err(|err| format!("无法读取 Git 状态。{err}"))?
            .map_err(|err| format!("无法读取 Git 状态。{err:#}"))
    }

    /// Read the unified diff of a repository-relative path in the selected Git change group.
    pub async fn git_diff(
        this: Instance<Self>,
        path: String,
        group: String,
    ) -> Result<GitDiff, String> {
        let task = this.with(|conversation| {
            let directory = conversation.directory.clone();
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn_blocking(move || git::diff(&directory, &path, &group))
        });
        task.await
            .map_err(|err| format!("无法读取文件变更。{err}"))?
            .map_err(|err| format!("无法读取文件变更。{err:#}"))
    }

    /// Ask the packaged terminal frontend to exit its event loop.
    pub fn request_terminal_exit() {
        TERMINAL_EXIT_REQUESTED.store(true, Ordering::Relaxed);
    }

    /// Resolve initial terminal permissions and identify any folder that needs a trust decision.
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

    /// Save trust for the pending project if its directory still matches the request.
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

    /// Load the project catalog, including archived projects.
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

    /// Archive or restore a project at an absolute path.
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

    /// Permanently remove an archived project only if the reviewed chat count and generation still match.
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

    /// List recent saved conversations across projects.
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

    /// Open a native folder picker, starting in the conversation directory.
    pub async fn select_project_folder(this: Instance<Self>) -> Result<Option<String>, String> {
        let directory = this.with(|conversation| {
            if conversation.independent {
                launch_directory().unwrap_or_else(|_| conversation.picker_directory())
            } else {
                conversation.picker_directory()
            }
        });
        Ok(
            file_picker::select(directory, file_picker::Selection::Project)
                .await?
                .pop(),
        )
    }

    /// Show the project directory in the system file manager.
    pub async fn open_project_folder(directory: String) -> Result<(), String> {
        file_picker::open_folder(directory).await
    }

    /// Open the existing user configuration in the system's default app.
    pub async fn open_config_file() -> Result<(), String> {
        let path = config_path().ok_or("找不到用户主目录。")?;
        if !path.is_file() {
            return Err("还没有配置文件。保存模型设置后即可打开。".into());
        }
        nsh_core::element::open_path(path).await
    }

    /// Group saved token usage into the day intervals defined by the caller's timestamps.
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

    /// Open the native file picker and return the selected attachment paths and names.
    pub async fn select_attachment_files(
        this: Instance<Self>,
    ) -> Result<Vec<AttachmentFile>, String> {
        let directory = this.with(|conversation| conversation.picker_directory());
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

    /// Copy an image from the local system clipboard into temporary attachment storage.
    /// Returns null for non-image clipboards and remote SSH terminals.
    pub async fn paste_clipboard_image(
        this: Instance<Self>,
    ) -> Result<Option<AttachmentFile>, String> {
        let task = this.with(|conversation| {
            let images = conversation.pasted_images.clone();
            conversation
                .runtime
                .as_ref()
                .expect("live conversation")
                .spawn(async move {
                    let (send, receive) = oneshot::channel();
                    tokio::task::spawn_blocking(move || {
                        let result = images
                            .read_clipboard()
                            .map_err(|error| format!("无法读取剪贴板图片。{error:#}"));
                        // A delayed clipboard owner can outlive the deadline. Never retain
                        // a newly cached image after its caller has stopped waiting.
                        if let Err(Ok(Some(image))) = send.send(result) {
                            let _ = images.discard(vec![image.path]);
                        }
                    });
                    tokio::time::timeout(std::time::Duration::from_secs(5), receive)
                        .await
                        .map_err(|_| "读取剪贴板图片超时，请稍后重试。".to_owned())?
                        .map_err(|_| "无法读取剪贴板图片。读取任务意外结束。".to_owned())?
                })
        });
        task.await
            .map_err(|error| format!("无法读取剪贴板图片。{error}"))?
    }

    /// Normalize pasted PNG, JPEG, GIF, WebP or BMP bytes into a temporary PNG attachment.
    pub async fn import_pasted_image(
        this: Instance<Self>,
        bytes: Vec<u8>,
    ) -> Result<AttachmentFile, String> {
        let task = this.with(|conversation| {
            let images = conversation.pasted_images.clone();
            conversation
                .runtime
                .as_ref()
                .expect("live conversation")
                .spawn_blocking(move || images.import_encoded(bytes))
        });
        task.await
            .map_err(|error| format!("无法粘贴图片。{error}"))?
            .map_err(|error| format!("无法粘贴图片。{error:#}"))
    }

    /// Copy images from an entire paste of absolute image paths or file URLs.
    /// Returns an empty list for ordinary text; source files are never removed.
    pub async fn import_pasted_image_paths(
        this: Instance<Self>,
        text: String,
    ) -> Result<Vec<AttachmentFile>, String> {
        let task = this.with(|conversation| {
            let images = conversation.pasted_images.clone();
            conversation
                .runtime
                .as_ref()
                .expect("live conversation")
                .spawn_blocking(move || images.import_paths(&text))
        });
        task.await
            .map_err(|error| format!("无法粘贴图片。{error}"))?
            .map_err(|error| format!("无法粘贴图片。{error:#}"))
    }

    /// Discard only temporary pasted images created by this app; other paths are ignored.
    pub async fn discard_pasted_images(
        this: Instance<Self>,
        paths: Vec<String>,
    ) -> Result<(), String> {
        let task = this.with(|conversation| {
            let images = conversation.pasted_images.clone();
            conversation
                .runtime
                .as_ref()
                .expect("live conversation")
                .spawn_blocking(move || images.discard(paths))
        });
        task.await
            .map_err(|error| format!("无法清理粘贴图片。{error}"))?
            .map_err(|error| format!("无法清理粘贴图片。{error:#}"))
    }

    /// The configured model name for the status line. Sending reports configuration errors.
    pub fn configured_model() -> Option<String> {
        load_agent_config(None, env::current_dir().ok()?)
            .ok()
            .map(|config| config.model)
    }

    /// Load locally known model choices and keep the currently selected model available.
    pub fn model_catalog() -> Result<ModelCatalog, String> {
        let mut catalog = load_model_catalog().map_err(|err| format!("{err:#}"))?;
        catalog.models.retain(|option| {
            catalog.current.as_ref() == Some(option)
                || !model_cache::is_specialized_model(&option.model)
        });
        Ok(catalog)
    }

    /// Return the reasoning overrides and documented default for a model on this route.
    pub fn model_reasoning(model: String, provider: Option<String>) -> ModelReasoning {
        if model.is_empty() {
            return ModelReasoning::default();
        }
        let route = crate::config::load_model_listing_config(provider.clone())
            .map(|(route, _)| (route.api, route.base_url, route.api_key))
            .or_else(|_| {
                crate::config::model_route(provider.as_deref())
                    .map(|(api, url)| (api, url, String::new()))
            });
        route
            .and_then(|(api, url, key)| AgentModel::for_endpoint(api, url, key, model, None, None))
            .map(|model| model.reasoning_options())
            .unwrap_or_default()
    }

    /// Load the provider settings exposed to the settings screen.
    pub fn provider_settings() -> Result<ProviderSettings, String> {
        load_provider_settings().map_err(|err| format!("{err:#}"))
    }

    /// Create or update a provider, optionally selecting it as the default.
    pub fn save_provider(
        name: String,
        base_url: String,
        model: String,
        models: Vec<String>,
        api_key: Option<String>,
        create: bool,
        make_default: Option<bool>,
        api: Option<String>,
    ) -> Result<ProviderSettings, String> {
        let api = api
            .as_deref()
            .map(str::parse)
            .transpose()
            .map_err(|error: anyhow::Error| error.to_string())?;
        save_provider(
            &name,
            &base_url,
            &model,
            &models,
            api_key.as_deref(),
            create,
            make_default.unwrap_or(false),
            api,
        )
        .map_err(|err| format!("{err:#}"))
    }

    /// Remove a saved provider and clear the default provider selection if it points to it.
    pub fn remove_provider(name: String) -> Result<ProviderSettings, String> {
        remove_provider(&name).map_err(|err| format!("{err:#}"))
    }

    /// Set the default model and its provider for future conversations.
    pub fn save_default_model(provider: String, model: String) -> Result<ProviderSettings, String> {
        save_default_model(&provider, &model).map_err(|err| format!("{err:#}"))
    }

    /// List available model IDs using the endpoint and credentials from the provider settings form.
    pub async fn fetch_provider_models(
        this: Instance<Self>,
        base_url: String,
        api_key: Option<String>,
        saved_provider: Option<String>,
        api: Option<String>,
    ) -> Result<Vec<String>, String> {
        let api = api
            .as_deref()
            .map(str::parse)
            .transpose()
            .map_err(|error: anyhow::Error| error.to_string())?
            .unwrap_or_default();
        let task = this.with(|conversation| {
            let runtime = conversation.runtime.as_ref().expect("live conversation");
            runtime.spawn(async move {
                let (endpoint, key) = load_draft_model_listing_config(
                    &base_url,
                    api_key.as_deref(),
                    saved_provider.as_deref(),
                )
                .map_err(|error| format!("{error:#}"))?;
                model_cache::fetch_ids(&endpoint, &key, api).await
            })
        });
        task.await.map_err(|_| "无法获取模型列表。".to_owned())?
    }

    /// Discover models for the requested provider scope, optionally bypassing the cache.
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

    /// Return the current process directory formatted for terminal display.
    pub fn working_directory() -> String {
        env::current_dir()
            .map(|cwd| crate::config::display_path(&cwd))
            .unwrap_or_default()
    }

    /// Load recent prompts from the shared input history, oldest first.
    pub fn prompt_history() -> Result<Vec<String>, String> {
        prompt_history::load().map_err(|error| format!("无法读取输入历史。{error:#}"))
    }

    /// Record a submitted prompt and return the updated input history.
    pub fn remember_prompt(prompt: String) -> Result<Vec<String>, String> {
        prompt_history::remember(prompt).map_err(|error| format!("无法保存输入历史。{error:#}"))
    }

    /// List the skills visible from this conversation's project.
    pub fn list_skills(&self) -> Result<Vec<SkillSummary>, String> {
        skills::list(&self.directory).map_err(|err| format!("无法读取技能。{err:#}"))
    }

    /// Persist the enabled state of the skill at the supplied catalog path.
    pub fn set_skill_enabled(&self, path: String, enabled: bool) -> Result<(), String> {
        skills::set_enabled(&self.directory, &path, enabled)
            .map_err(|err| format!("无法保存技能状态。{err:#}"))
    }

    /// Answer a pending tool approval, optionally allowing the proposed command prefix.
    pub fn resolve_approval(&self, id: String, approved: bool, for_prefix: Option<bool>) -> bool {
        let decision = match (approved, for_prefix.unwrap_or(false)) {
            (true, false) => ApprovalDecision::ApproveOnce,
            (true, true) => ApprovalDecision::ApprovePrefix,
            (false, false) => ApprovalDecision::Deny,
            (false, true) => return false,
        };
        self.approvals.resolve(&id, decision)
    }

    /// Cancel the active turn and report whether there was a turn to cancel.
    pub fn interrupt(&self) -> bool {
        self.approvals.interrupt()
    }

    /// Submit a follow-up to the active turn with its current model and permissions.
    pub fn steer(
        &self,
        text: String,
        skill: Option<String>,
        display: Option<String>,
    ) -> Result<bool, String> {
        if text.trim().is_empty() {
            return Err("请输入消息。".into());
        }
        let expanded = skills::expand_prompt(&self.directory, skill.as_deref(), &text)
            .map_err(|err| format!("{err:#}"))?;
        Ok(self.approvals.steer(FollowUp {
            text: expanded,
            display: display.unwrap_or(text),
        }))
    }

    /// List saved conversations for the current project.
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

    /// Restore a saved conversation by ID or start a new one when no ID is supplied.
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

    /// Summarize older completed turns and return the new estimated context, if any was compacted.
    pub async fn compact(
        this: Instance<Self>,
        model: String,
        permissions: String,
        provider: Option<String>,
        reasoning: Option<String>,
    ) -> Result<Option<ContextUsage>, String> {
        let settings = Settings {
            model: (!model.is_empty()).then_some(model),
            provider,
            permissions: InteractivePermissions::from_str(&permissions, false)?,
            reasoning,
            config_revision: config_revision(),
        };
        let (requests, approvals) = this.with(|conversation| {
            (
                conversation.requests.clone(),
                conversation.approvals.clone(),
            )
        });
        let cancellation = CancellationToken::new();
        let (activity, _events) =
            approvals.begin_turn(cancellation.clone(), Arc::new(TurnInput::default()))?;
        let (reply, result) = oneshot::channel();
        requests
            .send(Request::Compact {
                settings,
                cancellation,
                activity,
                reply,
            })
            .await
            .map_err(|_| "会话已结束。")?;
        result
            .await
            .map_err(|_| "会话已结束。")?
            .map_err(|error| format!("{error:#}"))
    }

    /// Run a conversation turn and deliver approval requests and progress to the supplied callbacks.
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
        on_trace: Option<Callback<TraceItem>>,
    ) -> Result<TurnResult, String> {
        let attachments = attachments.unwrap_or_default();
        if prompt.trim().is_empty() && attachments.is_empty() {
            return Err("请输入消息或添加图片。".into());
        }
        let prompt = if prompt.trim().is_empty() {
            "请查看附图。".to_owned()
        } else {
            prompt
        };
        let settings = Settings {
            model: (!model.is_empty()).then_some(model),
            provider,
            permissions: InteractivePermissions::from_str(&permissions, false)?,
            reasoning,
            config_revision: config_revision(),
        };
        let (updates, mut turn_events) = mpsc::unbounded_channel();
        let input = Arc::new(TurnInput::default());
        let prompt = Prompt {
            display: display_prompt.unwrap_or_else(|| prompt.clone()),
            text: prompt,
            skill,
            attachments,
            updates,
            input: input.clone(),
        };
        let (requests, approvals) = this.with(|conversation| {
            (
                conversation.requests.clone(),
                conversation.approvals.clone(),
            )
        });
        let cancellation = CancellationToken::new();
        let (activity, mut events) = approvals.begin_turn(cancellation.clone(), input)?;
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
                        TurnUpdate::Trace(item) => {
                            if let Some(callback) = &on_trace {
                                callback.post(item);
                            }
                        }
                    }
                },
            }
        }
    }
}

impl Conversation {
    fn files_directory(&self) -> Result<Arc<cap_std::fs::Dir>, String> {
        if self.independent {
            workspace_files::open_independent_root(&self.directory)
                .map(Arc::new)
                .map_err(|error| format!("无法浏览聊天目录。{error}"))
        } else {
            self.workspace_directory.clone()
        }
    }

    fn picker_directory(&self) -> PathBuf {
        if self.directory.is_dir() {
            self.directory.clone()
        } else {
            launch_directory().unwrap_or_else(|_| self.directory.clone())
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
    // A replacement agent starts with completed turns and any saved context summary.
    history: Vec<ContextTurn>,
    transcript: Transcript,
}

impl Session {
    fn restore(transcript: Transcript) -> Self {
        let mut history = Vec::new();
        for exchange in &transcript.messages {
            let Some(reply) = &exchange.reply else {
                continue;
            };
            history.push(history_turn(
                &exchange.prompt,
                exchange
                    .trace
                    .iter()
                    .filter(|event| event.kind == TraceKind::User)
                    .map(|event| event.text.as_str()),
                reply,
            ));
        }
        Self {
            agent: None,
            history,
            transcript,
        }
    }

    async fn active_agent(
        &mut self,
        settings: Settings,
        cwd: &Path,
        approvals: &Arc<ApprovalRelay>,
    ) -> Result<&mut ActiveAgent> {
        if self
            .agent
            .as_ref()
            .is_some_and(|active| active.settings != settings)
        {
            self.agent = None;
        }
        Ok(match &mut self.agent {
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
                let provider_session_key = self.transcript.provider_session_key();
                let mut agent = Agent::start_interactive(
                    config,
                    settings.permissions,
                    settings.reasoning.as_deref(),
                    &id,
                    provider_session_key,
                    approvals.clone(),
                )
                .await
                .context("start yoke agent")?;
                let checkpoint = self
                    .transcript
                    .context
                    .as_ref()
                    .map(|saved| saved.checkpoint.clone());
                agent.history = ContextHistory::restore(&self.history, checkpoint);
                slot.insert(ActiveAgent {
                    settings,
                    id,
                    agent,
                })
            }
        })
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
        input: &TurnInput,
    ) -> Result<Option<InferredReply>> {
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let active = self.active_agent(settings, cwd, approvals).await?;
        approvals.set_agent(&active.id);
        let outcome = Box::pin(active.agent.conversation_turn(
            prompt,
            user_request,
            attachments,
            cancellation.clone(),
            updates,
            input,
        ))
        .await;
        Ok(outcome?.map(|outcome| InferredReply {
            text: outcome.reply,
            reasoning: outcome.reasoning,
            reported_effort: outcome.reported_effort,
            tools: outcome.tools,
            follow_ups: outcome.follow_ups,
            usage: outcome.usage.map(TurnUsage::from),
            metrics: outcome.metrics,
            context: outcome.context,
        }))
    }

    async fn send(
        &mut self,
        prompt: Prompt,
        settings: Settings,
        cwd: &Path,
        independent: bool,
        approvals: &Arc<ApprovalRelay>,
        cancellation: CancellationToken,
    ) -> Result<TurnResult> {
        if independent {
            match fs::create_dir(cwd) {
                Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                    return Err(error).context("无法创建独立聊天目录。");
                }
                _ => {}
            }
            anyhow::ensure!(
                cwd.is_dir() && cwd.canonicalize()? == cwd,
                "独立聊天目录已变化。"
            );
        }
        let store = SessionStore::for_conversation(cwd, independent)?;
        let mut partial_reasoning = String::new();
        let mut partial_tools = Vec::<ToolActivity>::new();
        let mut trace = Vec::<TraceItem>::new();
        let outcome = async {
            let expanded = skills::expand_prompt(cwd, prompt.skill.as_deref(), &prompt.text);
            if cancellation.is_cancelled() {
                return Ok(None);
            }
            let mut expanded = expanded?;
            store.prepare_to_send(&mut self.transcript)?;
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
                    TurnUpdate::Trace(item) => {
                        if let Some(current) = trace.get_mut(item.index as usize) {
                            *current = item.clone();
                        } else {
                            trace.push(item.clone());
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
                &prompt.input,
            ))
            .await?;
            if !filenames.is_empty() {
                expanded.push_str("\n\n附件：");
                expanded.push_str(&filenames);
            }
            Ok(reply.map(|reply| (expanded, reply)))
        }
        .await;
        for input in prompt.input.close() {
            trace.push(TraceItem::user(trace.len() as u32, input.display));
        }
        approvals.finish_turn();
        let (expanded, inferred) = match outcome {
            Ok(Some(exchange)) if !cancellation.is_cancelled() => exchange,
            Err(error) if !cancellation.is_cancelled() => return Err(error),
            _ => {
                self.agent = None;
                for tool in trace.iter_mut().filter_map(|entry| entry.tool.as_mut()) {
                    if tool.stage.is_pending() {
                        tool.stage = ToolStage::Interrupted;
                    }
                }
                let reasoning = (!partial_reasoning.is_empty()).then_some(partial_reasoning);
                let (session_id, warning) = self.record_exchange(
                    &store,
                    Exchange {
                        prompt: prompt.display,
                        reply: None,
                        reasoning: reasoning.clone(),
                        tools: partial_tools.clone(),
                        trace: trace.clone(),
                        context: None,
                        usage: None,
                        metrics: None,
                        completed_at_ms: None,
                    },
                );
                return Ok(TurnResult {
                    reasoning,
                    tools: partial_tools,
                    trace,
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
            metrics,
            follow_ups,
        } = inferred;
        self.history.push(history_turn(
            &expanded,
            follow_ups.iter().map(String::as_str),
            &reply,
        ));
        if let Some(checkpoint) = self
            .agent
            .as_ref()
            .and_then(|active| active.agent.history.checkpoint.clone())
            && self
                .transcript
                .context
                .as_ref()
                .is_none_or(|saved| saved.checkpoint != checkpoint)
        {
            self.transcript.context = Some(SavedContext {
                checkpoint,
                after_turns: self.history.len(),
                usage: None,
            });
        }
        let completed_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|duration| u64::try_from(duration.as_millis()).ok());
        let (session_id, warning) = self.record_exchange(
            &store,
            Exchange {
                prompt: prompt.display,
                reply: Some(reply.clone()),
                reasoning: reasoning.clone(),
                tools: tools.clone(),
                trace: trace.clone(),
                context,
                usage,
                metrics,
                completed_at_ms,
            },
        );
        Ok(TurnResult {
            reply: Some(reply),
            reasoning,
            reported_effort,
            tools,
            trace,
            warning,
            session_id,
            context,
            usage,
            metrics,
            completed_at_ms,
        })
    }

    async fn compact(
        &mut self,
        settings: Settings,
        cwd: &Path,
        independent: bool,
        approvals: &Arc<ApprovalRelay>,
        cancellation: &CancellationToken,
    ) -> Result<Option<ContextUsage>> {
        if self.history.is_empty() {
            return Ok(None);
        }
        let store = SessionStore::for_conversation(cwd, independent)?;
        store.prepare_to_send(&mut self.transcript)?;
        let active = self.active_agent(settings, cwd, approvals).await?;
        let Some((history, usage)) = active.agent.compact_history(cancellation).await? else {
            return Ok(None);
        };
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let checkpoint = history.checkpoint.clone().context("压缩未生成会话摘要。")?;
        let previous = self.transcript.context.replace(SavedContext {
            checkpoint,
            after_turns: self.history.len(),
            usage: Some(usage),
        });
        if let Err(error) = store.save(&mut self.transcript) {
            self.transcript.context = previous;
            return Err(error).context("无法保存会话摘要。");
        }
        if let Some(active) = &mut self.agent {
            active.agent.history = history;
        }
        Ok(Some(usage))
    }

    fn record_exchange(
        &mut self,
        store: &SessionStore<'_>,
        exchange: Exchange,
    ) -> (Option<String>, Option<String>) {
        self.transcript.messages.push(exchange);
        match store.save(&mut self.transcript) {
            Ok(id) => (Some(id), None),
            Err(error) => (None, Some(format!("无法保存会话。{error:#}"))),
        }
    }
}

fn history_turn<'a>(
    prompt: &str,
    follow_ups: impl Iterator<Item = &'a str>,
    reply: &str,
) -> ContextTurn {
    std::iter::once(Message::user(prompt))
        .chain(follow_ups.map(Message::user))
        .chain(std::iter::once(Message::assistant(reply)))
        .map(Arc::new)
        .collect()
}

async fn run_session(
    cwd: PathBuf,
    independent: bool,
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
                let result = Box::pin(session.send(
                    prompt,
                    settings,
                    &cwd,
                    independent,
                    &approvals,
                    cancellation,
                ))
                .await;
                drop(activity);
                let _ = reply.send(result);
            }
            Request::Compact {
                settings,
                cancellation,
                activity,
                reply,
            } => {
                let result = Box::pin(session.compact(
                    settings,
                    &cwd,
                    independent,
                    &approvals,
                    &cancellation,
                ))
                .await;
                drop(activity);
                let _ = reply.send(result);
            }
            Request::List { reply } => {
                let result = SessionStore::for_conversation(&cwd, independent)
                    .and_then(|store| store.list());
                let _ = reply.send(result);
            }
            Request::Open {
                id,
                activity,
                reply,
            } => {
                let result = match id {
                    Some(id) => SessionStore::for_conversation(&cwd, independent)
                        .and_then(|store| store.load(&id)),
                    None => Ok(Transcript::default()),
                }
                .map(|transcript| {
                    session = Session::restore(transcript);
                    OpenedSession {
                        messages: session.transcript.messages.clone(),
                        context: session
                            .transcript
                            .context
                            .as_ref()
                            .filter(|saved| saved.after_turns == session.history.len())
                            .and_then(|saved| saved.usage),
                    }
                });
                drop(activity);
                let _ = reply.send(result);
            }
        }
    }
}
