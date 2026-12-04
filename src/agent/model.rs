use std::time::Duration;

use anyhow::{Context, Result};
use rig_core::{
    DynModel,
    catalog::{Catalog, ModelSpec, ReasoningChoice, ReasoningSupport},
    completion::{CompletionRequest, Effort, Reasoning},
    error::ProviderError,
    operation::Completion,
    providers::{
        anthropic::wire as anthropic,
        chatgpt, copilot,
        gemini::GeminiConfig,
        openai::{OpenAIConfig, wire as openai},
        registry::ProviderId,
    },
    streaming::CompletionStream,
};
use rig_reqwest::reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::json;
use url::Url;

use crate::config::ProviderApi;

use super::AgentConfig;
use nsh_core::prelude::JsObject;

pub(crate) struct AgentModel {
    model: DynModel<Completion>,
    api: ProviderApi,
    context_window: Option<u64>,
    spec: ModelSpec,
    reasoning: Option<ReasoningSupport>,
    session_key: Option<String>,
}

/// Reasoning controls offered by the selected model and request protocol.
#[derive(Default, JsObject)]
pub struct ModelReasoning {
    /// Selectable overrides in display order, excluding the provider default.
    pub levels: Vec<String>,
    /// The documented default effort, when known.
    #[prop(skip_none)]
    pub default_level: Option<String>,
    /// Whether the catalog declares reasoning support, when known.
    #[prop(skip_none)]
    pub supported: Option<bool>,
}

impl AgentModel {
    pub(super) fn new(config: AgentConfig, session_key: Option<&str>) -> Result<Self> {
        Self::for_endpoint(
            config.api,
            config.base_url,
            config.api_key,
            config.model,
            config.context_window,
            session_key,
        )
    }

    pub(crate) fn for_endpoint(
        api: ProviderApi,
        base_url: String,
        api_key: String,
        model: String,
        context_window: Option<u64>,
        session_key: Option<&str>,
    ) -> Result<Self> {
        let endpoint = Url::parse(&base_url).ok();
        let listed = endpoint
            .as_ref()
            .filter(|_| !api_key.is_empty())
            .and_then(|url| {
                crate::conversation::model_cache::cached_reasoning(url, &api_key, api, &model)
            });
        let opencode = endpoint.as_ref().and_then(OpenCodePlan::for_endpoint);
        let session_key =
            session_key.map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned);
        let mut http = rig_reqwest::reqwest::Client::builder()
            .redirect(rig_reqwest::reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10));
        if let Some(plan) = opencode {
            http = http.user_agent(concat!("Yoke/", env!("CARGO_PKG_VERSION")));
            if api == ProviderApi::Gemini {
                http = http.default_headers(opencode_gemini_headers(plan, &api_key, &session_key)?);
            }
        }
        let http = http.build().context("create model transport")?;
        let http = rig_reqwest::ReqwestClient::from(http);
        let (model, context_vendor, uses_session) = match api {
            ProviderApi::Responses | ProviderApi::ChatCompletions => {
                let (provider, context_vendor) =
                    openai_provider(api, endpoint.as_ref(), base_url, api_key);
                let uses_session = provider.dialect.quirks.session_header.is_some();
                let client = provider.connect(http);
                let model = if api == ProviderApi::Responses {
                    client.responses(model).erase()
                } else {
                    client.chat(model).erase()
                };
                (model, context_vendor, uses_session)
            }
            ProviderApi::AnthropicMessages => {
                let (dialect, base_url) = match opencode {
                    Some(OpenCodePlan::Zen) => (
                        Some(&anthropic::OPENCODE),
                        anthropic::OPENCODE.base_url.to_owned(),
                    ),
                    Some(OpenCodePlan::Go) => (
                        Some(&anthropic::OPENCODE_GO),
                        anthropic::OPENCODE_GO.base_url.to_owned(),
                    ),
                    None => (
                        endpoint.as_ref().and_then(|url| {
                            known_endpoint(
                                url,
                                anthropic::all()
                                    .filter(|d| {
                                        ![anthropic::OPENCODE.name, anthropic::OPENCODE_GO.name]
                                            .contains(&d.name)
                                    })
                                    .map(|d| (d.base_url, d)),
                            )
                        }),
                        base_url,
                    ),
                };
                let context_vendor = dialect.map(|d| d.name);
                let dialect = dialect.unwrap_or(&anthropic::ANTHROPIC);
                let mut model = anthropic::AnthropicConfig::with_key(dialect, api_key)
                    .with_base_url(base_url)
                    .connect(http)
                    .completion(model);
                // Messages requires a ceiling even for an ID outside Rig's catalog.
                model.wire.default_max_tokens.get_or_insert(4096);
                (
                    model.erase(),
                    context_vendor,
                    dialect.quirks.session_header.is_some(),
                )
            }
            ProviderApi::Gemini => {
                let context_vendor = opencode.map(|plan| plan.dialect().name).or_else(|| {
                    (endpoint.as_ref().and_then(Url::host_str)
                        == Some("generativelanguage.googleapis.com"))
                    .then_some("gcp.gemini")
                });
                let base_url = base_url.trim_end_matches('/');
                let base_url = opencode.map_or_else(
                    || {
                        base_url
                            .strip_suffix("/v1beta")
                            .unwrap_or(base_url)
                            .to_owned()
                    },
                    |plan| format!("{}/google", plan.dialect().base_url),
                );
                let model = GeminiConfig::new(api_key)
                    .with_base_url(base_url)
                    .connect(http)
                    .completion(model.strip_prefix("models/").unwrap_or(&model))
                    .erase();
                (model, context_vendor, false)
            }
        };
        let catalog_spec = context_vendor.and_then(|vendor| {
            let provider = ProviderId::catalog(vendor)?;
            Some(Catalog::builtin().get(provider, model.id()?)?.spec)
        });
        let context_window = context_window.or_else(|| catalog_spec?.context_window.map(u64::from));
        let spec = match context_vendor {
            Some(_) => catalog_spec,
            None => model.spec(),
        };
        let reasoning =
            listed.or_else(|| endpoint_reasoning(api, endpoint.as_ref(), model.id(), spec));
        let spec = spec.cloned().unwrap_or_else(|| {
            let vendor = match api {
                ProviderApi::AnthropicMessages => "anthropic",
                ProviderApi::Gemini => "gcp.gemini",
                _ => "openai",
            };
            ModelSpec::new(
                ProviderId::catalog(vendor).expect("known provider"),
                model.id().unwrap_or_default(),
            )
        });
        Ok(Self {
            model,
            api,
            context_window,
            spec,
            reasoning,
            session_key: uses_session.then_some(session_key),
        })
    }

    pub(super) fn context_window(&self) -> Option<u64> {
        self.context_window
    }

    pub(super) fn input_limit(&self) -> Option<u64> {
        match (self.context_window, self.spec.input_limit().map(u64::from)) {
            (Some(window), Some(limit)) => Some(window.min(limit)),
            (window, limit) => window.or(limit),
        }
    }

    pub(super) fn summary_spec(&self) -> ModelSpec {
        let mut spec = self.spec.clone();
        spec.context_window = self
            .context_window
            .and_then(|window| u32::try_from(window).ok());
        spec
    }

    fn choices(&self) -> Vec<ReasoningChoice> {
        let Some(support) = &self.reasoning else {
            return Vec::new();
        };
        support
            .choices()
            .into_iter()
            .filter(|choice| {
                let Some(setting @ (Reasoning::Effort(_) | Reasoning::Budget { .. })) =
                    choice.reasoning
                else {
                    return false;
                };
                if self.api == ProviderApi::Responses {
                    return matches!(setting, Reasoning::Effort(_));
                }
                self.model
                    .check(&CompletionRequest::new("Check model options").reasoning(setting))
                    .is_ok()
            })
            .collect()
    }

    pub(crate) fn reasoning_options(&self) -> ModelReasoning {
        let support = self.reasoning.as_ref();
        ModelReasoning {
            levels: self
                .choices()
                .into_iter()
                .map(|choice| choice.name.to_owned())
                .collect(),
            default_level: support
                .and_then(ReasoningSupport::default_effort)
                .map(|level| level.as_str().to_owned()),
            supported: support.map(ReasoningSupport::supported),
        }
    }

    pub(super) fn resolve_reasoning(&self, name: Option<&str>) -> Result<Option<Reasoning>> {
        let Some(name) = name.filter(|s| *s != "default") else {
            return Ok(None);
        };
        self.choices()
            .into_iter()
            .find(|choice| choice.name == name)
            .map(|choice| choice.reasoning)
            .with_context(|| format!("当前模型不支持思考深度 {name}。请重新选择档位。"))
    }

    pub(crate) fn stream(
        &self,
        request: CompletionRequest,
        reasoning: Option<Reasoning>,
    ) -> Result<CompletionStream, ProviderError> {
        let mut request = if self.api == ProviderApi::Responses {
            let mut params = json!({"store": false});
            if let Some(Reasoning::Effort(level)) = reasoning {
                params["reasoning"] = json!({"effort": level.as_str()});
            }
            request.additional_params(params)
        } else if let Some(reasoning) = reasoning {
            request.reasoning(reasoning)
        } else {
            request
        };
        if let Some(session_key) = &self.session_key {
            request.options.cache_key = Some(session_key.clone());
        }
        self.model.stream(request)
    }
}

fn endpoint_reasoning(
    api: ProviderApi,
    endpoint: Option<&Url>,
    model_id: Option<&str>,
    spec: Option<&ModelSpec>,
) -> Option<ReasoningSupport> {
    // Model Studio documents these effective levels for this deployment on both OpenAI APIs.
    // https://help.aliyun.com/zh/model-studio/qwen-api-via-openai-responses
    if matches!(api, ProviderApi::Responses | ProviderApi::ChatCompletions)
        && model_id == Some("deepseek-v4.1-flash")
        && endpoint.is_some_and(|url| {
            url.scheme() == "https"
                && url.port().is_none()
                && matches!(
                    url.host_str(),
                    Some(
                        "token-plan.cn-beijing.maas.aliyuncs.com"
                            | "token-plan.ap-southeast-1.maas.aliyuncs.com"
                    )
                )
                && url.path().trim_end_matches('/') == "/compatible-mode/v1"
        })
    {
        return Some(ReasoningSupport::Listed {
            levels: vec![Effort::Low, Effort::High, Effort::Max],
            default: Some(Effort::High),
            can_disable: true,
            budget: None,
        });
    }
    let spec = spec?;
    let mut support = spec.reasoning.clone();
    if spec.provider.vendor() == "deepseek"
        && let ReasoningSupport::Listed { default, .. } | ReasoningSupport::Unknown { default } =
            &mut support
    {
        default.get_or_insert(Effort::High);
    }
    Some(support)
}

fn openai_provider(
    api: ProviderApi,
    endpoint: Option<&Url>,
    mut base_url: String,
    api_key: String,
) -> (OpenAIConfig, Option<&'static str>) {
    let dialect = endpoint.and_then(|url| openai_dialect(api, url));
    let context_vendor = dialect
        .or_else(|| endpoint.and_then(|url| openai_dialect(ProviderApi::ChatCompletions, url)))
        .map(|d| d.name)
        .or_else(|| match endpoint.and_then(Url::host_str) {
            Some("api.openai.com") => Some("openai"),
            Some("api.deepseek.com") => Some("deepseek"),
            _ => None,
        });
    let dialect = dialect.unwrap_or(&openai::OPENAI);
    if dialect.name == chatgpt::PROVIDER_NAME
        && base_url.trim_end_matches('/').ends_with("/backend-api")
    {
        base_url = format!("{}/codex", base_url.trim_end_matches('/'));
    }
    if let Some(plan) = endpoint.and_then(OpenCodePlan::for_endpoint) {
        base_url = plan.dialect().base_url.to_owned();
    }
    let mut provider = OpenAIConfig::with_key(dialect, api_key).with_base_url(base_url);
    if let Some(name) = dialect.quirks.account_id_env
        && let Ok(account_id) = std::env::var(name)
        && !account_id.trim().is_empty()
    {
        provider = provider.with_account_id(account_id.trim());
    }
    (provider, context_vendor)
}

fn openai_dialect(api: ProviderApi, endpoint: &Url) -> Option<&'static openai::Dialect> {
    let host = endpoint.host_str()?;
    if endpoint.scheme() == "https"
        && endpoint.port().is_none()
        && host.starts_with("api.")
        && host.ends_with(".githubcopilot.com")
    {
        return Some(&copilot::DIALECT);
    }
    if let Some(plan) = OpenCodePlan::for_endpoint(endpoint) {
        return Some(plan.dialect());
    }
    if api == ProviderApi::Responses {
        // Retain the existing generic Responses behavior outside these provider-specific routes.
        return known_endpoint(
            endpoint,
            std::iter::once(("https://chatgpt.com/backend-api", &chatgpt::DIALECT)),
        );
    }
    known_endpoint(
        endpoint,
        openai::all()
            .filter(|d| ![openai::OPENCODE.name, openai::OPENCODE_GO.name].contains(&d.name))
            .map(|d| (d.base_url, d)),
    )
}

#[derive(Clone, Copy)]
enum OpenCodePlan {
    Zen,
    Go,
}

impl OpenCodePlan {
    fn for_endpoint(endpoint: &Url) -> Option<Self> {
        if endpoint.scheme() != "https"
            || endpoint.host_str() != Some("opencode.ai")
            || endpoint.port().is_some()
        {
            return None;
        }
        let path = endpoint.path().trim_end_matches('/');
        let suffixes = [
            "/openai/v1",
            "/anthropic/v1",
            "/google/v1beta",
            "/anthropic",
            "/google",
        ];
        let root = suffixes
            .iter()
            .find_map(|suffix| path.strip_suffix(suffix))
            .unwrap_or(path);
        match root {
            "/inference" => Some(Self::Zen),
            "/inference/go" => Some(Self::Go),
            _ => None,
        }
    }

    fn dialect(self) -> &'static openai::Dialect {
        match self {
            Self::Zen => &openai::OPENCODE,
            Self::Go => &openai::OPENCODE_GO,
        }
    }
}

fn opencode_gemini_headers(
    plan: OpenCodePlan,
    api_key: &str,
    session_key: &str,
) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    let mut credential =
        HeaderValue::from_str(&format!("Bearer {api_key}")).context("invalid OpenCode API key")?;
    credential.set_sensitive(true);
    headers.insert(AUTHORIZATION, credential);
    if matches!(plan, OpenCodePlan::Go) {
        headers.insert(
            "x-opencode-session",
            HeaderValue::from_str(session_key).context("invalid OpenCode session ID")?,
        );
    }
    Ok(headers)
}

fn known_endpoint<T>(
    endpoint: &Url,
    candidates: impl Iterator<Item = (&'static str, T)>,
) -> Option<T> {
    candidates
        .filter_map(|(base, dialect)| {
            let base = Url::parse(base).ok()?;
            let path = base.path().trim_end_matches('/');
            (endpoint.origin() == base.origin()
                && endpoint
                    .path()
                    .strip_prefix(path)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with('/')))
            .then_some((path.len(), dialect))
        })
        .max_by_key(|(length, _)| *length)
        .map(|(_, dialect)| dialect)
}

#[cfg(test)]
mod tests {
    use rig_core::wire::{Mode, Wire};

    use super::*;

    fn provider(api: ProviderApi, base_url: &str) -> OpenAIConfig {
        openai_provider(
            api,
            Some(&Url::parse(base_url).unwrap()),
            base_url.to_owned(),
            "fixture-token".into(),
        )
        .0
    }

    #[test]
    fn reasoning_menu_and_request_resolve_the_same_model_choices() {
        let model = |api, url: &str, id: &str| {
            AgentModel::for_endpoint(api, url.into(), "fixture".into(), id.into(), None, None)
                .unwrap()
        };
        for api in [ProviderApi::Responses, ProviderApi::ChatCompletions] {
            let deepseek = model(api, "https://api.deepseek.com", "deepseek-v4-pro");
            let info = deepseek.reasoning_options();
            assert_eq!(info.levels, ["low", "high", "max"]);
            assert_eq!(info.default_level.as_deref(), Some("high"));
            assert!(deepseek.resolve_reasoning(Some("off")).is_err());
            assert_eq!(
                deepseek.resolve_reasoning(Some("max")).unwrap(),
                Some(Effort::Max.into())
            );
            assert!(deepseek.resolve_reasoning(Some("medium")).is_err());
            assert_eq!(deepseek.resolve_reasoning(None).unwrap(), None);
            let flash = model(
                api,
                "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
                "deepseek-v4.1-flash",
            );
            let options = flash.reasoning_options();
            assert_eq!(options.levels, ["low", "high", "max"]);
            assert_eq!(options.default_level.as_deref(), Some("high"));
            assert_eq!(flash.resolve_reasoning(None).unwrap(), None);
            assert_eq!(
                flash.resolve_reasoning(Some("low")).unwrap(),
                Some(Effort::Low.into())
            );
            assert!(flash.resolve_reasoning(Some("medium")).is_err());
        }
        let unrelated = model(
            ProviderApi::Responses,
            "https://example.org/compatible-mode/v1",
            "deepseek-v4.1-flash",
        );
        assert_eq!(unrelated.reasoning_options().default_level, None);
        let custom = model(ProviderApi::Responses, "http://localhost", "unlisted");
        assert_eq!(custom.reasoning_options().supported, None);
        assert!(custom.reasoning_options().levels.is_empty());
        let openai = |id| model(ProviderApi::Responses, "https://api.openai.com/v1", id);
        let plain = openai("gpt-4o");
        assert_eq!(plain.reasoning_options().supported, Some(false));
        assert!(plain.resolve_reasoning(Some("high")).is_err());
        assert_eq!(
            openai("gpt-5").reasoning_options().levels,
            ["minimal", "low", "medium", "high"]
        );
        assert!(
            openai("gpt-6.2-sol")
                .resolve_reasoning(Some("xhigh"))
                .is_ok()
        );
        let budgeted = model(
            ProviderApi::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            "models/gemini-2.5-pro",
        );
        assert_eq!(
            budgeted.resolve_reasoning(Some("high")).unwrap(),
            Some(Reasoning::Budget { tokens: 16384 })
        );
        let anthropic = model(
            ProviderApi::AnthropicMessages,
            "https://api.anthropic.com",
            "claude-opus-4-6",
        );
        assert!(anthropic.resolve_reasoning(Some("max")).is_ok());
    }

    #[test]
    fn openrouter_chat_sends_the_selected_effort() {
        use rig_core::wire::{Body, Operation};

        let config = provider(ProviderApi::ChatCompletions, "https://openrouter.ai/api/v1");
        let wire = openai::OpenAiWire::new(config, "deepseek/deepseek-v4.1-flash");
        for level in [Effort::Low, Effort::High, Effort::Max] {
            let request = CompletionRequest::new("Fixture prompt").reasoning(level);
            let request = Completion::prepare(request, &wire.describe()).unwrap();
            let encoded = wire.encode(request, Mode::Streaming).unwrap();
            assert_eq!(
                encoded.request.uri(),
                "https://openrouter.ai/api/v1/chat/completions"
            );
            let Body::Bytes(bytes) = encoded.request.body() else {
                panic!("expected a JSON request")
            };
            let body: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            assert_eq!(body["reasoning"]["effort"], level.as_str());
        }
    }

    #[test]
    fn opencode_routes_add_the_openai_prefix_once_and_go_has_a_session() {
        for (base_url, root, session) in [
            (
                "https://opencode.ai/inference/openai/v1/",
                "https://opencode.ai/inference",
                None,
            ),
            (
                "https://opencode.ai/inference/go/openai/v1",
                "https://opencode.ai/inference/go",
                Some("fixture-session"),
            ),
        ] {
            for (api, route, suffix) in [
                (
                    ProviderApi::Responses,
                    openai::Route::Responses,
                    "responses",
                ),
                (
                    ProviderApi::ChatCompletions,
                    openai::Route::Chat,
                    "chat/completions",
                ),
            ] {
                let provider = provider(api, base_url).with_route(route);
                let wire = openai::OpenAiWire::new(provider, "fixture-model");
                let mut request = CompletionRequest::new("Fixture prompt");
                request.options.cache_key = Some("fixture-session".into());
                let encoded = wire.encode(request, Mode::Streaming).unwrap();
                assert_eq!(
                    encoded.request.uri().to_string(),
                    format!("{root}/openai/v1/{suffix}")
                );
                assert_eq!(
                    encoded
                        .request
                        .headers()
                        .get("x-opencode-session")
                        .and_then(|value| value.to_str().ok()),
                    session
                );
            }
        }
    }

    #[test]
    fn direct_subscription_routes_use_the_provider_dialect() {
        let config = provider(ProviderApi::Responses, "https://chatgpt.com/backend-api/");
        let wire = openai::OpenAiWire::new(config, "fixture-model");
        let encoded = wire
            .encode(CompletionRequest::new("Fixture prompt"), Mode::Streaming)
            .unwrap();
        assert_eq!(
            encoded.request.uri(),
            "https://chatgpt.com/backend-api/codex/responses"
        );
        assert_eq!(
            encoded.request.headers()["authorization"],
            "Bearer fixture-token"
        );
        assert!(encoded.request.headers().contains_key("originator"));

        for (api, route, path) in [
            (
                ProviderApi::Responses,
                openai::Route::Responses,
                "/responses",
            ),
            (
                ProviderApi::ChatCompletions,
                openai::Route::Chat,
                "/chat/completions",
            ),
        ] {
            let config =
                provider(api, "https://api.individual.githubcopilot.com").with_route(route);
            let wire = openai::OpenAiWire::new(config, "fixture-model");
            let encoded = wire
                .encode(CompletionRequest::new("Fixture prompt"), Mode::Streaming)
                .unwrap();
            assert_eq!(encoded.request.uri().path(), path);
            assert_eq!(
                encoded.request.headers()["authorization"],
                "Bearer fixture-token"
            );
            assert!(encoded.request.headers().contains_key("editor-version"));
        }
    }

    #[test]
    fn opencode_gemini_session_and_authorization_headers_are_for_official_routes() {
        let endpoint = Url::parse("https://opencode.ai/inference/go/google/v1beta/").unwrap();
        let plan = OpenCodePlan::for_endpoint(&endpoint).unwrap();
        let headers = opencode_gemini_headers(plan, "fixture-token", "fixture-session").unwrap();
        assert_eq!(headers["x-opencode-session"], "fixture-session");
        assert_eq!(headers[AUTHORIZATION], "Bearer fixture-token");
        assert!(headers[AUTHORIZATION].is_sensitive());

        for address in [
            "https://other.example/inference/go/google/v1beta",
            "https://opencode.ai/inference/custom/worker/google/v1beta",
            "http://opencode.ai/inference/go/google/v1beta",
        ] {
            assert!(OpenCodePlan::for_endpoint(&Url::parse(address).unwrap()).is_none());
        }
    }
}
