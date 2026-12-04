use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use nsh_core::prelude::JsObject;
use rig_core::{
    conversation::{Aside, Author, Conversation as RigConversation},
    message::{AssistantContent, AssistantMessage, Message, UserContent},
};
use rig_memory::{DirFiles, DirStore, Files, SessionMeta, Store};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::agent::{ContextCheckpoint, ToolActivity, TraceItem, TurnMetrics};

use super::usage::{TurnUsage, UsageDay};
use super::{ContextUsage, Project};

#[derive(JsObject)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    #[prop(skip_none)]
    pub updated_at_ms: Option<u64>,
}

#[derive(JsObject)]
pub struct RecentSession {
    pub id: String,
    pub title: String,
    /// The owning project. Independent chats do not have one.
    #[prop(skip_none)]
    pub project: Option<Project>,
    #[prop(skip_none)]
    pub updated_at_ms: Option<u64>,
}

#[derive(JsObject)]
pub struct ProjectCatalog {
    pub active: Vec<Project>,
    pub archived: Vec<ArchivedProject>,
}

#[derive(JsObject)]
pub struct ArchivedProject {
    pub project: Project,
    pub chat_count: u64,
    pub generation: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsObject)]
pub struct Exchange {
    pub prompt: String,
    #[prop(skip_none)]
    pub reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolActivity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trace: Vec<TraceItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub context: Option<ContextUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub usage: Option<TurnUsage>,
    /// Performance and cache samples recorded when the turn finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub metrics: Option<TurnMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub completed_at_ms: Option<u64>,
}

#[derive(JsObject)]
pub struct OpenedSession {
    pub messages: Vec<Exchange>,
    /// Estimated model context immediately after a manually saved compaction.
    #[prop(skip_none)]
    pub context: Option<ContextUsage>,
}

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
pub(super) struct SavedContext {
    pub checkpoint: ContextCheckpoint,
    pub after_turns: usize,
    pub usage: Option<ContextUsage>,
}

#[derive(Default)]
pub(super) struct Transcript {
    pub messages: Vec<Exchange>,
    pub context: Option<SavedContext>,
    saved: Option<SavedSession>,
    project_generation: Option<i64>,
    provider_session_key: Option<String>,
}

struct SavedSession {
    id: String,
    revision: u64,
}

const LOG: &str = "yoke";
const IDENTITY: &str = "yoke.session";
const TURN: &str = "yoke.turn";
const CONTEXT: &str = "yoke.context";
const MAX_USAGE_DAYS: usize = 52 * 7;

#[derive(Deserialize, Serialize)]
struct Identity {
    workspace: Vec<u8>,
    title: String,
    #[serde(default)]
    independent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_session_key: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
struct TurnMeta {
    context: Option<ContextUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    usage: Option<TurnUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metrics: Option<TurnMetrics>,
    completed_at_ms: Option<u64>,
    order: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tools: Vec<ToolActivity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    trace: Vec<TraceItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning: Option<String>,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ProjectStatus {
    #[default]
    Active,
    Archived,
    Deleted,
}

#[derive(Deserialize, Serialize)]
struct ProjectRecord {
    workspace: Vec<u8>,
    status: ProjectStatus,
    generation: i64,
}

#[derive(Default, Deserialize, Serialize)]
struct Projects(Vec<ProjectRecord>);

impl Projects {
    fn status(&self, workspace: &[u8]) -> ProjectStatus {
        self.record(workspace)
            .map_or(ProjectStatus::Active, |record| record.status)
    }

    fn record(&self, workspace: &[u8]) -> Option<&ProjectRecord> {
        self.0.iter().find(|record| record.workspace == workspace)
    }

    fn update(&mut self, workspace: &[u8], status: ProjectStatus, generation: i64) {
        if let Some(record) = self
            .0
            .iter_mut()
            .find(|record| record.workspace == workspace)
        {
            record.status = status;
            record.generation = generation;
        } else {
            self.0.push(ProjectRecord {
                workspace: workspace.to_vec(),
                status,
                generation,
            });
        }
    }
}

#[derive(Deserialize, Serialize)]
struct SessionIndex {
    workspace: Vec<u8>,
    #[serde(default)]
    independent: bool,
    order: u64,
    completed_at_ms: Option<u64>,
    log_bytes: u64,
}

struct IndexedSession {
    id: String,
    title: String,
    index: SessionIndex,
}

fn session_root() -> Result<PathBuf> {
    let home = env::home_dir()
        .filter(|home| !home.as_os_str().is_empty())
        .context("找不到用户主目录。")?;
    Ok(home.join(".yoke/sessions"))
}

pub(super) struct SessionStore<'a> {
    root: PathBuf,
    workspace: &'a [u8],
    independent: bool,
}

impl<'a> SessionStore<'a> {
    pub(super) fn for_workspace(cwd: &'a Path) -> Result<Self> {
        Self::for_conversation(cwd, false)
    }

    pub(super) fn for_conversation(cwd: &'a Path, independent: bool) -> Result<Self> {
        Ok(Self {
            root: session_root()?,
            workspace: cwd.as_os_str().as_encoded_bytes(),
            independent,
        })
    }

    fn owns(&self, session: &IndexedSession) -> bool {
        session.index.workspace == self.workspace && session.index.independent == self.independent
    }

    pub(super) fn independent_directory(id: Option<&str>) -> Result<PathBuf> {
        Self::independent_directory_at(&session_root()?, id)
    }

    fn independent_directory_at(sessions: &Path, id: Option<&str>) -> Result<PathBuf> {
        let root = sessions.with_file_name("chat-workspaces");
        fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        let Some(id) = id else {
            return Ok(root.join(Uuid::new_v4().simple().to_string()));
        };

        ensure!(valid_id(id), "找不到已保存的会话。");
        let store = DirStore::open(sessions.join(id))?;
        let conversation = rig_memory::load(&store, LOG)?;
        let identity = read_identity(&conversation).context("找不到已保存的会话。")?;
        let path = PathBuf::from(String::from_utf8(identity.workspace)?);
        ensure!(
            identity.independent
                && path.parent() == Some(root.as_path())
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(valid_id),
            "找不到已保存的独立聊天。"
        );
        Ok(path)
    }

    pub(super) fn list(&self) -> Result<Vec<SessionSummary>> {
        if self.projects()?.status(self.workspace) != ProjectStatus::Active {
            return Ok(Vec::new());
        }
        Ok(self
            .sessions()?
            .into_iter()
            .filter(|session| self.owns(session))
            .map(|session| SessionSummary {
                id: session.id,
                title: session.title,
                updated_at_ms: session.index.completed_at_ms,
            })
            .collect())
    }

    pub(super) fn list_recent(&self) -> Result<Vec<RecentSession>> {
        let projects = self.projects()?;
        Ok(self
            .sessions()?
            .into_iter()
            .filter(|session| {
                session.index.independent
                    || projects.status(&session.index.workspace) == ProjectStatus::Active
            })
            .filter_map(|session| {
                let project = if session.index.independent {
                    None
                } else {
                    let path = std::str::from_utf8(&session.index.workspace).ok()?;
                    Some(Project::for_directory(Path::new(path)))
                };
                Some(RecentSession {
                    id: session.id,
                    title: session.title,
                    project,
                    updated_at_ms: session.index.completed_at_ms,
                })
            })
            .take(10)
            .collect())
    }

    pub(super) fn usage_by_day(&self, boundaries: &[u64]) -> Result<Vec<UsageDay>> {
        ensure!(
            (2..=MAX_USAGE_DAYS + 1).contains(&boundaries.len())
                && boundaries.windows(2).all(|pair| pair[0] < pair[1]),
            "用量日期范围无效。"
        );
        let mut days = boundaries[..boundaries.len() - 1]
            .iter()
            .map(|&start_ms| UsageDay {
                start_ms,
                ..UsageDay::default()
            })
            .collect::<Vec<_>>();
        let _lock = self.lock()?;
        for session in self.sessions()? {
            let store = DirStore::open(self.root.join(session.id))?;
            let conversation = rig_memory::load(&store, LOG)?;
            for (_, turn) in read_turns(&conversation) {
                if let Some(timestamp) = turn.completed_at_ms
                    && let Some(day) = boundaries
                        .partition_point(|start| *start <= timestamp)
                        .checked_sub(1)
                        .and_then(|index| days.get_mut(index))
                {
                    day.record(turn.usage);
                }
            }
        }
        Ok(days)
    }

    pub(super) fn register_project(&self, adding: bool) -> Result<()> {
        let _lock = self.lock()?;
        let mut projects = self.projects()?;
        let generation = match projects.record(self.workspace) {
            Some(record) if record.status == ProjectStatus::Deleted && adding => record.generation,
            record => active_generation(record)?,
        };
        projects.update(self.workspace, ProjectStatus::Active, generation);
        self.write_projects(&projects)
    }

    pub(super) fn project_catalog(&self, launch: Option<&Path>) -> Result<ProjectCatalog> {
        let projects = self.projects()?;
        let mut counts = BTreeMap::new();
        let mut paths = BTreeSet::new();
        for session in self
            .sessions()?
            .into_iter()
            .filter(|session| !session.index.independent)
        {
            if let Ok(path) = String::from_utf8(session.index.workspace) {
                *counts.entry(path.clone()).or_insert(0) += 1;
                paths.insert(path);
            }
        }
        paths.extend(
            projects
                .0
                .iter()
                .filter_map(|project| String::from_utf8(project.workspace.clone()).ok()),
        );
        paths.extend(launch.and_then(Path::to_str).map(str::to_owned));
        let mut catalog = ProjectCatalog {
            active: Vec::new(),
            archived: Vec::new(),
        };
        for path in paths {
            let record = projects.record(path.as_bytes());
            let project = Project::for_directory(Path::new(&path));
            match record.map_or(ProjectStatus::Active, |record| record.status) {
                ProjectStatus::Active => catalog.active.push(project),
                ProjectStatus::Archived => catalog.archived.push(ArchivedProject {
                    project,
                    chat_count: counts.get(&path).copied().unwrap_or_default(),
                    generation: record.context("找不到已归档的项目。")?.generation,
                }),
                ProjectStatus::Deleted => {}
            }
        }
        Ok(catalog)
    }

    pub(super) fn set_project_archived(&self, archived: bool, is_launch: bool) -> Result<()> {
        let _lock = self.lock()?;
        let mut projects = self.projects()?;
        let record = projects.record(self.workspace);
        let generation = record.map_or(0, |record| record.generation);
        let status = projects.status(self.workspace);
        if archived {
            if status == ProjectStatus::Archived {
                return Ok(());
            }
            ensure!(status != ProjectStatus::Deleted, "项目已删除。");
            ensure!(
                is_launch
                    || record.is_some()
                    || self.sessions()?.iter().any(|session| self.owns(session)),
                "找不到项目。"
            );
            projects.update(self.workspace, ProjectStatus::Archived, generation);
        } else {
            ensure!(status == ProjectStatus::Archived, "找不到已归档的项目。");
            projects.update(self.workspace, ProjectStatus::Active, generation);
        }
        self.write_projects(&projects)
    }

    pub(super) fn delete_archived_project(
        &self,
        expected_chats: u64,
        expected_generation: i64,
    ) -> Result<()> {
        let _lock = self.lock()?;
        let mut projects = self.projects()?;
        let record = projects
            .record(self.workspace)
            .context("找不到已归档的项目。")?;
        ensure!(
            record.status == ProjectStatus::Archived,
            "只能永久删除已归档的项目。"
        );
        ensure!(
            record.generation == expected_generation,
            "项目记录已变化。请刷新列表后重新确认。"
        );
        let sessions: Vec<_> = self
            .sessions()?
            .into_iter()
            .filter(|session| self.owns(session))
            .collect();
        ensure!(
            sessions.len() as u64 == expected_chats,
            "项目会话数量已变化。请刷新列表后重新确认。"
        );
        let generation = record
            .generation
            .checked_add(1)
            .context("项目记录版本超出范围。")?;
        for session in sessions {
            let directory = self.root.join(session.id);
            DirStore::open(&directory)?.destroy()?;
            fs::remove_file(directory.join(".rig-memory.lock"))?;
            fs::remove_dir(&directory)?;
        }
        projects.update(self.workspace, ProjectStatus::Deleted, generation);
        self.write_projects(&projects)
    }

    pub(super) fn prepare_to_send(&self, transcript: &mut Transcript) -> Result<()> {
        let projects = self.projects()?;
        transcript.project_generation =
            Some(transcript.check_generation(projects.record(self.workspace))?);
        Ok(())
    }

    pub(super) fn load(&self, id: &str) -> Result<Transcript> {
        ensure!(valid_id(id), "找不到已保存的会话。");
        let projects = self.projects()?;
        let generation = active_generation(projects.record(self.workspace))?;
        let store = DirStore::open(self.root.join(id))?;
        let conversation = rig_memory::load(&store, LOG)?;
        let identity = read_identity(&conversation).context("找不到已保存的会话。")?;
        ensure!(
            identity.workspace == self.workspace && identity.independent == self.independent,
            "找不到已保存的会话。"
        );
        let turn_meta = read_turns(&conversation);
        let mut messages = Vec::new();
        let mut entries = conversation.entries();
        while let Some(entry) = entries.next() {
            let Message::User { content } = entry.message else {
                bail!("读取已保存的用户消息失败。");
            };
            let prompt = content
                .iter()
                .filter_map(UserContent::as_text)
                .collect::<Vec<_>>()
                .join("\n");
            // Interrupted turns have their metadata on the user message.
            if let Some(meta) = turn_meta.get(&entry.id) {
                messages.push(Exchange {
                    prompt,
                    reply: None,
                    reasoning: meta.reasoning.clone(),
                    tools: meta.tools.clone(),
                    trace: meta.trace.clone(),
                    context: None,
                    usage: None,
                    metrics: None,
                    completed_at_ms: None,
                });
                continue;
            }
            let answer = entries.next().context("已保存的会话缺少回复。")?;
            let Message::Assistant(reply) = answer.message else {
                bail!("读取已保存的回复失败。");
            };
            let reasoning = reply
                .content
                .iter()
                .filter_map(|part| match part {
                    AssistantContent::Reasoning(reasoning) => Some(reasoning.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            let meta = turn_meta.get(&answer.id);
            messages.push(Exchange {
                prompt,
                reply: Some(reply.text()),
                reasoning: (!reasoning.is_empty()).then_some(reasoning),
                tools: meta.map(|meta| meta.tools.clone()).unwrap_or_default(),
                trace: meta.map(|meta| meta.trace.clone()).unwrap_or_default(),
                context: meta.and_then(|meta| meta.context),
                usage: meta.and_then(|meta| meta.usage),
                metrics: meta.and_then(|meta| meta.metrics),
                completed_at_ms: meta.and_then(|meta| meta.completed_at_ms),
            });
        }
        let completed = messages
            .iter()
            .filter(|exchange| exchange.reply.is_some())
            .count();
        let context = conversation
            .asides()
            .find_map(|(_, aside)| aside.read::<SavedContext>(CONTEXT))
            .filter(|saved| {
                saved.checkpoint.turns <= saved.after_turns && saved.after_turns <= completed
            });
        Ok(Transcript {
            messages,
            context,
            project_generation: Some(generation),
            provider_session_key: Some(
                identity
                    .provider_session_key
                    .filter(|key| valid_id(key))
                    .unwrap_or_else(|| id.into()),
            ),
            saved: Some(SavedSession {
                id: id.into(),
                revision: conversation.revision(),
            }),
        })
    }

    pub(super) fn save(&self, transcript: &mut Transcript) -> Result<String> {
        let first = transcript.messages.first().context("会话中没有消息。")?;
        let _lock = self.lock()?;
        let projects = self.projects()?;
        let generation = transcript.check_generation(projects.record(self.workspace))?;
        let sessions = self.sessions()?;
        let latest = sessions.first().map_or(0, |session| session.index.order);
        let mut order = rig_core::now_ms().max(latest.saturating_add(1));
        let mut continuation = None;
        if let Some(saved) = &transcript.saved {
            ensure!(
                sessions
                    .iter()
                    .any(|session| session.id == saved.id && self.owns(session)),
                "已保存的会话已删除。请开始新的会话。"
            );
            let store = DirStore::open(self.root.join(&saved.id))?;
            let conversation = rig_memory::load(&store, LOG)?;
            if conversation.revision() == saved.revision {
                continuation = Some((saved.id.clone(), store, conversation));
            }
        }
        let (id, store, mut conversation) = match continuation {
            Some(continuation) => continuation,
            None => {
                let id = Uuid::new_v4().simple().to_string();
                let store = DirStore::open(self.root.join(&id))?;
                let mut conversation = RigConversation::new();
                let identity = Identity {
                    workspace: self.workspace.to_vec(),
                    title: title(&first.prompt),
                    independent: self.independent,
                    provider_session_key: transcript.provider_session_key.clone(),
                };
                conversation.add_aside(Aside::new(
                    IDENTITY,
                    Author::rig(),
                    serde_json::to_value(identity)?,
                ));
                (id, store, conversation)
            }
        };
        let existing = conversation
            .entries()
            .filter(|entry| matches!(entry.message, Message::User { .. }))
            .count();
        for exchange in transcript.messages.iter().skip(existing) {
            let user = conversation.push(Message::user(&exchange.prompt));
            let id = if let Some(reply) = &exchange.reply {
                let mut content = Vec::new();
                if let Some(reasoning) = &exchange.reasoning {
                    content.push(AssistantContent::reasoning(reasoning.clone()));
                }
                content.push(AssistantContent::text(reply.clone()));
                conversation.push(Message::Assistant(AssistantMessage::new(content)))
            } else {
                user
            };
            let meta = TurnMeta {
                context: exchange.context.clone(),
                usage: exchange.usage,
                metrics: exchange.metrics,
                completed_at_ms: exchange.completed_at_ms,
                order,
                tools: exchange.tools.clone(),
                trace: exchange.trace.clone(),
                reasoning: if exchange.reply.is_none() {
                    exchange.reasoning.clone()
                } else {
                    None
                },
            };
            conversation.add_aside(
                Aside::new(TURN, Author::rig(), serde_json::to_value(meta)?).after(Some(id)),
            );
            order = order.saturating_add(1);
        }
        if let Some(context) = &transcript.context {
            let existing = conversation
                .asides()
                .find_map(|(id, aside)| Some((id, aside.read::<SavedContext>(CONTEXT)?)));
            if existing.as_ref().is_none_or(|(_, saved)| saved != context) {
                let aside = Aside::new(CONTEXT, Author::rig(), serde_json::to_value(context)?);
                if let Some((id, _)) = existing {
                    conversation.replace_aside(id, aside);
                } else {
                    conversation.add_aside(aside);
                }
            }
        }
        rig_memory::save(&store, LOG, &mut conversation)?;
        transcript.project_generation = Some(generation);
        transcript.saved = Some(SavedSession {
            id: id.clone(),
            revision: conversation.revision(),
        });
        if let Some(meta) = self.make_meta(&id, &conversation)? {
            // The log is authoritative. A missing or stale listing can be rebuilt.
            let _ = meta.write(&store);
        }
        Ok(id)
    }

    fn sessions(&self) -> Result<Vec<IndexedSession>> {
        let mut sessions = Vec::new();
        let dirs = match fs::read_dir(&self.root) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(sessions),
            result => result?,
        };
        for dir in dirs {
            let dir = dir?;
            let Some(id) = dir.file_name().into_string().ok().filter(|id| valid_id(id)) else {
                continue;
            };
            if !dir.file_type()?.is_dir() {
                continue;
            }
            let log = match self.log_bytes(&id) {
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                result => result?,
            };
            let store = DirStore::open(dir.path())?;
            let mut listing = SessionMeta::read(&store)
                .and_then(index_from_meta)
                .filter(|(_, index)| index.log_bytes == log);
            if listing.is_none() {
                listing = self
                    .make_meta(&id, &rig_memory::load(&store, LOG)?)?
                    .and_then(index_from_meta);
            }
            if let Some((title, index)) = listing {
                sessions.push(IndexedSession { id, title, index });
            }
        }
        sessions.sort_unstable_by(|a, b| {
            b.index
                .order
                .cmp(&a.index.order)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(sessions)
    }

    fn make_meta(&self, id: &str, conversation: &RigConversation) -> Result<Option<SessionMeta>> {
        let Some(identity) = read_identity(conversation) else {
            return Ok(None);
        };
        let Some(turn) = conversation
            .asides()
            .rev()
            .find_map(|(_, aside)| aside.read::<TurnMeta>(TURN))
        else {
            return Ok(None);
        };
        let index = SessionIndex {
            workspace: identity.workspace,
            independent: identity.independent,
            order: turn.order,
            completed_at_ms: turn.completed_at_ms,
            log_bytes: self.log_bytes(id)?,
        };
        Ok(Some(SessionMeta {
            title: identity.title,
            updated: turn.completed_at_ms.unwrap_or(turn.order),
            messages: conversation.messages().len(),
            listed: BTreeMap::from([(IDENTITY.into(), json!(index))]),
            ..SessionMeta::default()
        }))
    }

    fn log_bytes(&self, id: &str) -> std::io::Result<u64> {
        Ok(fs::metadata(self.root.join(id).join("logs/yoke.jsonl"))?.len())
    }

    fn projects(&self) -> Result<Projects> {
        match DirFiles::new(&self.root).read_file("projects.json") {
            Ok(bytes) => serde_json::from_slice(&bytes).context("读取项目列表失败。"),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Projects::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn write_projects(&self, projects: &Projects) -> Result<()> {
        DirFiles::new(&self.root).write_file("projects.json", &serde_json::to_vec(projects)?)?;
        Ok(())
    }

    fn lock(&self) -> Result<fs::File> {
        let mut directory = fs::DirBuilder::new();
        directory.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory.create(&self.root)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(self.root.join(".yoke.lock"))?;
        lock.lock()?;
        Ok(lock)
    }
}

impl Transcript {
    pub(super) fn provider_session_key(&mut self) -> &str {
        self.provider_session_key
            .get_or_insert_with(|| Uuid::new_v4().simple().to_string())
    }

    fn check_generation(&self, record: Option<&ProjectRecord>) -> Result<i64> {
        let generation = active_generation(record)?;
        ensure!(
            self.project_generation
                .is_none_or(|saved| saved == generation),
            "项目记录已删除。请开始新的会话。"
        );
        Ok(generation)
    }
}

fn active_generation(record: Option<&ProjectRecord>) -> Result<i64> {
    match record {
        Some(record) if record.status == ProjectStatus::Archived => bail!("项目已归档。"),
        Some(record) if record.status == ProjectStatus::Deleted => bail!("项目已删除。"),
        Some(record) => Ok(record.generation),
        None => Ok(0),
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn read_identity(conversation: &RigConversation) -> Option<Identity> {
    conversation
        .asides()
        .find_map(|(_, aside)| aside.read(IDENTITY))
}

fn read_turns(
    conversation: &RigConversation,
) -> BTreeMap<rig_core::conversation::MessageId, TurnMeta> {
    conversation
        .asides()
        .filter_map(|(_, aside)| Some((aside.after?, aside.read(TURN)?)))
        .collect()
}

fn index_from_meta(meta: SessionMeta) -> Option<(String, SessionIndex)> {
    let index = serde_json::from_value(meta.listed.get(IDENTITY)?.clone()).ok()?;
    Some((meta.title, index))
}

fn title(prompt: &str) -> String {
    let title = rig_memory::title_of(prompt);
    if title.is_empty() {
        "会话".into()
    } else {
        title
    }
}

#[cfg(test)]
mod tests {
    use std::{
        process,
        sync::{
            Barrier,
            atomic::{AtomicU64, Ordering},
        },
        thread,
    };

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = env::temp_dir().join(format!(
                "yoke-sessions-{}-{}",
                process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn store<'a>(&self, workspace: &'a [u8]) -> SessionStore<'a> {
            SessionStore {
                root: self.0.join(".yoke/sessions"),
                workspace,
                independent: false,
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn exchange(prompt: &str, reply: &str) -> Exchange {
        Exchange {
            prompt: prompt.into(),
            reply: Some(reply.into()),
            reasoning: None,
            tools: Vec::new(),
            trace: Vec::new(),
            context: None,
            usage: None,
            metrics: None,
            completed_at_ms: None,
        }
    }

    #[test]
    fn independent_chats_have_distinct_workspaces_and_no_project_entry() {
        let scratch = Scratch::new();
        let project = scratch.store(b"/project");
        let root = &project.root;
        let first = SessionStore::independent_directory_at(root, None).unwrap();
        let second = SessionStore::independent_directory_at(root, None).unwrap();
        assert_ne!(first, second);
        assert!(!first.exists());
        let mut chat = scratch.store(first.as_os_str().as_encoded_bytes());
        chat.independent = true;
        let chat_id = chat
            .save(&mut Transcript {
                messages: vec![exchange("Independent question", "Independent reply")],
                ..Transcript::default()
            })
            .unwrap();
        let project_id = project
            .save(&mut Transcript {
                messages: vec![exchange("Project question", "Project reply")],
                ..Transcript::default()
            })
            .unwrap();

        assert_eq!(
            SessionStore::independent_directory_at(root, Some(&chat_id)).unwrap(),
            first
        );
        assert!(SessionStore::independent_directory_at(root, Some(&project_id)).is_err());
        assert!(project.load(&chat_id).is_err());
        assert_eq!(
            chat.load(&chat_id).unwrap().messages[0].prompt,
            "Independent question"
        );
        let catalog = project.project_catalog(None).unwrap();
        assert_eq!(catalog.active.len(), 1);
        assert_eq!(catalog.active[0].path, "/project");
        let recent = project.list_recent().unwrap();
        assert!(
            recent
                .iter()
                .any(|entry| entry.id == chat_id && entry.project.is_none())
        );
        assert!(
            recent
                .iter()
                .any(|entry| entry.id == project_id && entry.project.is_some())
        );
    }

    #[test]
    fn usage_counts_saved_turns_across_projects_without_inventing_tokens() {
        let scratch = Scratch::new();
        let first = scratch.store(b"/first");
        let second = scratch.store(b"/second");
        let measured = Exchange {
            completed_at_ms: Some(2_000),
            usage: Some(TurnUsage {
                input_tokens: Some(12),
                output_tokens: Some(7),
                cached_input_tokens: Some(4),
                ..TurnUsage::default()
            }),
            ..exchange("New message", "Measured reply")
        };
        let session = first
            .save(&mut Transcript {
                messages: vec![
                    Exchange {
                        completed_at_ms: Some(1_000),
                        ..exchange("Old message", "Legacy reply")
                    },
                    measured.clone(),
                ],
                ..Transcript::default()
            })
            .unwrap();
        second
            .save(&mut Transcript {
                messages: vec![Exchange {
                    completed_at_ms: Some(2_500),
                    usage: Some(TurnUsage {
                        output_tokens: Some(3),
                        reasoning_tokens: Some(2),
                        ..TurnUsage::default()
                    }),
                    ..exchange("Other project", "Partially measured reply")
                }],
                ..Transcript::default()
            })
            .unwrap();
        assert_eq!(first.load(&session).unwrap().messages[1], measured);
        let days = first.usage_by_day(&[1_000, 2_000, 3_000]).unwrap();
        assert_eq!(days[0].turns, 1);
        assert_eq!(days[0].metered_turns, 0);
        assert_eq!(days[0].usage, TurnUsage::default());
        assert_eq!(days[1].turns, 2);
        assert_eq!(days[1].metered_turns, 1);
        assert_eq!(
            days[1].usage,
            TurnUsage {
                input_tokens: Some(12),
                output_tokens: Some(10),
                cached_input_tokens: Some(4),
                reasoning_tokens: Some(2),
                partial: false,
            }
        );
        assert_eq!(first.usage_by_day(&[1_000, 2_000]).unwrap()[0].turns, 1);
        let calendar = (1..=365).map(|day| day * 1_000).collect::<Vec<_>>();
        let history = first.usage_by_day(&calendar).unwrap();
        assert_eq!(history.len(), 364);
        assert_eq!(history[..2], days);
        assert_eq!(history[363].turns, 0);
    }

    #[test]
    fn lists_registered_projects_and_workspaces_with_sessions_once() {
        let scratch = Scratch::new();
        let previous = scratch.store(b"/previous");
        let registered = scratch.store(b"/registered");
        assert!(registered.project_catalog(None).unwrap().active.is_empty());

        let first = exchange("Earlier question", "Earlier answer");
        let id = previous
            .save(&mut Transcript {
                messages: vec![first.clone()],
                ..Transcript::default()
            })
            .unwrap();
        assert_eq!(previous.load(&id).unwrap().messages, [first]);
        let catalog = registered.project_catalog(None).unwrap();
        assert_eq!(
            catalog
                .active
                .iter()
                .map(|p| p.path.as_str())
                .collect::<Vec<_>>(),
            ["/previous"]
        );

        previous.register_project(false).unwrap();
        registered.register_project(true).unwrap();
        registered.register_project(false).unwrap();
        let catalog = registered.project_catalog(None).unwrap();
        assert_eq!(
            catalog
                .active
                .iter()
                .map(|p| p.path.as_str())
                .collect::<Vec<_>>(),
            ["/previous", "/registered"]
        );
    }

    #[test]
    fn archive_hides_project_and_chats_until_restored() {
        let scratch = Scratch::new();
        let project = scratch.store(b"/project");
        let other = scratch.store(b"/other");
        let first = Exchange {
            completed_at_ms: Some(1_799_999_999_000),
            ..exchange("Question", "Reply")
        };
        let mut transcript = Transcript {
            messages: vec![first.clone()],
            ..Transcript::default()
        };
        let id = project.save(&mut transcript).unwrap();
        let other_id = other
            .save(&mut Transcript {
                messages: vec![exchange("Other question", "Other reply")],
                ..Transcript::default()
            })
            .unwrap();
        assert!(project.delete_archived_project(1, 0).is_err());

        project.set_project_archived(true, false).unwrap();
        let catalog = project
            .project_catalog(Some(Path::new("/project")))
            .unwrap();
        assert_eq!(catalog.active.len(), 1);
        assert_eq!(catalog.active[0].path, "/other");
        assert_eq!(catalog.archived.len(), 1);
        assert_eq!(catalog.archived[0].project.path, "/project");
        assert_eq!(catalog.archived[0].chat_count, 1);
        let recent = project.list_recent().unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, other_id);
        assert_eq!(recent[0].updated_at_ms, None);
        assert!(project.list().unwrap().is_empty());
        assert!(project.load(&id).is_err());
        assert!(project.register_project(true).is_err());
        assert!(project.prepare_to_send(&mut transcript).is_err());
        assert!(project.save(&mut transcript).is_err());
        assert!(project.delete_archived_project(0, 0).is_err());

        project.set_project_archived(false, false).unwrap();
        let catalog = project.project_catalog(None).unwrap();
        assert_eq!(catalog.active.len(), 2);
        assert!(catalog.archived.is_empty());
        assert_eq!(project.load(&id).unwrap().messages, [first]);
        let recent = project.list_recent().unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[1].id, id);
        assert_eq!(recent[1].updated_at_ms, Some(1_799_999_999_000));
    }

    #[test]
    fn delete_only_removes_project_chats_and_readding_rejects_old_transcripts() {
        let scratch = Scratch::new();
        let directory = scratch.0.join("project");
        fs::create_dir(&directory).unwrap();
        let file = directory.join("keep.txt");
        fs::write(&file, "Keep me").unwrap();
        let project = scratch.store(directory.as_os_str().as_encoded_bytes());
        let other = scratch.store(b"/other");
        let mut saved = Transcript {
            messages: vec![exchange("Question", "Reply")],
            ..Transcript::default()
        };
        let id = project.save(&mut saved).unwrap();
        let other_id = other
            .save(&mut Transcript {
                messages: vec![exchange("Other question", "Other reply")],
                ..Transcript::default()
            })
            .unwrap();
        let mut pending = Transcript {
            messages: vec![exchange("Unsaved question", "Unsaved reply")],
            ..Transcript::default()
        };
        project.prepare_to_send(&mut pending).unwrap();

        project.set_project_archived(true, false).unwrap();
        project.delete_archived_project(1, 0).unwrap();
        let catalog = project.project_catalog(Some(&directory)).unwrap();
        assert_eq!(catalog.active.len(), 1);
        assert_eq!(catalog.active[0].path, "/other");
        assert!(catalog.archived.is_empty());
        assert!(project.register_project(false).is_err());
        assert!(project.set_project_archived(false, true).is_err());
        assert!(project.save(&mut pending).is_err());
        assert_eq!(other.list_recent().unwrap()[0].id, other_id);
        assert_eq!(fs::read_to_string(file).unwrap(), "Keep me");

        project.register_project(true).unwrap();
        assert!(project.list().unwrap().is_empty());
        assert!(project.load(&id).is_err());
        assert!(project.prepare_to_send(&mut saved).is_err());
        assert!(project.save(&mut saved).is_err());
        assert!(project.save(&mut pending).is_err());
        let mut new_chat = Transcript {
            messages: vec![exchange("New question", "New reply")],
            ..Transcript::default()
        };
        project.prepare_to_send(&mut new_chat).unwrap();
        project.save(&mut new_chat).unwrap();
        assert_eq!(project.list().unwrap().len(), 1);
        assert_eq!(other.list().unwrap().len(), 1);
        project.set_project_archived(true, false).unwrap();
        assert!(project.delete_archived_project(1, 0).is_err());
        let archived = project
            .project_catalog(None)
            .unwrap()
            .archived
            .pop()
            .unwrap();
        project
            .delete_archived_project(archived.chat_count, archived.generation)
            .unwrap();
    }

    #[test]
    fn empty_launch_project_can_be_archived_restored_and_deleted() {
        let scratch = Scratch::new();
        let project = scratch.store(b"/launch");
        let directory = Path::new("/launch");
        let catalog = project.project_catalog(Some(directory)).unwrap();
        assert_eq!(catalog.active[0].path, "/launch");
        assert!(!project.root.exists());
        assert!(project.set_project_archived(true, false).is_err());

        project.set_project_archived(true, true).unwrap();
        assert!(
            project
                .project_catalog(Some(directory))
                .unwrap()
                .active
                .is_empty()
        );
        let catalog = project.project_catalog(None).unwrap();
        assert_eq!(catalog.archived[0].chat_count, 0);
        project.set_project_archived(false, false).unwrap();
        assert_eq!(
            project.project_catalog(None).unwrap().active[0].path,
            "/launch"
        );

        project.set_project_archived(true, true).unwrap();
        project.delete_archived_project(0, 0).unwrap();
        let catalog = project.project_catalog(Some(directory)).unwrap();
        assert!(catalog.active.is_empty());
        assert!(catalog.archived.is_empty());
    }

    #[test]
    fn lists_recent_sessions_and_restores_visible_messages_in_their_workspace() {
        let scratch = Scratch::new();
        let store = scratch.store(b"/workspace");
        assert!(store.list().unwrap().is_empty());
        assert!(!store.root.exists());
        let first = exchange("/skill explain What\n  changed?", "Some changes.");
        let mut transcript = Transcript {
            messages: vec![first.clone()],
            ..Transcript::default()
        };
        let provider_session_key = transcript.provider_session_key().to_owned();
        store.save(&mut transcript).unwrap();
        let id = store.list().unwrap()[0].id.clone();
        let mut second = Transcript {
            messages: vec![exchange("Separate question", "Separate reply")],
            ..Transcript::default()
        };
        store.save(&mut second).unwrap();
        assert_eq!(store.list().unwrap()[0].title, "Separate question");

        let mut restored = scratch.store(b"/workspace").load(&id).unwrap();
        assert_eq!(restored.messages, [first.clone()]);
        assert_eq!(restored.provider_session_key(), provider_session_key);
        let followup = Exchange {
            context: Some(ContextUsage {
                used_tokens: 1_234,
                window_tokens: Some(32_768),
                breakdown: Some(crate::agent::ContextBreakdown {
                    system_tokens: 20,
                    tool_tokens: 100,
                    message_tokens: 1_050,
                }),
                estimated: false,
            }),
            metrics: Some(TurnMetrics {
                steps: 2,
                model_ms: 1_200,
                ttft_steps: 2,
                ttft_ms: 300,
                ..TurnMetrics::default()
            }),
            reasoning: Some("Model reasoning".into()),
            tools: vec![ToolActivity {
                index: 0,
                name: "file_read".into(),
                target: Some("README.md".into()),
                success: Some(true),
            }],
            ..exchange("Can you elaborate?", "Of course.")
        };
        restored.messages.push(followup.clone());
        store.save(&mut restored).unwrap();
        let sessions = store.list().unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id, id);
        assert_eq!(sessions[0].title, "/skill explain What changed?");
        assert_eq!(store.load(&id).unwrap().messages, [first, followup]);
        let other = scratch.store(b"/other");
        assert!(other.list().unwrap().is_empty());
        assert!(other.load(&id).is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&store.root).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            let log = fs::read_to_string(store.root.join(&id).join("logs/yoke.jsonl")).unwrap();
            assert!(log.lines().next().unwrap().contains(rig_memory::FORMAT));
        }
    }

    #[test]
    fn lists_ten_recent_sessions_across_workspaces_and_opens_each_in_its_own_workspace() {
        let scratch = Scratch::new();
        let first = scratch.store(b"/first");
        let second = scratch.store(b"/second");
        assert!(first.list_recent().unwrap().is_empty());
        assert!(!first.root.exists());

        let older_id = first
            .save(&mut Transcript {
                messages: vec![exchange("Earlier question", "Earlier reply")],
                ..Transcript::default()
            })
            .unwrap();
        second
            .save(&mut Transcript {
                messages: vec![exchange("Earlier second project question", "Earlier reply")],
                ..Transcript::default()
            })
            .unwrap();

        let mut expected = Vec::new();
        for index in 0..10 {
            let store = if index % 2 == 0 { &first } else { &second };
            let prompt = format!("Question {index}");
            let id = store
                .save(&mut Transcript {
                    messages: vec![exchange(&prompt, "Reply")],
                    ..Transcript::default()
                })
                .unwrap();
            expected.push((id, prompt, store.workspace));
        }
        expected.reverse();
        let recent = second.list_recent().unwrap();
        assert_eq!(recent.len(), expected.len());
        for (session, (id, prompt, workspace)) in recent.iter().zip(expected) {
            assert_eq!(session.id, id);
            assert_eq!(session.title, prompt);
            let project = session.project.as_ref().unwrap();
            assert_eq!(project.path.as_bytes(), workspace);
            let store = scratch.store(project.path.as_bytes());
            assert_eq!(store.load(&session.id).unwrap().messages[0].prompt, prompt);
        }

        let mut reopened = first.load(&older_id).unwrap();
        reopened.messages.push(exchange("Followup", "New reply"));
        assert_eq!(first.save(&mut reopened).unwrap(), older_id);
        let updated = second.list_recent().unwrap();
        assert_eq!(updated[0].id, older_id);
        assert_eq!(updated[0].project.as_ref().unwrap().name, "first");
        assert!(second.load(&updated[0].id).is_err());
        assert_eq!(second.list().unwrap().len(), 6);
    }

    #[test]
    fn simultaneous_continuations_preserve_both_histories() {
        let scratch = Scratch::new();
        let store = scratch.store(b"/workspace");
        let first = exchange("First question", "First reply");
        let mut transcript = Transcript {
            messages: vec![first.clone()],
            ..Transcript::default()
        };
        store.save(&mut transcript).unwrap();
        let id = store.list().unwrap()[0].id.clone();
        let barrier = Barrier::new(2);
        thread::scope(|scope| {
            for reply in ["left reply", "right reply"] {
                let mut continuation = store.load(&id).unwrap();
                let store = &store;
                let barrier = &barrier;
                scope.spawn(move || {
                    continuation.messages.push(exchange("Followup", reply));
                    barrier.wait();
                    store.save(&mut continuation).unwrap();
                });
            }
        });

        let sessions = store.list().unwrap();
        assert_eq!(sessions.len(), 2);
        assert!(sessions.iter().any(|session| session.id == id));
        let mut replies: Vec<_> = sessions
            .iter()
            .map(|session| {
                let transcript = store.load(&session.id).unwrap();
                assert_eq!(transcript.messages.len(), 2);
                assert_eq!(transcript.messages[0], first);
                transcript.messages[1].reply.clone().unwrap()
            })
            .collect();
        replies.sort();
        assert_eq!(replies, ["left reply", "right reply"]);
    }
}
