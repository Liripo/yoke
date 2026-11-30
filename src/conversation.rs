use std::env;

use anyhow::{Context, Result};
use clap::ValueEnum;
use nsh_core::prelude::{Instance, class};
use openhuman_embed::process;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};

use crate::agent::{Agent, turn_error};
use crate::config::load_agent_config;
use crate::permissions::Permissions;
use crate::skills::{self, SkillSummary};

#[derive(PartialEq, Eq)]
struct Settings {
    model: Option<String>,
    permissions: Permissions,
}

struct Request {
    settings: Settings,
    skill: Option<String>,
    prompt: String,
    reply: oneshot::Sender<Result<String>>,
}

/// A conversation confined to this instance and its working directory.
#[class]
pub struct Conversation {
    runtime: Option<Runtime>,
    requests: mpsc::Sender<Request>,
}

#[class]
impl Conversation {
    pub fn new() -> Result<Self, String> {
        let runtime = process::tokio_runtime().map_err(|e| e.to_string())?;
        let (requests, inbox) = mpsc::channel(1);
        runtime.spawn(run_session(inbox));
        Ok(Self {
            runtime: Some(runtime),
            requests,
        })
    }

    /// The configured model name for the status line. Sending reports configuration errors.
    pub fn configured_model() -> Option<String> {
        load_agent_config(None, env::current_dir().ok()?)
            .ok()
            .map(|config| config.model)
    }

    pub fn list_skills() -> Result<Vec<SkillSummary>, String> {
        skills::list().map_err(|err| format!("{err:#}"))
    }

    pub async fn send(
        this: Instance<Self>,
        prompt: String,
        model: String,
        permissions: String,
        skill: Option<String>,
    ) -> Result<String, String> {
        if prompt.trim().is_empty() {
            return Err("请输入消息。".into());
        }
        let settings = Settings {
            model: (!model.is_empty()).then_some(model),
            permissions: Permissions::from_str(&permissions, false)?,
        };
        let requests = this.with(|conversation| conversation.requests.clone());
        let (reply, result) = oneshot::channel();
        requests
            .send(Request {
                settings,
                skill,
                prompt,
                reply,
            })
            .await
            .map_err(|_| "会话已结束。")?;
        result
            .await
            .map_err(|_| "会话已结束。")?
            .map_err(|err| format!("{err:#}"))
    }
}

impl Drop for Conversation {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[derive(Default)]
struct Session {
    agent: Option<(Settings, Agent)>,
    session_id: Option<String>,
    // A replacement runtime has its own ephemeral storage. Transfer only
    // the completed user/assistant exchange into the new session.
    history: Vec<(String, String)>,
}

impl Session {
    async fn send(&mut self, prompt: String, settings: Settings) -> Result<String> {
        if self
            .agent
            .as_ref()
            .is_some_and(|(current, _)| current != &settings)
        {
            self.agent.take();
            self.session_id = None;
        }
        let (_, agent) = match &mut self.agent {
            Some(active) => active,
            slot @ None => {
                let config = load_agent_config(settings.model.clone(), env::current_dir()?)?;
                let agent = Box::pin(Agent::start_with_permissions(config, settings.permissions))
                    .await
                    .context("start yoke agent")?;
                slot.insert((settings, agent))
            }
        };
        let outcome =
            Box::pin(agent.conversation_turn(&prompt, self.session_id.as_deref(), &self.history))
                .await
                .map_err(|error| {
                    turn_error(
                        error,
                        " 按 Enter 重试，或用 yoke exec --verbose 查看筛查原因。",
                    )
                })?;
        self.session_id = Some(outcome.session_id);
        self.history.push(("user".into(), prompt));
        self.history
            .push(("assistant".into(), outcome.reply.clone()));
        Ok(outcome.reply)
    }
}

async fn run_session(mut inbox: mpsc::Receiver<Request>) {
    let mut session = Session::default();
    while let Some(request) = inbox.recv().await {
        let result = match request.skill {
            Some(name) => skills::prompt_for(&name, &request.prompt),
            None => Ok(request.prompt),
        };
        let result = match result {
            Ok(prompt) => Box::pin(session.send(prompt, request.settings)).await,
            Err(error) => Err(error),
        };
        let _ = request.reply.send(result);
    }
}
