use std::{
    collections::{HashMap, HashSet},
    fs,
    future::Future,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex as SyncMutex, Weak},
    time::{Duration, Instant, SystemTime},
};

use nsh_core::prelude::JsObject;
use reqwest::{Client, RequestBuilder, StatusCode};
use rig_core::{
    catalog::{Catalog, ReasoningSupport},
    completion::Effort,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{sync::Mutex, time::timeout};
use url::Url;

use crate::config::{
    ModelOption, ProviderApi, config_path, load_model_listing_config, parse_provider_base_url,
};

const MAX_AGE: Duration = Duration::from_secs(5 * 60);
const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const DEADLINE: Duration = Duration::from_secs(5);

static MODEL_CACHE: LazyLock<ListingCache> = LazyLock::new(ListingCache::default);

#[derive(JsObject)]
pub struct ModelDiscovery {
    pub models: Vec<ModelOption>,
    #[prop(skip_none)]
    pub warning: Option<String>,
}

fn cache_file(directory: &Path, endpoint: &Url, api_key: &str, api: ProviderApi) -> PathBuf {
    let mut identity = Sha256::new();
    if api != ProviderApi::Responses {
        identity.update(api.as_str());
        identity.update([0]);
    }
    identity.update(endpoint.as_str().trim_end_matches('/'));
    identity.update([0]);
    identity.update(api_key);
    directory.join(format!("{:x}.json", identity.finalize()))
}

#[derive(Deserialize, Serialize)]
struct SavedListing {
    #[serde(default)]
    response: Option<Value>,
    client_version: String,
    fetched_at: SystemTime,
    models: Vec<String>,
}

impl SavedListing {
    fn read(path: &Path) -> Option<Self> {
        let saved: Self = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (saved.client_version == CLIENT_VERSION).then_some(saved)
    }

    fn fresh(&self) -> bool {
        self.response.is_some() && self.fetched_at.elapsed().is_ok_and(|age| age < MAX_AGE)
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        let directory = path.parent().expect("model cache directory");
        fs::create_dir_all(directory)?;
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut temporary, self)?;
        temporary.flush()?;
        temporary.persist(path)?;
        Ok(())
    }
}

struct ParsedListing {
    response: Value,
    models: Vec<String>,
}

type Refresh = Mutex<Option<(Instant, CachedListing)>>;

#[derive(Default)]
struct ListingCache {
    refreshing: SyncMutex<HashMap<PathBuf, Weak<Refresh>>>,
}

#[derive(Clone)]
struct CachedListing {
    models: Vec<String>,
    warning: Option<String>,
}

impl ListingCache {
    async fn load(
        &self,
        path: &Path,
        refresh: bool,
        load: impl Future<Output = Result<ParsedListing, ListingError>>,
    ) -> CachedListing {
        let requested_at = Instant::now();
        let entry = {
            let mut refreshing = self.refreshing.lock().expect("model cache lock");
            refreshing.retain(|_, entry| entry.strong_count() > 0);
            refreshing
                .get(path)
                .and_then(Weak::upgrade)
                .unwrap_or_else(|| {
                    let entry = Arc::new(Mutex::new(None));
                    refreshing.insert(path.to_owned(), Arc::downgrade(&entry));
                    entry
                })
        };
        let mut in_flight = entry.lock().await;
        if let Some((settled, cached)) = in_flight.as_ref()
            && *settled >= requested_at
        {
            return cached.clone();
        }
        let saved = SavedListing::read(path);
        if !refresh && let Some(saved) = saved.as_ref().filter(|saved| saved.fresh()) {
            return CachedListing {
                models: saved.models.clone(),
                warning: None,
            };
        }
        let cached = match load.await {
            Ok(listing) => {
                let saved = SavedListing {
                    response: Some(listing.response),
                    client_version: CLIENT_VERSION.into(),
                    fetched_at: SystemTime::now(),
                    models: listing.models,
                };
                let _ = saved.write(path);
                CachedListing {
                    models: saved.models,
                    warning: None,
                }
            }
            Err(ListingError::AccessDenied) => {
                let _ = fs::remove_file(path);
                CachedListing {
                    models: Vec::new(),
                    warning: Some(ListingError::AccessDenied.message()),
                }
            }
            Err(error) => CachedListing {
                models: saved.map_or_else(Vec::new, |saved| saved.models),
                warning: Some(error.message()),
            },
        };
        *in_flight = Some((Instant::now(), cached.clone()));
        cached
    }
}

pub(super) async fn fetch(provider: Option<String>, refresh: bool) -> ModelDiscovery {
    let result = load_model_listing_config(provider).map(|(route, provider)| {
        listing_endpoint(&route.base_url)
            .map(|endpoint| (route.api_key, provider, endpoint, route.api))
    });
    let (api_key, provider, endpoint, api) = match result {
        Ok(Ok(route)) => route,
        Ok(Err(warning)) => {
            return ModelDiscovery {
                models: Vec::new(),
                warning: Some(warning),
            };
        }
        Err(error) => {
            return ModelDiscovery {
                models: Vec::new(),
                warning: Some(format!("{error:#}")),
            };
        }
    };
    let cached = cached_listing(&endpoint, &api_key, api, refresh).await;
    ModelDiscovery {
        models: cached
            .models
            .iter()
            .filter_map(|id| ModelOption::new(id, provider.as_deref()))
            .collect(),
        warning: cached.warning,
    }
}

async fn cached_listing(
    endpoint: &Url,
    api_key: &str,
    api: ProviderApi,
    refresh: bool,
) -> CachedListing {
    if let Some(config) = config_path() {
        let directory = config.with_file_name("cache").join("models");
        let path = cache_file(&directory, endpoint, api_key, api);
        MODEL_CACHE
            .load(&path, refresh, fetch_listing(endpoint, api_key, api))
            .await
    } else {
        match fetch_listing(endpoint, api_key, api).await {
            Ok(listing) => CachedListing {
                models: listing.models,
                warning: None,
            },
            Err(error) => CachedListing {
                models: Vec::new(),
                warning: Some(error.message()),
            },
        }
    }
}

fn listing_endpoint(base_url: &str) -> Result<Url, String> {
    parse_provider_base_url(base_url).ok_or_else(|| "请检查模型服务的 base_url。".to_owned())
}

#[derive(Deserialize)]
struct ModelList {
    data: Option<Vec<ListedModel>>,
}

#[derive(Deserialize)]
struct ListedModel {
    id: String,
    #[serde(rename = "type")]
    kind: Option<Value>,
    output_modalities: Option<Value>,
    architecture: Option<Value>,
    modalities: Option<Value>,
}

impl ListedModel {
    fn supports_chat(&self, id: &str) -> bool {
        if is_specialized_model(id)
            || self
                .kind
                .as_ref()
                .and_then(Value::as_str)
                .is_some_and(specialized_kind)
        {
            return false;
        }
        let outputs = [
            self.output_modalities.as_ref(),
            self.architecture
                .as_ref()
                .and_then(|value| value.get("output_modalities")),
            self.modalities
                .as_ref()
                .and_then(|value| value.get("output")),
        ];
        if let Some(outputs) = outputs.into_iter().flatten().find(|value| !value.is_null()) {
            return outputs.as_array().is_some_and(|entries| {
                entries.iter().any(|output| output.as_str() == Some("text"))
            });
        }
        self.architecture
            .as_ref()
            .and_then(|architecture| architecture.get("modality")?.as_str())
            .and_then(|modality| modality.split_once("->"))
            .is_none_or(|(_, outputs)| outputs.split('+').any(|output| output.trim() == "text"))
    }
}

enum ListingError {
    AccessDenied,
    Unavailable(String),
}

impl ListingError {
    fn unavailable(message: &str) -> Self {
        Self::Unavailable(message.into())
    }

    fn message(self) -> String {
        match self {
            Self::AccessDenied => "模型服务拒绝了请求，请检查 API 密钥。".into(),
            Self::Unavailable(message) => message,
        }
    }
}

pub(super) async fn fetch_ids(
    endpoint: &Url,
    api_key: &str,
    api: ProviderApi,
) -> Result<Vec<String>, String> {
    let cached = cached_listing(endpoint, api_key, api, true).await;
    match cached.warning {
        Some(warning) => Err(warning),
        None => Ok(cached.models),
    }
}

fn listing_request(
    client: &Client,
    endpoint: &Url,
    api_key: &str,
    api: ProviderApi,
) -> RequestBuilder {
    let base = endpoint.as_str().trim_end_matches('/');
    if let Some(root) = opencode_models_root(endpoint) {
        return client
            .get(format!("https://opencode.ai{root}/v1/models"))
            .bearer_auth(api_key);
    }
    match api {
        ProviderApi::Responses | ProviderApi::ChatCompletions => {
            let path = if endpoint.path() == "/" {
                "/v1/models"
            } else {
                "/models"
            };
            client.get(format!("{base}{path}")).bearer_auth(api_key)
        }
        ProviderApi::AnthropicMessages => {
            let root = base
                .strip_suffix("/v1/messages")
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base);
            client
                .get(format!("{root}/v1/models?limit=1000"))
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
        }
        ProviderApi::Gemini => {
            let root = base.strip_suffix("/v1beta").unwrap_or(base);
            client
                .get(format!("{root}/v1beta/models?pageSize=1000"))
                .header("x-goog-api-key", api_key)
        }
    }
}

fn opencode_models_root(endpoint: &Url) -> Option<&str> {
    if endpoint.scheme() != "https"
        || endpoint.host_str() != Some("opencode.ai")
        || endpoint.port().is_some()
    {
        return None;
    }
    let path = endpoint.path().trim_end_matches('/');
    let root = path
        .strip_suffix("/openai/v1")
        .or_else(|| path.strip_suffix("/anthropic"))
        .or_else(|| path.strip_suffix("/google/v1beta"))
        .or_else(|| path.strip_suffix("/google"))
        .unwrap_or(path);
    matches!(root, "/inference" | "/inference/go").then_some(root)
}

async fn fetch_listing(
    endpoint: &Url,
    api_key: &str,
    api: ProviderApi,
) -> Result<ParsedListing, ListingError> {
    timeout(DEADLINE, async {
        let base_url = endpoint.as_str().trim_end_matches('/');
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let same_origin = attempt
                    .previous()
                    .first()
                    .is_some_and(|original| original.origin() == attempt.url().origin());
                if same_origin && attempt.previous().len() < 5 {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()
            .map_err(|_| ListingError::unavailable("无法获取模型列表。"))?;
        let connection_error = |_| ListingError::unavailable("无法连接模型服务。");
        let mut response = listing_request(&client, endpoint, api_key, api)
            .send()
            .await
            .map_err(connection_error)?;
        if matches!(api, ProviderApi::Responses | ProviderApi::ChatCompletions)
            && endpoint.path() == "/"
            && response.status() == StatusCode::NOT_FOUND
        {
            response = client
                .get(format!("{base_url}/models"))
                .bearer_auth(api_key)
                .send()
                .await
                .map_err(connection_error)?;
        }

        let status = response.status();
        if !status.is_success() {
            return Err(listing_error(status));
        }

        let body = response
            .text()
            .await
            .map_err(|_| ListingError::unavailable("无法获取模型列表。"))?;
        let invalid = |_| ListingError::unavailable("模型服务返回的列表格式无效。");
        let response: Value = serde_json::from_str(&body).map_err(invalid)?;
        let models = match api {
            ProviderApi::Gemini if opencode_models_root(endpoint).is_none() => {
                parse_gemini_ids(&response)
            }
            _ => parse_ids(&response),
        }
        .map_err(invalid)?;
        Ok(ParsedListing { response, models })
    })
    .await
    .map_err(|_| ListingError::unavailable("获取模型列表超时。"))?
}

fn parse_ids(body: &Value) -> serde_json::Result<Vec<String>> {
    let listing = ModelList::deserialize(body)?;
    Ok(discovered_ids(listing.data.unwrap_or_default()))
}

fn parse_gemini_ids(body: &Value) -> serde_json::Result<Vec<String>> {
    #[derive(Deserialize)]
    struct GoogleModelList {
        models: Option<Vec<GoogleModel>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoogleModel {
        name: String,
        supported_generation_methods: Option<Vec<String>>,
    }
    let listing = GoogleModelList::deserialize(body)?;
    let models = listing.models.unwrap_or_default();
    let mut seen = HashSet::new();
    Ok(models
        .iter()
        .filter_map(|entry| {
            let name = entry.name.trim().strip_prefix("models/")?;
            let supports_chat = entry
                .supported_generation_methods
                .as_ref()
                .is_none_or(|methods| methods.iter().any(|method| method == "generateContent"));
            (!name.is_empty() && supports_chat && !is_specialized_model(name) && seen.insert(name))
                .then(|| name.to_owned())
        })
        .collect())
}

fn discovered_ids(models: Vec<ListedModel>) -> Vec<String> {
    let mut seen = HashSet::new();
    models
        .iter()
        .filter_map(|entry| {
            let id = entry.id.trim();
            (!id.is_empty() && entry.supports_chat(id) && seen.insert(id)).then_some(id)
        })
        .map(str::to_owned)
        .collect()
}

pub(crate) fn cached_reasoning(
    endpoint: &Url,
    api_key: &str,
    api: ProviderApi,
    model: &str,
) -> Option<ReasoningSupport> {
    let directory = config_path()?.with_file_name("cache").join("models");
    let path = cache_file(&directory, endpoint, api_key, api);
    let saved = SavedListing::read(&path)?;
    let openrouter = endpoint.scheme() == "https"
        && endpoint.host_str() == Some("openrouter.ai")
        && endpoint.port().is_none()
        && matches!(endpoint.path().trim_end_matches('/'), "/api" | "/api/v1");
    listed_reasoning(saved.response.as_ref()?, model, openrouter)
}

fn listed_reasoning(response: &Value, model: &str, openrouter: bool) -> Option<ReasoningSupport> {
    let entry = response
        .get("data")?
        .as_array()?
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str).map(str::trim) == Some(model))?;
    if openrouter
        || entry.get("reasoning").is_some_and(|reasoning| {
            reasoning.get("supported_efforts").is_some()
                || reasoning.get("default_effort").is_some()
        })
    {
        return Some(openrouter_reasoning(entry.get("reasoning")));
    }
    let effort = entry.get("effort")?;
    let default = effort
        .get("default_level")
        .and_then(|v| Effort::deserialize(v).ok());
    let Some(values) = effort.get("supported_levels").and_then(Value::as_array) else {
        return default.map(|level| ReasoningSupport::Unknown {
            default: Some(level),
        });
    };
    let mut levels = Vec::new();
    for value in values {
        if let Ok(level) = Effort::deserialize(value)
            && !levels.contains(&level)
        {
            levels.push(level);
        }
    }
    let default = default.filter(|level| levels.contains(level));
    Some(ReasoningSupport::Listed {
        levels,
        default,
        budget: None,
        can_disable: values
            .iter()
            .any(|level| matches!(level.as_str(), Some("off" | "none"))),
    })
}

fn openrouter_reasoning(metadata: Option<&Value>) -> ReasoningSupport {
    let Some(reasoning) = metadata.and_then(Value::as_object) else {
        return ReasoningSupport::None;
    };
    let default = reasoning
        .get("default_effort")
        .and_then(|v| Effort::deserialize(v).ok())
        .filter(|_| reasoning.get("default_enabled").and_then(Value::as_bool) != Some(false));
    // OpenRouter uses null for all efforts and omits the field for models without a selector.
    let values = match reasoning.get("supported_efforts") {
        Some(Value::Array(values)) => Some(values),
        Some(Value::Null) => None,
        _ => return ReasoningSupport::Unknown { default },
    };
    let levels: Vec<_> = [
        Effort::Minimal,
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ]
    .into_iter()
    .filter(|level| {
        values.is_none_or(|v| v.iter().any(|item| item.as_str() == Some(level.as_str())))
    })
    .collect();
    ReasoningSupport::Listed {
        default: default.filter(|level| levels.contains(level)),
        levels,
        budget: None,
        can_disable: reasoning.get("mandatory").and_then(Value::as_bool) != Some(true)
            && values.is_none_or(|v| v.iter().any(|item| item.as_str() == Some("none"))),
    }
}

fn specialized_kind(kind: &str) -> bool {
    matches!(
        kind,
        "image"
            | "video"
            | "embedding"
            | "speech"
            | "transcription"
            | "realtime"
            | "rerank"
            | "moderation"
    )
}

pub(super) fn is_specialized_model(id: &str) -> bool {
    // Use known capabilities for gateway aliases. An ID shared with a chat model is ambiguous.
    static SPECIALIZED_NAMES: LazyLock<HashSet<String>> = LazyLock::new(|| {
        let mut specialized = HashSet::new();
        let mut chat = HashSet::new();
        for model in Catalog::builtin().iter() {
            let name = model.id.rsplit('/').next().unwrap_or(&model.id);
            let details = &model.details;
            if details.kind.as_deref().is_some_and(specialized_kind)
                || details.output.is_some_and(|outputs| !outputs.text)
            {
                specialized.insert(name.to_ascii_lowercase());
            } else {
                chat.insert(name.to_ascii_lowercase());
            }
        }
        specialized.retain(|name| !chat.contains(name));
        specialized
    });
    let name = id.rsplit('/').next().unwrap_or(id).to_ascii_lowercase();
    SPECIALIZED_NAMES.contains(&name)
        || [
            "dall-e",
            "gpt-image",
            "grok-imagine",
            "qwen-image",
            "z-image",
            "stable-diffusion",
            "flux.1",
            "flux.2",
            "wan2",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || name
            .split(|character: char| !character.is_ascii_alphanumeric())
            .any(|part| {
                matches!(
                    part,
                    "embed"
                        | "embedding"
                        | "embeddings"
                        | "rerank"
                        | "reranker"
                        | "moderation"
                        | "whisper"
                        | "transcribe"
                        | "transcription"
                        | "tts"
                        | "sdxl"
                        | "imagen"
                        | "seedream"
                        | "seedance"
                        | "sora"
                        | "veo"
                        | "kling"
                        | "vidu"
                        | "hunyuanvideo"
                )
            })
}

fn listing_error(status: StatusCode) -> ListingError {
    match status.as_u16() {
        401 | 403 => ListingError::AccessDenied,
        404 => ListingError::unavailable("模型服务未提供模型列表，请检查 base_url。"),
        status => ListingError::Unavailable(format!("模型服务返回 HTTP {status}。")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_listing(id: &str) -> ParsedListing {
        let response = serde_json::json!({
            "object": "list", "vendor_metadata": {"revision": 7},
            "data": [
                {"id": id, "effort": {"supported_levels": ["low", "high"], "default_level": "high"}, "other": [1, 2]},
                {"id": "hidden", "output_modalities": ["image"], "vendor_info": true}
            ]
        });
        ParsedListing {
            models: parse_ids(&response).unwrap(),
            response,
        }
    }

    #[test]
    fn openrouter_efforts_follow_the_model_listing() {
        use Effort::*;
        let body = serde_json::json!({"data": [
            {"id": "deepseek/deepseek-v4.1-flash", "reasoning": {
                "mandatory": false, "default_enabled": true, "supported_efforts": ["max", "high", "low", "none"],
                "default_effort": "high"
            }},
            {"id": "all", "reasoning": {"mandatory": true, "supported_efforts": null}},
            {"id": "only-reasoning", "reasoning": {"mandatory": true}},
            {"id": "default-off", "reasoning": {"default_enabled": false, "default_effort": "high", "supported_efforts": ["high", "none"]}},
            {"id": "inconsistent", "reasoning": {"default_effort": "high", "supported_efforts": ["medium"]}},
            {"id": "plain"}
        ]});
        let lookup = |id| listed_reasoning(&body, id, true).unwrap();
        let flash = lookup("deepseek/deepseek-v4.1-flash");
        assert_eq!(flash.levels(), Some([Low, High, Max].as_slice()));
        assert_eq!(flash.default_effort(), Some(High));
        assert_eq!(flash.can_disable(), Some(true));
        let all = lookup("all");
        assert_eq!(
            all.levels(),
            Some([Minimal, Low, Medium, High, XHigh, Max].as_slice())
        );
        assert_eq!(all.default_effort(), None);
        assert_eq!(all.can_disable(), Some(false));
        assert!(matches!(
            lookup("only-reasoning"),
            ReasoningSupport::Unknown { default: None }
        ));
        assert_eq!(lookup("default-off").default_effort(), None);
        assert_eq!(lookup("inconsistent").default_effort(), None);
        assert_eq!(lookup("plain"), ReasoningSupport::None);
        assert!(listed_reasoning(&body, "missing", true).is_none());
        assert!(listed_reasoning(&body, "plain", false).is_none());
    }

    #[test]
    fn discovery_keeps_conversation_models_in_listing_order() {
        assert_eq!(
            discovered_ids(
                [
                    "gpt-4o",
                    " OpenAI/text-embedding-3-large ",
                    "cohere/rerank-v3.5",
                    "omni-moderation-latest",
                    "gpt-4o-mini-transcribe",
                    "whisper-1",
                    "gpt-4o-mini-tts",
                    "openai/gpt-image-1.5",
                    "dall-e-3",
                    "google/imagen-4.0-generate-001",
                    "black-forest-labs/FLUX.1-dev",
                    "doubao-seedance-1-0-pro",
                    "doubao-seedream-4-5",
                    "openai/sora-2-pro",
                    "Wan-AI/Wan2.2-I2V-A14B",
                    "google/gemini-2.5-flash-image",
                    "qwen-image-max",
                    "z-image-turbo",
                    "qwen2.5-vl-32b-instruct",
                    "gpt-audio",
                    "anthropic/claude-sonnet-4.5",
                    "local/unknown-alias:latest",
                    " gpt-4o ",
                    " ",
                ]
                .into_iter()
                .map(|id| ListedModel {
                    id: id.into(),
                    kind: None,
                    output_modalities: None,
                    architecture: None,
                    modalities: None,
                })
                .collect()
            ),
            [
                "gpt-4o",
                "qwen2.5-vl-32b-instruct",
                "gpt-audio",
                "anthropic/claude-sonnet-4.5",
                "local/unknown-alias:latest",
            ],
        );
    }

    #[test]
    fn discovery_requires_text_output_and_excludes_specialized_models() {
        let body = r#"{"data":[
            {"id":"custom-a","output_modalities":["image"]},
            {"id":"custom-b","input_modalities":["text"],"output_modalities":["audio"]},
            {"id":"gpt-image-1","output_modalities":["image","text"]},
            {"id":"custom-c","architecture":{"output_modalities":["image"]}},
            {"id":"custom-d","architecture":{"output_modalities":["text"]}},
            {"id":"custom-e","output_modalities":[]},
            {"id":"custom-f","output_modalities":null},
            {"id":"custom-g","architecture":"other vendor metadata"},
            {"id":"custom-malformed","output_modalities":"text"},
            {"id":"custom-h","output_modalities":["audio"],"architecture":{"output_modalities":["text"]}},
            {"id":"custom-i","type":"video","output_modalities":["text","video"]},
            {"id":"custom-j","architecture":{"modality":"text->video"}},
            {"id":"custom-k","architecture":{"output_modalities":null},"modalities":{"output":["image"]}},
            {"id":"custom-vision","type":{},"architecture":{"modality":"text+image->text"}}
        ]}"#;

        assert_eq!(
            parse_ids(&serde_json::from_str(body).unwrap()).unwrap(),
            ["custom-d", "custom-f", "custom-g", "custom-vision"],
        );
        assert!(parse_ids(&serde_json::json!({"data":[{"id":null}]})).is_err());
        assert!(
            parse_ids(&serde_json::json!({"data":null}))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn gemini_listing_keeps_generate_content_models_as_bare_ids() {
        let body = r#"{"models":[
            {"name":"models/gemini-fixture","supportedGenerationMethods":["generateContent","countTokens"]},
            {"name":"models/fixture-embedding","supportedGenerationMethods":["embedContent"]},
            {"name":"models/gemini-fixture"},
            {"name":"tunedModels/other"}
        ]}"#;
        assert_eq!(
            parse_gemini_ids(&serde_json::from_str(body).unwrap()).unwrap(),
            ["gemini-fixture"]
        );
    }

    #[test]
    fn discovery_reuses_disk_cache_and_refreshes_expired_listings() {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let cache = ListingCache::default();
                let directory = tempfile::tempdir().unwrap();
                let endpoint = Url::parse("https://example.test/v1").unwrap();
                let first = cache_file(
                    directory.path(),
                    &endpoint,
                    "fixture-a",
                    ProviderApi::Responses,
                );
                let second = cache_file(
                    directory.path(),
                    &endpoint,
                    "fixture-b",
                    ProviderApi::Responses,
                );

                let old_format = serde_json::json!({
                    "client_version": CLIENT_VERSION, "fetched_at": SystemTime::now(), "models": ["old-id"]
                });
                fs::write(&first, serde_json::to_vec(&old_format).unwrap()).unwrap();
                assert!(!SavedListing::read(&first).unwrap().fresh());
                let loaded = cache
                    .load(&first, false, async { Ok(test_listing("available")) })
                    .await;
                assert_eq!(loaded.models, ["available"]);
                assert!(loaded.warning.is_none());
                let saved = SavedListing::read(&first).unwrap().response.unwrap();
                assert_eq!(saved, test_listing("available").response);
                let support = listed_reasoning(&saved, "available", false).unwrap();
                assert_eq!(support.default_effort(), Some(Effort::High));
                assert_eq!(
                    support.named("low").unwrap().reasoning,
                    Some(Effort::Low.into())
                );

                let cache = ListingCache::default();
                let cached = cache
                    .load(&first, false, async { panic!("cache should be fresh") })
                    .await;
                assert_eq!(cached.models, ["available"]);

                let mut expired = SavedListing::read(&first).unwrap();
                expired.fetched_at -= MAX_AGE;
                expired.write(&first).unwrap();
                let retained = cache
                    .load(&first, false, async {
                        Err(ListingError::unavailable("service unavailable"))
                    })
                    .await;
                assert_eq!(retained.models, ["available"]);
                assert_eq!(retained.warning.as_deref(), Some("service unavailable"));
                assert!(!SavedListing::read(&first).unwrap().fresh());

                let refreshed = cache
                    .load(&first, false, async { Ok(test_listing("updated")) })
                    .await;
                assert_eq!(refreshed.models, ["updated"]);

                let isolated = cache
                    .load(&second, false, async {
                        Err(ListingError::unavailable("different credential"))
                    })
                    .await;
                assert!(isolated.models.is_empty());
                assert!(!second.exists());

                let denied = cache
                    .load(&first, true, async { Err(ListingError::AccessDenied) })
                    .await;
                assert!(denied.models.is_empty());
                assert!(!first.exists());
            });
    }
}
