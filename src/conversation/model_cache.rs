use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{Arc, LazyLock, Mutex as SyncMutex},
    time::{Duration, Instant},
};

use nsh_core::prelude::JsObject;
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{sync::Mutex, time::timeout};
use url::Url;

use crate::config::{ModelOption, load_model_listing_config, parse_provider_base_url};

const MAX_AGE: Duration = Duration::from_secs(10 * 60);
const DEADLINE: Duration = Duration::from_secs(5);

static MODEL_CACHE: LazyLock<ListingCache> = LazyLock::new(ListingCache::default);

#[derive(JsObject)]
pub struct ModelDiscovery {
    pub models: Vec<ModelOption>,
    #[prop(skip_none)]
    pub warning: Option<String>,
}

#[derive(PartialEq, Eq, Hash)]
struct Scope {
    endpoint: String,
    credential: [u8; 32],
}

impl Scope {
    fn new(endpoint: String, api_key: &str) -> Self {
        Self {
            endpoint,
            credential: Sha256::digest(api_key.as_bytes()).into(),
        }
    }
}

#[derive(Default)]
struct ListingCache {
    entries: SyncMutex<HashMap<Scope, Arc<Mutex<CachedListing>>>>,
}

#[derive(Clone, Default)]
struct CachedListing {
    settled_at: Option<Instant>,
    models: Vec<String>,
    warning: Option<String>,
}

impl ListingCache {
    async fn load(
        &self,
        scope: Scope,
        refresh: bool,
        load: impl Future<Output = Result<Vec<String>, String>>,
    ) -> CachedListing {
        let requested_at = Instant::now();
        let entry = {
            let mut entries = self.entries.lock().expect("model cache lock");
            entries.entry(scope).or_default().clone()
        };
        let mut cached = entry.lock().await;
        // A request that settled while this caller was waiting also serves a forced refresh.
        if cached.settled_at.is_some_and(|settled| {
            settled >= requested_at || (!refresh && settled.elapsed() < MAX_AGE)
        }) {
            return cached.clone();
        }

        match load.await {
            Ok(models) => {
                cached.models = models;
                cached.warning = None;
            }
            Err(warning) => cached.warning = Some(warning),
        }
        cached.settled_at = Some(Instant::now());
        cached.clone()
    }
}

pub(super) async fn fetch(provider: Option<String>, refresh: bool) -> ModelDiscovery {
    let result = load_model_listing_config(provider).map(|(route, provider)| {
        listing_endpoint(&route.base_url).map(|endpoint| (route.api_key, provider, endpoint))
    });
    let (api_key, provider, endpoint) = match result {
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
    let scope = Scope::new(endpoint.as_str().trim_end_matches('/').into(), &api_key);
    let cached = MODEL_CACHE
        .load(scope, refresh, fetch_ids(&endpoint, &api_key))
        .await;
    ModelDiscovery {
        models: cached
            .models
            .iter()
            .filter_map(|id| ModelOption::new(id, provider.as_deref()))
            .collect(),
        warning: cached.warning,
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
    output_modalities: Option<Value>,
    architecture: Option<Value>,
}

impl ListedModel {
    fn supports_text(&self, id: &str) -> bool {
        self.output_modalities
            .as_ref()
            .or_else(|| self.architecture.as_ref()?.get("output_modalities"))
            .map_or_else(
                || !is_specialized_model(id),
                |outputs| {
                    outputs.as_array().is_some_and(|entries| {
                        entries.iter().any(|output| output.as_str() == Some("text"))
                    })
                },
            )
    }
}

pub(super) async fn fetch_ids(endpoint: &Url, api_key: &str) -> Result<Vec<String>, String> {
    timeout(DEADLINE, async {
        let base_url = endpoint.as_str().trim_end_matches('/');
        let bare_root = endpoint.path() == "/";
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
            .map_err(|_| "无法获取模型列表。".to_owned())?;
        let request = |url| client.get(url).bearer_auth(api_key).send();
        let connection_error = |_| "无法连接模型服务。".to_owned();
        let path = if bare_root { "/v1/models" } else { "/models" };
        let mut response = request(format!("{base_url}{path}"))
            .await
            .map_err(connection_error)?;
        if bare_root && response.status() == StatusCode::NOT_FOUND {
            response = request(format!("{base_url}/models"))
                .await
                .map_err(connection_error)?;
        }

        let status = response.status();
        if !status.is_success() {
            return Err(listing_warning(status));
        }

        let body = response
            .text()
            .await
            .map_err(|_| "无法获取模型列表。".to_owned())?;
        parse_ids(&body).map_err(|_| "模型服务返回的列表格式无效。".to_owned())
    })
    .await
    .map_err(|_| "获取模型列表超时。".to_owned())?
}

fn parse_ids(body: &str) -> serde_json::Result<Vec<String>> {
    let listing: ModelList = serde_json::from_str(body)?;
    Ok(discovered_ids(listing.data.unwrap_or_default()))
}

fn discovered_ids(models: Vec<ListedModel>) -> Vec<String> {
    let mut seen = HashSet::new();
    models
        .iter()
        .filter_map(|entry| {
            let id = entry.id.trim();
            (!id.is_empty() && entry.supports_text(id) && seen.insert(id)).then_some(id)
        })
        .map(str::to_owned)
        .collect()
}

fn is_specialized_model(id: &str) -> bool {
    // Without output metadata, keep unfamiliar names and exclude known specialized models.
    let name = id.rsplit('/').next().unwrap_or(id).to_ascii_lowercase();
    let name = name.split(':').next().unwrap_or(&name);
    [
        "dall-e-",
        "gpt-image-",
        "imagen-",
        "stable-diffusion-",
        "flux.1-",
        "flux.2-",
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
                )
            })
}

fn listing_warning(status: StatusCode) -> String {
    match status.as_u16() {
        401 | 403 => "模型服务拒绝了请求，请检查 API 密钥。".into(),
        404 => "模型服务未提供模型列表，请检查 base_url。".into(),
        status => format!("模型服务返回 HTTP {status}。"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    "gpt-audio",
                    "anthropic/claude-sonnet-4.5",
                    "local/unknown-alias:latest",
                    " gpt-4o ",
                    " ",
                ]
                .into_iter()
                .map(|id| ListedModel {
                    id: id.into(),
                    output_modalities: None,
                    architecture: None,
                })
                .collect()
            ),
            [
                "gpt-4o",
                "gpt-audio",
                "anthropic/claude-sonnet-4.5",
                "local/unknown-alias:latest",
            ],
        );
    }

    #[test]
    fn discovery_prefers_output_metadata_to_model_names() {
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
            {"id":"custom-h","output_modalities":["audio"],"architecture":{"output_modalities":["text"]}}
        ]}"#;

        assert_eq!(
            parse_ids(body).unwrap(),
            ["gpt-image-1", "custom-d", "custom-f", "custom-g"],
        );
        assert!(parse_ids(r#"{"data":[{"id":null}]}"#).is_err());
        assert!(parse_ids(r#"{"data":null}"#).unwrap().is_empty());
    }

    #[test]
    fn refresh_preserves_models_and_respects_credential_scope() {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let cache = ListingCache::default();
                let first = || Scope::new("https://example.test/v1".into(), "fixture-a");
                let second = || Scope::new("https://example.test/v1".into(), "fixture-b");

                let loaded = cache
                    .load(first(), false, async { Ok(vec!["available".into()]) })
                    .await;
                assert_eq!(loaded.models, ["available"]);
                assert!(loaded.warning.is_none());

                let retained = cache
                    .load(first(), true, async { Err("service unavailable".into()) })
                    .await;
                assert_eq!(retained.models, ["available"]);
                assert_eq!(retained.warning.as_deref(), Some("service unavailable"));

                let cached = cache
                    .load(first(), false, async { panic!("cache should be fresh") })
                    .await;
                assert_eq!(cached.models, ["available"]);

                let isolated = cache
                    .load(second(), false, async {
                        Err("different credential".into())
                    })
                    .await;
                assert!(isolated.models.is_empty());
            });
    }
}
