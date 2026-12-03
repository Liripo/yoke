mod file_tools;
mod files;
mod review;
mod shell;
#[cfg(unix)]
mod shell_safety;

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use clap::ValueEnum;
use rig_core::{
    Model, completion::ToolDefinition, providers::openai::responses_api::wire::Responses,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::conversation::approvals::ApprovalRelay;
use file_tools::FileTool;
use files::WorkspaceFiles;
use review::{ReviewAction, ReviewDecision};
use shell::Shell;
pub(crate) use shell::ShellPolicy;

pub(crate) struct ToolResult {
    text: String,
    pub(crate) outcome: ToolOutcome,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolOutcome {
    Completed,
    Failed,
    Denied,
}

impl ToolResult {
    pub(crate) fn success(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            outcome: ToolOutcome::Completed,
        }
    }

    pub(crate) fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            outcome: ToolOutcome::Failed,
        }
    }

    fn denied(text: String) -> Self {
        Self {
            text,
            outcome: ToolOutcome::Denied,
        }
    }

    pub(crate) fn text(self) -> String {
        self.text
    }
}

pub(crate) type ToolProgress<'a> = dyn FnMut(crate::agent::ToolStage) + Send + 'a;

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
    shell: Option<Shell>,
    approve_file_writes: bool,
}

pub(crate) enum ToolPolicy {
    Exec(Permissions),
    Interactive(InteractivePermissions),
}

#[derive(serde::Deserialize, PartialEq, Eq)]
pub(crate) struct CommandRule {
    pub(crate) scope: ShellPolicy,
    pub(crate) prefix: Vec<String>,
}

pub(crate) enum CommandApproval {
    Prefix {
        commands: Vec<Vec<String>>,
        candidates: Vec<Vec<String>>,
        scope: ShellPolicy,
    },
    Exact(CommandRule),
}

pub(crate) struct ToolApproval<'a> {
    pub agent_id: &'a str,
    pub relay: &'a ApprovalRelay,
    pub reviewer: Option<(&'a Model<Responses>, &'a str)>,
}

impl ToolApproval<'_> {
    async fn authorize(
        &self,
        tool: &str,
        workspace: &Path,
        action: ReviewAction<'_>,
        command: Option<CommandApproval>,
        summary: String,
        cancellation: &CancellationToken,
        progress: &mut ToolProgress<'_>,
    ) -> Result<(), ToolResult> {
        if let Some((model, user_request)) = self.reviewer {
            progress(crate::agent::ToolStage::Reviewing);
            return match review::review(model, user_request, workspace, action, cancellation).await
            {
                ReviewDecision::Allow if !cancellation.is_cancelled() => Ok(()),
                ReviewDecision::Allow => Err(ToolResult::error("Tool call cancelled.")),
                ReviewDecision::Deny(reason) => Err(ToolResult::denied(format!(
                    "Automatic review denied the operation: {reason}"
                ))),
                ReviewDecision::Unavailable(reason) => Err(ToolResult::error(format!(
                    "Automatic review could not be completed. The operation did not run: {reason}"
                ))),
            };
        }
        let approved = if let Some(command) = command {
            self.relay
                .approve_command(self.agent_id, workspace, command, summary)
                .await
                .map_err(|error| {
                    ToolResult::error(format!("Could not save the command approval: {error:#}"))
                })?
        } else {
            self.relay.approve(self.agent_id, tool, summary).await
        };
        if approved && !cancellation.is_cancelled() {
            Ok(())
        } else {
            Err(ToolResult::denied(format!("{tool} operation refused.")))
        }
    }
}

impl ToolSet {
    pub(crate) fn new(policy: ToolPolicy, workspace: PathBuf) -> io::Result<Self> {
        let (scope, mode) = match policy {
            ToolPolicy::Exec(scope) => (scope, None),
            ToolPolicy::Interactive(mode) => (mode.scope(), Some(mode)),
        };
        let workspace = Arc::new(workspace);
        let shell_policy = match (scope, mode) {
            (Permissions::FullAccess, _) => Some(ShellPolicy::FullAccess),
            (Permissions::WorkspaceWrite, Some(_)) => Some(ShellPolicy::Workspace),
            (Permissions::ReadOnly, Some(_)) => Some(ShellPolicy::ReadOnly),
            (_, None) => None,
        };
        let approve_file_writes = mode.is_some() && scope != Permissions::FullAccess;
        Ok(Self {
            files: Arc::new(WorkspaceFiles::new((*workspace).clone(), scope)?),
            file_tools: FileTool::allowed(scope, approve_file_writes),
            shell: shell_policy.map(|policy| Shell::new(workspace, policy, mode)),
            approve_file_writes,
        })
    }

    pub(crate) fn workspace(&self) -> &std::path::Path {
        self.files.root()
    }

    pub(crate) fn definitions(&self) -> Vec<ToolDefinition> {
        let mut definitions: Vec<_> = self
            .file_tools
            .iter()
            .map(|tool| tool.definition(self.files.scope(), self.approve_file_writes))
            .collect();
        if let Some(shell) = &self.shell {
            definitions.push(shell.definition());
        }
        definitions
    }

    pub(crate) fn shell_approval_instructions(&self) -> Option<String> {
        self.shell.as_ref().and_then(Shell::approval_instructions)
    }

    pub(crate) async fn call(
        &self,
        name: &str,
        arguments: Value,
        approval: Option<&ToolApproval<'_>>,
        cancellation: &CancellationToken,
        progress: &mut ToolProgress<'_>,
    ) -> ToolResult {
        if cancellation.is_cancelled() {
            return ToolResult::error("Tool call cancelled.");
        }
        if name == "shell"
            && let Some(shell) = &self.shell
        {
            return shell
                .call(arguments, approval, cancellation, progress)
                .await;
        }
        match self.file_tools.iter().find(|tool| tool.name() == name) {
            Some(tool) => {
                let approval = approval.filter(|_| self.approve_file_writes);
                tool.call(
                    self.files.clone(),
                    arguments,
                    approval,
                    cancellation,
                    progress,
                )
                .await
            }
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
    Workspace,
    Untrusted,
}

impl InteractivePermissions {
    pub(crate) fn scope(self) -> Permissions {
        match self {
            Self::Ask | Self::ApproveForMe | Self::Workspace | Self::Untrusted => {
                Permissions::WorkspaceWrite
            }
            Self::FullAccess => Permissions::FullAccess,
            Self::ReadOnly => Permissions::ReadOnly,
        }
    }
}
