use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use openhuman_core::modules::security;
use openhuman_embed::{
    AgentProgress, AgentSpec, Provider, Runtime, RuntimeConfig, ServiceSet, StreamEvent,
    ToolGroups, TurnOutcome, Workspace,
};
use tinyinference_llm::providers::openai::OpenAiModel;

#[cfg(unix)]
use crate::permissions::protect_workspace_writes;
use crate::permissions::{NonInteractiveApprovals, Permissions};

pub struct AgentConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub work_dir: PathBuf,
}

pub struct Agent {
    agent: openhuman_embed::Agent,
    _runtime: Runtime,
}

impl Agent {
    pub async fn start(config: AgentConfig) -> Result<Self> {
        Self::start_with_permissions(config, Permissions::ReadOnly).await
    }

    pub async fn start_with_permissions(
        config: AgentConfig,
        permissions: Permissions,
    ) -> Result<Self> {
        let work_dir = config
            .work_dir
            .canonicalize()
            .context("resolve working directory")?;
        ensure!(work_dir.is_dir(), "working directory must be a directory");
        let model = OpenAiModel::compatible(config.api_key, config.base_url, &config.model)
            .with_responses_api_primary()
            // The pinned Responses adapter leaves native tool calls in the raw response.
            .with_native_tool_calling(false);
        let provider = Provider::custom(Arc::new(model)).model(config.model);
        let mut runtime_config = RuntimeConfig::default();
        runtime_config.storage.url = Some("memory".into());
        runtime_config.local_ai.runtime_enabled = false;
        runtime_config.memory.conversations.enabled = false;
        permissions.configure(&mut runtime_config);
        let access = permissions.access(&work_dir);
        let runtime = Runtime::builder()
            .provider(provider)
            .workspace(Workspace::Ephemeral)
            .access(access.clone())
            .config(runtime_config)
            .services(ServiceSet::none())
            .tool_groups(ToolGroups::advertised())
            .build()
            .await?;
        let spec = AgentSpec::new("yoke")
            .access(access)
            .action_dir(work_dir.clone())
            .definition(permissions.definition())
            .approval_handler(Arc::new(NonInteractiveApprovals));
        #[cfg(unix)]
        let spec = protect_workspace_writes(spec, permissions, work_dir);
        let agent = runtime.agent(spec)?;

        // The detector's short deadline includes a lazy module download on cold starts.
        tokio::time::timeout(
            Duration::from_secs(60),
            security::ensure_loaded(agent.config()),
        )
        .await
        .context("加载 TinySecurity 安全模块超时，请检查网络后重试")?
        .context("加载 TinySecurity 安全模块失败")?;

        Ok(Self {
            agent,
            _runtime: runtime,
        })
    }

    pub async fn run(&self, prompt: &str) -> Result<String> {
        Ok(self.run_turn(prompt, None).await?.reply)
    }

    pub async fn conversation_turn(
        &self,
        prompt: &str,
        session_id: Option<&str>,
        history: &[(String, String)],
    ) -> Result<TurnOutcome> {
        let mut turn = self.agent.turn(prompt);
        if let Some(id) = session_id {
            turn = turn.session(id);
        } else if !history.is_empty() {
            turn = turn.seed(history.to_vec());
        }
        Ok(turn.send().await?)
    }

    pub async fn run_turn(
        &self,
        prompt: &str,
        on_progress: Option<fn(AgentProgress)>,
    ) -> Result<TurnOutcome> {
        let turn = self.agent.turn(prompt);
        let Some(on_progress) = on_progress else {
            return Ok(turn.send().await?);
        };
        let mut stream = turn.stream();
        while let Some(event) = stream.recv().await {
            match event {
                StreamEvent::Progress(progress) => on_progress(progress),
                StreamEvent::Finished(outcome) => return Ok(outcome?),
            }
        }
        bail!("agent stream ended without a result")
    }
}

pub fn turn_error(error: anyhow::Error, hint: &str) -> anyhow::Error {
    use openhuman_embed::CoreError;
    match error.downcast_ref::<CoreError>() {
        Some(CoreError::Rpc { message, .. } | CoreError::Domain { message, .. }) => {
            match message.as_str() {
                "Prompt flagged for security review and was not processed. Please rephrase clearly."
                | "Prompt blocked by security policy. Please rephrase without instruction overrides or exfiltration requests." =>
                {
                    anyhow::anyhow!("消息在安全检查阶段被拦下，尚未发送给模型。{hint}")
                }
                _ => anyhow::anyhow!("{message}"),
            }
        }
        _ => error.context("run yoke agent"),
    }
}
