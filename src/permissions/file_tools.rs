use std::{collections::BTreeMap, io, path::Path, sync::Arc};

use anyhow::{Context, Result, ensure};
use rig_core::completion::{ToolDefinition, message::ToolName};
use rig_tools::{MAX_BYTES, Replacement, SearchArgs, edit, find, render};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    Permissions, ToolApproval, ToolProgress, ToolResult,
    files::{ApprovedWrite, WorkspaceFiles},
    review::ReviewAction,
};

#[derive(Clone, Copy)]
pub(super) enum FileTool {
    Read,
    List,
    Glob,
    Grep,
    Write,
    Edit,
    Patch,
    Csv,
}

enum FileAction {
    Complete(String),
    NeedsApproval(ApprovedWrite, String),
}

impl FileTool {
    pub(super) fn allowed(scope: Permissions, approve_file_writes: bool) -> &'static [Self] {
        use FileTool::*;
        match scope {
            Permissions::ReadOnly if approve_file_writes => &[Read, List, Glob, Grep, Write],
            Permissions::ReadOnly => &[Read, List, Glob, Grep],
            _ => &[Read, List, Glob, Grep, Write, Edit, Patch, Csv],
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Read => "file_read",
            Self::List => "list",
            Self::Glob => "glob",
            Self::Grep => "grep",
            Self::Write => "file_write",
            Self::Edit => "edit",
            Self::Patch => "apply_patch",
            Self::Csv => "csv_export",
        }
    }

    pub(super) fn definition(
        self,
        scope: Permissions,
        approve_file_writes: bool,
    ) -> ToolDefinition {
        let path =
            json!({"type": "string", "description": "Path relative to the working directory"});
        let readable_path = json!({
            "type": "string",
            "description": "Workspace-relative path or absolute path in an enabled skill directory"
        });
        let pattern = json!({"type": "string"});
        let text = json!({"type": "string"});
        let edit = json!({
            "path": path, "old_string": text, "new_string": text, "replace_all": {"type": "boolean"}
        });
        let (description, properties, required): (_, _, &[&str]) = match self {
            Self::Read => (
                "Read a text file in the workspace or an enabled skill directory. Use the reported byte offset to continue.",
                json!({"path":readable_path,"offset":{"type":"integer","minimum":0}}),
                &["path"],
            ),
            Self::List => (
                "List the entries in a workspace directory or an enabled skill directory.",
                json!({"path":readable_path}),
                &[],
            ),
            Self::Glob => (
                "Find files by glob.",
                json!({"path":path,"pattern":pattern,"max_results":{"type":"integer","minimum":1}}),
                &["pattern"],
            ),
            Self::Grep => (
                "Find lines matching a regular expression.",
                json!({"path":path,"pattern":pattern,"case_insensitive":{"type":"boolean"},"max_matches":{"type":"integer","minimum":1}}),
                &["pattern"],
            ),
            Self::Write => (
                if scope == Permissions::ReadOnly {
                    "Create or replace a text file with approval."
                } else if approve_file_writes {
                    "Create or replace a text file. A write outside the workspace requires separate approval."
                } else {
                    "Create or replace a text file."
                },
                json!({"path":path,"content":text}),
                &["path", "content"],
            ),
            Self::Edit => (
                "Replace text in an existing file. Supply enough context for a unique match.",
                edit.clone(),
                &["path", "old_string", "new_string"],
            ),
            Self::Patch => (
                "Apply ordered edits across files. An empty old_string creates a missing file.",
                json!({"path":path,"edits":{"type":"array","items":{"type":"object","properties":edit,"required":["old_string","new_string"]}}}),
                &["edits"],
            ),
            Self::Csv => (
                "Export a JSON array of objects to a file under exports/.",
                json!({"data":text,"filename":text,"columns":{"type":"array","items":text}}),
                &["data", "filename"],
            ),
        };
        ToolDefinition::new(
            ToolName::new(self.name()).expect("local tool names are nonempty"),
            description,
            json!({"type": "object", "properties": properties, "required": required}),
        )
    }

    pub(super) async fn call(
        self,
        files: Arc<WorkspaceFiles>,
        args: Value,
        approval: Option<&ToolApproval<'_>>,
        cancellation: &CancellationToken,
        progress: &mut ToolProgress<'_>,
    ) -> ToolResult {
        let ask = approval.is_some();
        if !ask || !matches!(self, Self::Write) {
            progress(crate::agent::ToolStage::Running);
        }
        let worker_files = files.clone();
        let action = tokio::task::spawn_blocking(move || -> Result<FileAction> {
            let files = worker_files;
            if ask && matches!(self, Self::Write) {
                let path = files.path(string(&args, "path")?);
                if let Some(target) = files.prepare_approved_write(&path)? {
                    let content = string(&args, "content")?.to_owned();
                    return Ok(FileAction::NeedsApproval(target, content));
                }
            }
            self.execute(&files, args).map(FileAction::Complete)
        })
        .await;
        let (target, content) = match action {
            Ok(Ok(FileAction::Complete(text))) => return ToolResult::success(text),
            Ok(Ok(FileAction::NeedsApproval(target, content))) => (target, content),
            Ok(Err(error)) => return ToolResult::error(format!("{error:#}")),
            Err(_) => return ToolResult::error("File tool stopped unexpectedly."),
        };
        let Some(approval) = approval else {
            return ToolResult::error("External write refused: approval unavailable.");
        };
        let path = target.path();
        let (operation, action) = match target.existing_bytes() {
            Some(existing_bytes) => (
                "覆盖文件",
                ReviewAction::ExternalFileReplace {
                    path,
                    content: &content,
                    existing_bytes,
                },
            ),
            None => (
                "创建文件",
                ReviewAction::ExternalFileCreate {
                    path,
                    content: &content,
                },
            ),
        };
        let summary = format!("{operation}\n{path:?}");
        if let Err(error) = approval
            .authorize(
                self.name(),
                files.root(),
                action,
                None,
                summary,
                cancellation,
                progress,
            )
            .await
        {
            return error;
        }
        progress(crate::agent::ToolStage::Running);
        let cancellation = cancellation.clone();
        match tokio::task::spawn_blocking(move || {
            ensure!(!cancellation.is_cancelled(), "Tool call cancelled.");
            Ok(target.write(content.as_bytes())?)
        })
        .await
        {
            Ok(Ok(text)) => ToolResult::success(text),
            Ok(Err(error)) => ToolResult::error(format!("{error:#}")),
            Err(_) => ToolResult::error("File tool stopped unexpectedly."),
        }
    }

    fn execute(self, files: &WorkspaceFiles, args: Value) -> Result<String> {
        use rig_tools::workspace::Workspace;
        let path = || files.path(args.get("path").and_then(Value::as_str).unwrap_or("."));
        match self {
            Self::Read | Self::List => {
                let listing = matches!(self, Self::List);
                let path = if listing {
                    path()
                } else {
                    files.path(string(&args, "path")?)
                };
                let skill_files;
                let (files, path) = if files.scope() != Permissions::FullAccess
                    && let Some((directory, relative)) =
                        crate::skills::external_skill_path(files.root(), &path)?
                {
                    let (scope, path) = WorkspaceFiles::skill_scope(directory, &relative)?;
                    skill_files = scope;
                    (&skill_files, path)
                } else {
                    (files, path)
                };
                if listing {
                    return Ok(files.list(&path)?);
                }
                let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
                ensure!(
                    offset < rig_tools::MAX_FILE_BYTES,
                    "Byte offset is too large."
                );
                let end = offset + MAX_BYTES as u64;
                let contents = files.read(&path, end + 4)?;
                let start = usize::try_from(offset)?;
                let bytes = contents
                    .bytes
                    .get(start..)
                    .context("Byte offset is beyond the file.")?;
                let mut count = bytes.len().min(MAX_BYTES);
                if count < bytes.len() {
                    while count > 0 && bytes[count] & 0b1100_0000 == 0b1000_0000 {
                        count -= 1;
                    }
                }
                let mut text = String::from_utf8(bytes[..count].to_vec())
                    .context("File contents or byte offset are not valid UTF-8.")?;
                if offset + (count as u64) < contents.size {
                    text.push_str(&format!(
                        "\n[Truncated. Read again with offset {}.]",
                        offset + count as u64
                    ));
                }
                Ok(text)
            }
            Self::Glob | Self::Grep => {
                let pattern = string(&args, "pattern")?;
                let search = SearchArgs::new(pattern).in_path(path().to_string_lossy());
                if matches!(self, Self::Glob) {
                    let search = SearchArgs::new("")
                        .in_path(path().to_string_lossy())
                        .files()
                        .glob(pattern);
                    let mut result = find(files, &search)?;
                    result
                        .names
                        .truncate(limit(&args, "max_results", 500, rig_tools::MAX_FILES));
                    Ok(render(&result))
                } else {
                    let search =
                        if args.get("case_insensitive").and_then(Value::as_bool) == Some(true) {
                            SearchArgs {
                                pattern: format!("(?i){pattern}"),
                                ..search
                            }
                        } else {
                            search
                        };
                    let mut result = find(files, &search)?;
                    result.hits.truncate(limit(
                        &args,
                        "max_matches",
                        rig_tools::MAX_MATCHES,
                        rig_tools::MAX_MATCHES,
                    ));
                    Ok(render(&result))
                }
            }
            Self::Write => {
                let path = files.path(string(&args, "path")?);
                files.write(&path, string(&args, "content")?.as_bytes())?;
                Ok(format!("Wrote {}", path.display()))
            }
            Self::Edit => {
                let change: Change = serde_json::from_value(args)?;
                ensure!(
                    !change.old_string.is_empty(),
                    "old_string must contain text."
                );
                apply(files, None, vec![change])
            }
            Self::Patch => {
                let patch: Patch = serde_json::from_value(args)?;
                apply(files, patch.path.as_deref(), patch.edits)
            }
            Self::Csv => csv(files, serde_json::from_value(args)?),
        }
    }
}

fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("Expected a string for {key}."))
}

fn limit(args: &Value, key: &str, default: usize, max: usize) -> usize {
    args.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(default)
        .clamp(1, max)
}

#[derive(Deserialize)]
struct Change {
    path: Option<String>,
    old_string: String,
    new_string: String,
    #[serde(default)]
    replace_all: bool,
}

#[derive(Deserialize)]
struct Patch {
    path: Option<String>,
    edits: Vec<Change>,
}

fn apply(files: &WorkspaceFiles, default_path: Option<&str>, edits: Vec<Change>) -> Result<String> {
    use rig_tools::workspace::Workspace;

    ensure!(!edits.is_empty(), "Provide at least one edit.");
    let mut pending = BTreeMap::new();
    for edit in edits {
        let path = files.path(
            edit.path
                .as_deref()
                .or(default_path)
                .context("Expected an edit path.")?,
        );
        files.check_write_path(&path)?;
        let current = match pending.remove(&path) {
            Some(text) => Some(text),
            None => match files.text(&path) {
                Ok(text) => Some(text),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            },
        };
        let next = if edit.old_string.is_empty() {
            ensure!(
                current.is_none(),
                "File already exists at {}",
                path.display()
            );
            edit.new_string
        } else {
            let text =
                current.with_context(|| format!("File does not exist at {}", path.display()))?;
            let replacement = Replacement::new(edit.old_string, edit.new_string);
            let replacement = if edit.replace_all {
                replacement.all()
            } else {
                replacement
            };
            edit::apply(&path.to_string_lossy(), &text, &[replacement])?.text
        };
        pending.insert(path, next);
    }
    for (path, content) in &pending {
        files.write(path, content.as_bytes())?;
    }
    Ok(format!("Updated {} file(s).", pending.len()))
}

#[derive(Deserialize)]
struct Csv {
    data: String,
    filename: String,
    columns: Option<Vec<String>>,
}

fn csv(files: &WorkspaceFiles, args: Csv) -> Result<String> {
    use rig_tools::workspace::Workspace;

    let filename = Path::new(&args.filename);
    ensure!(
        filename.file_name() == Some(filename.as_os_str()) && !args.filename.is_empty(),
        "Provide a CSV filename without a directory."
    );
    let rows: Vec<Map<String, Value>> = serde_json::from_str(&args.data)?;
    let columns = args.columns.unwrap_or_else(|| {
        rows.first()
            .into_iter()
            .flat_map(|row| row.keys().cloned())
            .collect()
    });
    ensure!(!columns.is_empty(), "Provide at least one column.");
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record(&columns)?;
    for row in rows {
        writer.write_record(columns.iter().map(|column| match row.get(column) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(value) => value.to_string(),
        }))?;
    }
    let path = files.path("exports").join(filename);
    files.write(&path, &writer.into_inner()?)?;
    Ok(format!("Wrote {}", path.display()))
}
