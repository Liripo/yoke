mod file_tools;
mod files;
mod shell;

use std::{io, path::PathBuf, sync::Arc};

use clap::ValueEnum;
use rig_core::completion::ToolDefinition;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::conversation::approvals::ApprovalRelay;
use file_tools::FileTool;
use files::WorkspaceFiles;

pub(crate) struct ToolResult {
    text: String,
    pub(crate) is_error: bool,
}

impl ToolResult {
    pub(crate) fn success(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    pub(crate) fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }

    pub(crate) fn text(self) -> String {
        self.text
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum Permissions {
    #[default]
    ReadOnly,
    WorkspaceWrite,
    FullAccess,
}

pub(crate) struct ToolSet {
    files: Arc<WorkspaceFiles>,
    file_tools: &'static [FileTool],
    shell: Option<shell::Shell>,
}

impl ToolSet {
    pub(crate) fn new(
        scope: Permissions,
        workspace: PathBuf,
        interactive: bool,
    ) -> io::Result<Self> {
        let workspace = Arc::new(workspace);
        let shell = match scope {
            Permissions::FullAccess => Some(shell::Shell::new(workspace.clone(), false)),
            Permissions::WorkspaceWrite if interactive => {
                Some(shell::Shell::new(workspace.clone(), true))
            }
            _ => None,
        };
        Ok(Self {
            files: Arc::new(WorkspaceFiles::new((*workspace).clone(), scope)?),
            file_tools: FileTool::allowed(scope),
            shell,
        })
    }

    pub(crate) fn definitions(&self) -> Vec<ToolDefinition> {
        let mut definitions: Vec<_> = self
            .file_tools
            .iter()
            .map(|tool| tool.definition())
            .collect();
        if let Some(shell) = &self.shell {
            definitions.push(shell.definition());
        }
        definitions
    }

    pub(crate) async fn call(
        &self,
        name: &str,
        arguments: Value,
        approval: Option<(&str, &ApprovalRelay)>,
        cancellation: &CancellationToken,
    ) -> ToolResult {
        if cancellation.is_cancelled() {
            return ToolResult::error("Tool call cancelled.");
        }
        if name == "shell"
            && let Some(shell) = &self.shell
        {
            return shell.call(arguments, approval, cancellation).await;
        }
        match self.file_tools.iter().find(|tool| tool.name() == name) {
            Some(tool) => tool.call(self.files.clone(), arguments).await,
            None => ToolResult::error(format!(
                "Tool {name:?} is blocked by the active permissions."
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum InteractivePermissions {
    #[default]
    Ask,
    ApproveForMe,
    FullAccess,
    ReadOnly,
}

impl InteractivePermissions {
    pub(crate) fn scope(self) -> Permissions {
        match self {
            Self::Ask | Self::ApproveForMe => Permissions::WorkspaceWrite,
            Self::FullAccess => Permissions::FullAccess,
            Self::ReadOnly => Permissions::ReadOnly,
        }
    }
}
