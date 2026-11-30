use async_trait::async_trait;
use clap::ValueEnum;
use openhuman_embed::config::SecurityMode;
use openhuman_embed::{
    Access, AgentDefinitionSpec, ApprovalDecision, ApprovalHandler, PendingApproval, RuntimeConfig,
    SandboxModeSpec, TrustedAccess,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum Permissions {
    #[default]
    ReadOnly,
    WorkspaceWrite,
    FullAccess,
}

impl Permissions {
    pub fn configure(self, config: &mut RuntimeConfig) {
        config.security.mode = SecurityMode::Enforce;
        config.autonomy.enabled = true;
        config.autonomy.workspace_only = self != Self::FullAccess;
        config.sandbox.enabled = Some(true);
    }

    pub fn access(self, work_dir: &std::path::Path) -> Access {
        match self {
            Self::ReadOnly => Access::readonly().approval_gate(false),
            Self::WorkspaceWrite => Access::full(),
            Self::FullAccess => {
                let access = Access::full();
                match work_dir.ancestors().last() {
                    Some(root) => access.trust(root.to_string_lossy(), TrustedAccess::ReadWrite),
                    None => access,
                }
            }
        }
    }

    pub fn definition(self) -> AgentDefinitionSpec {
        let sandbox = match self {
            Self::ReadOnly => SandboxModeSpec::ReadOnly,
            Self::WorkspaceWrite => SandboxModeSpec::Sandboxed,
            Self::FullAccess => SandboxModeSpec::None,
        };
        AgentDefinitionSpec::new().sandbox(sandbox)
    }
}

pub struct NonInteractiveApprovals;

#[async_trait]
impl ApprovalHandler for NonInteractiveApprovals {
    async fn decide(&self, _request: &PendingApproval) -> ApprovalDecision {
        ApprovalDecision::Deny
    }
}

#[cfg(unix)]
pub(crate) fn protect_workspace_writes(
    spec: openhuman_embed::AgentSpec,
    permissions: Permissions,
    work_dir: std::path::PathBuf,
) -> openhuman_embed::AgentSpec {
    use openhuman_embed::seams::ToolHookDecision;

    if permissions != Permissions::WorkspaceWrite {
        return spec;
    }

    spec.can_use_tool(move |call| {
        let cwd = call.cwd.as_deref().unwrap_or(&work_dir);
        let decision = match check_write_targets(cwd, call) {
            Ok(()) => ToolHookDecision::default(),
            Err(error) => ToolHookDecision::deny(error.to_string()),
        };
        Box::pin(std::future::ready(decision))
    })
}

#[cfg(unix)]
fn check_write_targets(
    work_dir: &std::path::Path,
    call: &openhuman_embed::seams::ToolHookContext,
) -> anyhow::Result<()> {
    use std::{fs, os::unix::fs::MetadataExt};

    let check = |path: &str| {
        let target = work_dir.join(openhuman_core::config::expand_tilde(path));
        if let Ok(resolved) = target.canonicalize()
            && resolved.starts_with(work_dir)
        {
            let metadata = fs::metadata(resolved)?;
            anyhow::ensure!(
                !metadata.is_file() || metadata.nlink() == 1,
                "Refusing to update a hard-linked file in workspace-write mode"
            );
        }
        Ok(())
    };

    let path = call.arguments.get("path").and_then(|value| value.as_str());
    match call.tool_name.as_str() {
        "file_write" | "edit" => {
            if let Some(path) = path {
                check(path)?;
            }
        }
        "apply_patch" => {
            if let Some(edits) = call
                .arguments
                .get("edits")
                .and_then(|value| value.as_array())
            {
                for edit in edits {
                    if let Some(path) = edit.get("path").and_then(|value| value.as_str()).or(path) {
                        check(path)?;
                    }
                }
            }
        }
        "csv_export" => {
            if let Some(filename) = call
                .arguments
                .get("filename")
                .and_then(|value| value.as_str())
            {
                check(&format!("exports/{filename}"))?;
            }
        }
        _ => {}
    }
    Ok(())
}
