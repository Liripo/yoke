use std::{
    collections::BTreeSet,
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use nsh_core::prelude::JsObject;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{ContextUsage, Project};

#[derive(JsObject)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
}

#[derive(JsObject)]
pub struct RecentSession {
    pub id: String,
    pub title: String,
    pub project: Project,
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
    pub reply: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub context: Option<ContextUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[prop(skip_none)]
    pub completed_at_ms: Option<u64>,
}

#[derive(JsObject)]
pub struct OpenedSession {
    pub messages: Vec<Exchange>,
}

#[derive(Default)]
pub(super) struct Transcript {
    pub messages: Vec<Exchange>,
    saved: Option<SavedSession>,
    project_generation: Option<i64>,
}

struct SavedSession {
    id: String,
    revision: i64,
}

pub(super) struct SessionStore<'a> {
    path: PathBuf,
    workspace: &'a [u8],
}

impl<'a> SessionStore<'a> {
    pub(super) fn for_workspace(cwd: &'a Path) -> Result<Self> {
        let home = env::home_dir()
            .filter(|home| !home.as_os_str().is_empty())
            .context("找不到用户主目录。")?;
        Ok(Self {
            path: home.join(".yoke/sessions.sqlite3"),
            workspace: cwd.as_os_str().as_encoded_bytes(),
        })
    }

    pub(super) fn list(&self) -> Result<Vec<SessionSummary>> {
        let Some(mut database) = self.open_existing()? else {
            return Ok(Vec::new());
        };
        let snapshot = database.transaction()?;
        if self
            .lifecycle(&snapshot)?
            .is_some_and(|(state, _)| state != "active")
        {
            return Ok(Vec::new());
        }
        let mut statement = snapshot.prepare(
            "SELECT id, title FROM sessions WHERE workspace = ?1 ORDER BY revision DESC",
        )?;
        let sessions = statement.query_map([self.workspace], |row| {
            Ok(SessionSummary {
                id: row.get(0)?,
                title: row.get(1)?,
            })
        })?;
        Ok(sessions.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn list_recent(&self) -> Result<Vec<RecentSession>> {
        const LIMIT: usize = 10;
        let Some(mut database) = self.open_existing()? else {
            return Ok(Vec::new());
        };
        let snapshot = database.transaction()?;
        let eligible = if table_exists(&snapshot, "project_lifecycle")? {
            "WHERE NOT EXISTS (
                SELECT 1 FROM project_lifecycle
                WHERE project_lifecycle.workspace = sessions.workspace AND state != 'active'
            )"
        } else {
            ""
        };
        let mut statement = snapshot.prepare(&format!(
            "SELECT id, title, workspace, CASE WHEN json_valid(messages)
                THEN json_extract(messages, '$[#-1].completed_at_ms') END
             FROM sessions {eligible} ORDER BY revision DESC, rowid DESC"
        ))?;
        let mut rows = statement.query([])?;
        let mut sessions = Vec::new();
        while sessions.len() < LIMIT {
            let Some(row) = rows.next()? else {
                break;
            };
            if let Ok(path) = String::from_utf8(row.get(2)?) {
                sessions.push(RecentSession {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    project: Project::for_directory(Path::new(&path)),
                    updated_at_ms: row
                        .get::<_, Option<i64>>(3)?
                        .and_then(|ms| u64::try_from(ms).ok()),
                });
            }
        }
        Ok(sessions)
    }

    pub(super) fn register_project(&self, adding: bool) -> Result<()> {
        let mut database = self.open_for_write()?;
        let transaction = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match self.lifecycle(&transaction)? {
            Some((state, _)) if state == "deleted" && adding => {
                transaction.execute(
                    "UPDATE project_lifecycle SET state = 'active' WHERE workspace = ?1",
                    [self.workspace],
                )?;
            }
            lifecycle => {
                active_generation(lifecycle)?;
            }
        }
        self.insert_project(&transaction)?;
        transaction.commit()?;
        Ok(())
    }

    pub(super) fn project_catalog(&self, launch: Option<&Path>) -> Result<ProjectCatalog> {
        let mut active: BTreeSet<PathBuf> = launch.map(Path::to_owned).into_iter().collect();
        let mut archived = Vec::new();
        if let Some(mut database) = self.open_existing()? {
            let snapshot = database.transaction()?;
            let query = if table_exists(&snapshot, "projects")? {
                "SELECT workspace FROM projects UNION SELECT workspace FROM sessions"
            } else {
                "SELECT DISTINCT workspace FROM sessions"
            };
            let mut statement = snapshot.prepare(query)?;
            for workspace in statement.query_map([], |row| row.get::<_, Vec<u8>>(0))? {
                if let Ok(path) = String::from_utf8(workspace?) {
                    active.insert(PathBuf::from(path));
                }
            }
            if table_exists(&snapshot, "project_lifecycle")? {
                let mut statement = snapshot.prepare(
                    "SELECT workspace, state, CASE WHEN state = 'archived' THEN (
                        SELECT COUNT(*) FROM sessions WHERE sessions.workspace = lifecycle.workspace
                    ) ELSE 0 END, generation
                     FROM project_lifecycle AS lifecycle WHERE state != 'active' ORDER BY workspace",
                )?;
                let mut rows = statement.query([])?;
                while let Some(row) = rows.next()? {
                    if let Ok(path) = String::from_utf8(row.get(0)?) {
                        let path = Path::new(&path);
                        active.remove(path);
                        if row.get::<_, String>(1)? == "archived" {
                            archived.push(ArchivedProject {
                                project: Project::for_directory(path),
                                chat_count: u64::try_from(row.get::<_, i64>(2)?)?,
                                generation: row.get(3)?,
                            });
                        }
                    }
                }
            }
        }
        Ok(ProjectCatalog {
            active: active
                .iter()
                .map(|path| Project::for_directory(path))
                .collect(),
            archived,
        })
    }

    pub(super) fn set_project_archived(&self, archived: bool, is_launch: bool) -> Result<()> {
        let mut database = self.open_for_write()?;
        let transaction = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if archived {
            if let Some((state, _)) = self.lifecycle(&transaction)? {
                if state == "archived" {
                    return Ok(());
                }
                ensure!(state != "deleted", "项目已删除。");
            }
            let known: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE workspace = ?1)
                     OR EXISTS(SELECT 1 FROM sessions WHERE workspace = ?1)",
                [self.workspace],
                |row| row.get(0),
            )?;
            ensure!(is_launch || known, "找不到项目。");
            self.insert_project(&transaction)?;
            transaction.execute(
                "INSERT INTO project_lifecycle (workspace, state, generation)
                 VALUES (?1, 'archived', 0)
                 ON CONFLICT(workspace) DO UPDATE SET state = 'archived'",
                [self.workspace],
            )?;
        } else {
            let restored = transaction.execute(
                "UPDATE project_lifecycle SET state = 'active'
                 WHERE workspace = ?1 AND state = 'archived'",
                [self.workspace],
            )?;
            ensure!(restored == 1, "找不到已归档的项目。");
        }
        transaction.commit()?;
        Ok(())
    }

    pub(super) fn delete_archived_project(
        &self,
        expected_chats: u64,
        expected_generation: i64,
    ) -> Result<()> {
        let mut database = self.open_for_write()?;
        let transaction = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, generation) = self
            .lifecycle(&transaction)?
            .context("找不到已归档的项目。")?;
        ensure!(state == "archived", "只能永久删除已归档的项目。");
        ensure!(
            generation == expected_generation,
            "项目记录已变化。请刷新列表后重新确认。"
        );
        let count: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM sessions WHERE workspace = ?1",
            [self.workspace],
            |row| row.get(0),
        )?;
        ensure!(
            u64::try_from(count)? == expected_chats,
            "项目会话数量已变化。请刷新列表后重新确认。"
        );
        transaction.execute(
            "DELETE FROM sessions WHERE workspace = ?1",
            [self.workspace],
        )?;
        transaction.execute(
            "DELETE FROM projects WHERE workspace = ?1",
            [self.workspace],
        )?;
        transaction.execute(
            "UPDATE project_lifecycle SET state = 'deleted', generation = generation + 1
             WHERE workspace = ?1",
            [self.workspace],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(super) fn prepare_to_send(&self, transcript: &mut Transcript) -> Result<()> {
        let lifecycle = match self.open_existing()? {
            Some(database) => self.lifecycle(&database)?,
            None => None,
        };
        transcript.project_generation = Some(transcript.check_generation(lifecycle)?);
        Ok(())
    }

    pub(super) fn load(&self, id: &str) -> Result<Transcript> {
        let mut database = self.open_existing()?.context("找不到已保存的会话。")?;
        let snapshot = database.transaction()?;
        let generation = active_generation(self.lifecycle(&snapshot)?)?;
        let (revision, messages): (i64, String) = snapshot
            .query_row(
                "SELECT revision, messages FROM sessions WHERE workspace = ?1 AND id = ?2",
                params![self.workspace, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .context("找不到已保存的会话。")?;
        Ok(Transcript {
            messages: serde_json::from_str(&messages).context("读取已保存的消息")?,
            project_generation: Some(generation),
            saved: Some(SavedSession {
                id: id.into(),
                revision,
            }),
        })
    }

    pub(super) fn save(&self, transcript: &mut Transcript) -> Result<String> {
        let first = transcript
            .messages
            .first()
            .context("会话中没有已完成的消息。")?;
        let messages = serde_json::to_string(&transcript.messages)?;
        let mut database = self.open_for_write()?;
        let transaction = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let generation = transcript.check_generation(self.lifecycle(&transaction)?)?;
        let revision: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(revision), 0) + 1 FROM sessions",
            [],
            |row| row.get(0),
        )?;
        // Concurrent continuations may fork, but a deleted chat may not.
        if let Some(saved) = &transcript.saved {
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE workspace = ?1 AND id = ?2)",
                params![self.workspace, saved.id],
                |row| row.get(0),
            )?;
            ensure!(exists, "已保存的会话已删除。请开始新的会话。");
        }
        let id = match &transcript.saved {
            Some(saved)
                if transaction.execute(
                    "UPDATE sessions SET messages = ?1, revision = ?2
                 WHERE workspace = ?3 AND id = ?4 AND revision = ?5",
                    params![messages, revision, self.workspace, saved.id, saved.revision],
                )? == 1 =>
            {
                saved.id.clone()
            }
            _ => transaction.query_row(
                "INSERT INTO sessions (id, workspace, title, messages, revision)
                 VALUES (lower(hex(randomblob(16))), ?1, ?2, ?3, ?4) RETURNING id",
                params![self.workspace, title(&first.prompt), messages, revision],
                |row| row.get(0),
            )?,
        };
        transaction.commit()?;
        transcript.project_generation = Some(generation);
        transcript.saved = Some(SavedSession {
            id: id.clone(),
            revision,
        });
        Ok(id)
    }

    fn lifecycle(&self, database: &Connection) -> Result<Option<(String, i64)>> {
        if !table_exists(database, "project_lifecycle")? {
            return Ok(None);
        }
        Ok(database
            .query_row(
                "SELECT state, generation FROM project_lifecycle WHERE workspace = ?1",
                [self.workspace],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    fn insert_project(&self, database: &Connection) -> Result<()> {
        database.execute(
            "INSERT OR IGNORE INTO projects (workspace) VALUES (?1)",
            [self.workspace],
        )?;
        Ok(())
    }

    fn open_existing(&self) -> Result<Option<Connection>> {
        match fs::metadata(&self.path) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let database = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        database.busy_timeout(Duration::from_secs(1))?;
        Ok(table_exists(&database, "sessions")?.then_some(database))
    }

    fn open_for_write(&self) -> Result<Connection> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&self.path) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let database = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        database.busy_timeout(Duration::from_secs(1))?;
        database.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                workspace BLOB NOT NULL,
                title TEXT NOT NULL,
                messages TEXT NOT NULL,
                revision INTEGER NOT NULL
            ) STRICT;
            CREATE INDEX IF NOT EXISTS sessions_workspace_revision
            ON sessions(workspace, revision DESC);
            CREATE INDEX IF NOT EXISTS sessions_revision ON sessions(revision);
            CREATE TABLE IF NOT EXISTS projects (workspace BLOB PRIMARY KEY) STRICT;
            CREATE TABLE IF NOT EXISTS project_lifecycle (
                workspace BLOB PRIMARY KEY,
                state TEXT NOT NULL CHECK (state IN ('active', 'archived', 'deleted')),
                generation INTEGER NOT NULL
            ) STRICT;",
        )?;
        Ok(database)
    }
}

impl Transcript {
    fn check_generation(&self, lifecycle: Option<(String, i64)>) -> Result<i64> {
        let generation = active_generation(lifecycle)?;
        ensure!(
            self.project_generation
                .is_none_or(|previous| previous == generation),
            "项目已重新添加。请开始新的会话。"
        );
        Ok(generation)
    }
}

fn active_generation(lifecycle: Option<(String, i64)>) -> Result<i64> {
    match lifecycle {
        Some((state, _)) if state == "archived" => bail!("项目已归档。请先恢复项目。"),
        Some((state, _)) if state == "deleted" => bail!("项目已删除。请重新添加项目。"),
        Some((_, generation)) => Ok(generation),
        None => Ok(0),
    }
}

fn table_exists(database: &Connection, table: &str) -> Result<bool> {
    Ok(database.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn title(prompt: &str) -> String {
    let title: String = prompt
        .split_whitespace()
        .flat_map(|word| word.chars().chain([' ']))
        .take(80)
        .collect();
    if title.is_empty() {
        "会话".into()
    } else {
        title.trim_end().into()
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
                path: self.0.join(".yoke/sessions.sqlite3"),
                workspace,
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
            reply: reply.into(),
            context: None,
            completed_at_ms: None,
        }
    }

    #[test]
    fn lists_registered_projects_and_workspaces_from_older_databases_once() {
        let scratch = Scratch::new();
        let previous = scratch.store(b"/previous");
        let registered = scratch.store(b"/registered");
        assert!(registered.project_catalog(None).unwrap().active.is_empty());

        fs::create_dir_all(previous.path.parent().unwrap()).unwrap();
        let legacy = Connection::open(&previous.path).unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE sessions (
                id TEXT PRIMARY KEY, workspace BLOB NOT NULL, title TEXT NOT NULL,
                messages TEXT NOT NULL, revision INTEGER NOT NULL
            ) STRICT;",
            )
            .unwrap();
        let first = exchange("Earlier question", "Earlier answer");
        legacy
            .execute(
                "INSERT INTO sessions VALUES ('legacy', ?1, ?2, ?3, 1)",
                params![
                    previous.workspace,
                    first.prompt,
                    serde_json::to_string(&[first.clone()]).unwrap()
                ],
            )
            .unwrap();
        drop(legacy);
        assert_eq!(previous.load("legacy").unwrap().messages, [first]);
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
        assert!(!project.path.exists());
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
        assert!(!store.path.exists());
        let first = exchange("/skill explain What\n  changed?", "Some changes.");
        let mut transcript = Transcript {
            messages: vec![first.clone()],
            ..Transcript::default()
        };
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
        let followup = Exchange {
            context: Some(ContextUsage {
                used_tokens: 1_234,
                window_tokens: Some(32_768),
            }),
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
            let mode = fs::metadata(&store.path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn lists_ten_recent_sessions_across_workspaces_and_opens_each_in_its_own_workspace() {
        let scratch = Scratch::new();
        let first = scratch.store(b"/first");
        let second = scratch.store(b"/second");
        assert!(first.list_recent().unwrap().is_empty());
        assert!(!first.path.exists());

        let database = first.open_for_write().unwrap();
        database
            .execute("DROP INDEX sessions_revision", [])
            .unwrap();
        let legacy_messages = vec![exchange("Legacy question", "Legacy reply")];
        let messages = serde_json::to_string(&legacy_messages).unwrap();
        for (id, workspace) in [
            ("legacy-first", first.workspace),
            ("legacy-second", second.workspace),
        ] {
            database
                .execute(
                    "INSERT INTO sessions (id, workspace, title, messages, revision)
                     VALUES (?1, ?2, 'Legacy question', ?3, 7)",
                    params![id, workspace, messages],
                )
                .unwrap();
        }
        drop(database);
        let legacy = first.list_recent().unwrap();
        assert_eq!(legacy[0].id, "legacy-second");
        assert_eq!(legacy[1].id, "legacy-first");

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
            assert_eq!(session.project.path.as_bytes(), workspace);
            let store = scratch.store(session.project.path.as_bytes());
            assert_eq!(store.load(&session.id).unwrap().messages[0].prompt, prompt);
        }

        let mut reopened = first.load("legacy-first").unwrap();
        reopened.messages.push(exchange("Followup", "New reply"));
        assert_eq!(first.save(&mut reopened).unwrap(), "legacy-first");
        let updated = second.list_recent().unwrap();
        assert_eq!(updated[0].id, "legacy-first");
        assert_eq!(updated[0].project.name, "first");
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
                transcript.messages[1].reply.clone()
            })
            .collect();
        replies.sort();
        assert_eq!(replies, ["left reply", "right reply"]);
    }
}
