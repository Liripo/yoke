mod editor;

use std::{
    collections::{BTreeMap, HashSet},
    env, fs, io,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, ensure};
use nsh_core::prelude::JsObject;
use serde::Deserialize;
use url::Url;

use crate::agent::AgentConfig;
use crate::permissions::CommandRule;

pub(crate) use editor::{
    ProviderSettings, config_revision, load_provider_settings, save_command_rule,
    save_default_model, save_project_trust, save_provider, save_skill_enabled,
};

pub(crate) fn expand_home(path: &Path) -> PathBuf {
    if let (Ok(relative), Some(home)) = (path.strip_prefix("~"), env::home_dir()) {
        return home.join(relative);
    }
    path.to_owned()
}

pub(crate) fn display_path(path: &Path) -> String {
    if let Some(home) = env::home_dir()
        && let Ok(relative) = path.strip_prefix(home.canonicalize().unwrap_or(home))
    {
        return Path::new("~").join(relative).to_string_lossy().into_owned();
    }
    path.to_string_lossy().into_owned()
}

#[derive(Default, Deserialize)]
struct FileConfig {
    model: Option<String>,
    #[serde(default)]
    models: Vec<String>,
    base_url: Option<String>,
    api_key: Option<String>,
    provider: Option<String>,
    #[serde(default)]
    providers: BTreeMap<String, ProviderConfig>,
    #[serde(default)]
    projects: BTreeMap<String, ProjectConfig>,
    #[serde(default)]
    skills: SkillsConfig,
}

#[derive(Default, Deserialize)]
struct SkillsConfig {
    #[serde(default)]
    config: Vec<SkillConfig>,
}

#[derive(Deserialize)]
struct SkillConfig {
    path: PathBuf,
    enabled: bool,
}

pub(crate) fn disabled_skill_paths() -> Result<HashSet<PathBuf>> {
    Ok(read_config()?
        .skills
        .config
        .into_iter()
        .filter(|skill| !skill.enabled)
        .map(|skill| expand_home(&skill.path))
        .collect())
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProjectTrust {
    Trusted,
    Untrusted,
}

#[derive(Deserialize)]
struct ProjectConfig {
    trust_level: Option<ProjectTrust>,
    #[serde(default)]
    command_approvals: Vec<CommandRule>,
}

#[derive(Deserialize)]
struct CommandRulesConfig {
    #[serde(default)]
    projects: BTreeMap<String, ProjectConfig>,
}

pub(crate) fn command_rules(directory: &str) -> Result<Vec<CommandRule>> {
    let mut rules = read_config()?
        .projects
        .remove(directory)
        .map(|project| project.command_approvals)
        .unwrap_or_default();
    if let Some(path) = command_rules_path() {
        let mut saved = parse_command_rules(&path, &read_config_source(&path)?)?;
        if let Some(project) = saved.projects.remove(directory) {
            rules.extend(project.command_approvals);
        }
    }
    Ok(rules)
}

fn command_rules_path() -> Option<PathBuf> {
    config_path().map(|path| path.with_file_name("rules").join("commands.toml"))
}

fn parse_command_rules(path: &Path, source: &str) -> Result<CommandRulesConfig> {
    toml::from_str(source).map_err(|error| config_parse_error(path, source, error.span()))
}

pub(crate) enum TerminalProject {
    Standalone,
    TrustRequired(PathBuf),
    Trusted(PathBuf),
    Untrusted(PathBuf),
}

pub(crate) fn terminal_project(directory: &Path) -> Result<TerminalProject> {
    let config = read_config()?;
    // A directory entry takes precedence over its Git project's trust entry.
    for candidate in directory.ancestors() {
        let repository = match candidate.join(".git").symlink_metadata() {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error).context("检查 Git 项目目录失败"),
        };
        if candidate == directory || repository {
            let key = candidate.to_string_lossy();
            if let Some(project) = config.projects.get(key.as_ref()) {
                match project.trust_level {
                    Some(ProjectTrust::Trusted) => {
                        return Ok(TerminalProject::Trusted(candidate.to_owned()));
                    }
                    Some(ProjectTrust::Untrusted) => {
                        return Ok(TerminalProject::Untrusted(candidate.to_owned()));
                    }
                    None => {}
                }
            }
        }
        if repository {
            return Ok(TerminalProject::TrustRequired(candidate.to_owned()));
        }
    }
    Ok(TerminalProject::Standalone)
}

#[derive(Deserialize)]
struct ProviderConfig {
    model: Option<String>,
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    base_url: String,
    api_key: Option<String>,
    api_key_env: Option<String>,
}

#[derive(Debug, PartialEq, Eq, JsObject)]
pub struct ModelOption {
    pub model: String,
    #[prop(skip_none)]
    pub provider: Option<String>,
}

impl ModelOption {
    pub(crate) fn new(model: &str, provider: Option<&str>) -> Option<Self> {
        let model = model.trim();
        (!model.is_empty()).then(|| Self {
            model: model.to_owned(),
            provider: provider.map(str::to_owned),
        })
    }
}

#[derive(JsObject)]
pub struct ModelCatalog {
    #[prop(skip_none)]
    pub current: Option<ModelOption>,
    pub models: Vec<ModelOption>,
    pub providers: Vec<String>,
    #[prop(skip_none)]
    pub configured_provider: Option<String>,
}

pub(crate) struct ProviderEndpoint {
    pub base_url: String,
    pub api_key: String,
}

impl ProviderEndpoint {
    fn validate(self) -> Result<Self> {
        ensure!(!self.api_key.trim().is_empty(), "API key must not be empty");
        ensure!(
            !self.base_url.trim().is_empty(),
            "base URL must not be empty"
        );
        Ok(self)
    }
}

pub(crate) fn parse_provider_base_url(base_url: &str) -> Option<Url> {
    Url::parse(base_url).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

impl FileConfig {
    fn provider(&self, name: &str) -> Result<&ProviderConfig> {
        self.providers.get(name).with_context(|| {
            format!(
                "unknown provider {name:?}; configure it under [providers] in ~/.yoke/config.toml"
            )
        })
    }

    fn model_catalog(&self, env_model: Option<&str>) -> Result<ModelCatalog> {
        let name = self.provider.as_deref();
        let current = match name {
            Some(name) => self.provider(name)?.model.as_deref(),
            None => env_model.or(self.model.as_deref()),
        }
        .and_then(|model| ModelOption::new(model, name));

        let mut models = Vec::new();
        let mut add = |model, provider| {
            if let Some(option) = ModelOption::new(model, provider)
                && !models.contains(&option)
            {
                models.push(option);
            }
        };
        for model in env_model
            .into_iter()
            .chain(self.model.as_deref())
            .chain(self.models.iter().map(String::as_str))
        {
            add(model, None);
        }
        for (name, provider) in &self.providers {
            for model in provider
                .model
                .as_deref()
                .into_iter()
                .chain(provider.models.iter().map(String::as_str))
            {
                add(model, Some(name.as_str()));
            }
        }
        Ok(ModelCatalog {
            current,
            models,
            providers: self.providers.keys().cloned().collect(),
            configured_provider: self.provider.clone(),
        })
    }
}

pub(crate) fn load_model_listing_config(
    provider_override: Option<String>,
) -> Result<(ProviderEndpoint, Option<String>)> {
    let file = read_config()?;
    let provider = match provider_override {
        Some(name) if name.is_empty() => None,
        Some(name) => Some(name),
        None => file.provider.clone(),
    };
    let endpoint = match provider.as_deref() {
        Some(name) => file.provider(name)?.endpoint(name)?,
        None => file.top_level_endpoint()?,
    };
    Ok((endpoint.validate()?, provider))
}

pub(crate) fn load_draft_model_listing_config(
    base_url: &str,
    api_key: Option<&str>,
    saved_provider: Option<&str>,
) -> Result<(Url, String)> {
    let endpoint =
        parse_provider_base_url(base_url.trim()).context("请输入有效的 HTTP 或 HTTPS 地址。")?;
    let key = match api_key.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => resolve_api_key(key),
        None => {
            let name = saved_provider.context("请先填写 API 密钥。")?;
            read_config()?.provider(name)?.listing_api_key(&endpoint)
        }
    }?;
    ensure!(!key.trim().is_empty(), "API 密钥不能为空。");
    Ok((endpoint, key))
}

pub fn load_model_catalog() -> Result<ModelCatalog> {
    read_config()?.model_catalog(read_env("OPENAI_MODEL")?.as_deref())
}

impl ProviderConfig {
    fn endpoint(&self, name: &str) -> Result<ProviderEndpoint> {
        Ok(ProviderEndpoint {
            api_key: self
                .resolve_api_key()
                .with_context(|| format!("configure credentials for provider {name:?}"))?,
            base_url: self.base_url.clone(),
        })
    }

    fn listing_api_key(&self, endpoint: &Url) -> Result<String> {
        ensure!(
            parse_provider_base_url(self.base_url.trim())
                .is_some_and(|saved| saved.origin() == endpoint.origin()),
            "服务地址已更换，请为新地址填写 API 密钥。"
        );
        self.resolve_api_key()
    }

    fn resolve_api_key(&self) -> Result<String> {
        match (&self.api_key, &self.api_key_env) {
            (Some(key), None) => resolve_api_key(key),
            (None, Some(name)) => {
                ensure!(
                    !name.is_empty() && !name.contains(['=', '\0']),
                    "api_key_env must contain an environment variable name"
                );
                read_api_key_env(name, "api_key_env")
            }
            _ => anyhow::bail!("set exactly one of api_key or api_key_env"),
        }
    }
}

pub fn load_agent_config(model_override: Option<String>, work_dir: PathBuf) -> Result<AgentConfig> {
    load_provider_config(None, model_override, work_dir).map(|(config, _)| config)
}

pub fn load_provider_config(
    provider_override: Option<String>,
    model_override: Option<String>,
    work_dir: PathBuf,
) -> Result<(AgentConfig, Option<String>)> {
    let file = read_config()?;
    let provider_name = provider_override.or_else(|| file.provider.clone());
    let config = resolve_agent_config(file, provider_name.as_deref(), model_override, work_dir)?;
    Ok((config, provider_name))
}

pub fn load_top_level_config(
    model_override: Option<String>,
    work_dir: PathBuf,
) -> Result<AgentConfig> {
    resolve_agent_config(read_config()?, None, model_override, work_dir)
}

fn resolve_agent_config(
    file: FileConfig,
    provider_name: Option<&str>,
    model_override: Option<String>,
    work_dir: PathBuf,
) -> Result<AgentConfig> {
    let (model, endpoint) = if let Some(name) = provider_name {
        let provider = file.provider(name)?;
        let endpoint = provider.endpoint(name)?;
        let model = model_override
            .or_else(|| provider.model.clone())
            .with_context(|| format!("pass --model <MODEL> or set model for provider {name:?}"))?;
        (model, endpoint)
    } else {
        let model = match model_override {
            Some(model) => Some(model),
            None => read_env("OPENAI_MODEL")?.or_else(|| file.model.clone()),
        }
        .context("pass --model <MODEL>, set OPENAI_MODEL, or set model in ~/.yoke/config.toml")?;
        (model, file.top_level_endpoint()?)
    };
    ensure!(!model.trim().is_empty(), "model must not be empty");
    let ProviderEndpoint { base_url, api_key } = endpoint.validate()?;

    Ok(AgentConfig {
        base_url,
        api_key,
        model,
        work_dir,
    })
}

impl FileConfig {
    fn top_level_endpoint(&self) -> Result<ProviderEndpoint> {
        let base_url = read_env("OPENAI_BASE_URL")?
            .or_else(|| self.base_url.clone())
            .unwrap_or_else(|| "https://api.openai.com/v1".into());
        let api_key = match read_env("OPENAI_API_KEY")? {
            Some(key) => key,
            None => resolve_api_key(
                self.api_key
                    .as_deref()
                    .context("set OPENAI_API_KEY or api_key in ~/.yoke/config.toml")?,
            )?,
        };
        Ok(ProviderEndpoint { base_url, api_key })
    }
}

fn read_config() -> Result<FileConfig> {
    let Some(path) = config_path() else {
        return Ok(FileConfig::default());
    };
    parse_file_config(&path, &read_config_source(&path)?)
}

pub(crate) fn config_path() -> Option<PathBuf> {
    env::home_dir()
        .filter(|path| !path.as_os_str().is_empty())
        .map(|home| home.join(".yoke").join("config.toml"))
}

fn read_config_source(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(source) => Ok(source),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

fn parse_file_config(path: &Path, source: &str) -> Result<FileConfig> {
    toml::from_str(source).map_err(|error| config_parse_error(path, source, error.span()))
}

fn config_parse_error(path: &Path, source: &str, span: Option<Range<usize>>) -> anyhow::Error {
    let location = span
        .map(|span| {
            let line = source
                .bytes()
                .take(span.start)
                .filter(|&byte| byte == b'\n')
                .count()
                + 1;
            format!(" at line {line}")
        })
        .unwrap_or_default();
    anyhow!("invalid TOML configuration in {}{location}", path.display())
}

fn resolve_api_key(value: &str) -> Result<String> {
    match api_key_env_reference(value)? {
        Some(name) => read_api_key_env(name, "api_key"),
        None => Ok(value.to_owned()),
    }
}

fn api_key_env_reference(value: &str) -> Result<Option<&str>> {
    let Some(name) = value.strip_prefix('$') else {
        return Ok(None);
    };
    let mut characters = name.bytes();
    ensure!(
        characters
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == b'_')
            && characters.all(|ch| ch.is_ascii_alphanumeric() || ch == b'_'),
        "api_key environment references must use $NAME"
    );
    Ok(Some(name))
}

fn read_api_key_env(name: &str, field: &str) -> Result<String> {
    env::var(name).map_err(|error| match error {
        env::VarError::NotPresent => anyhow!("set the environment variable named by {field}"),
        env::VarError::NotUnicode(_) => {
            anyhow!("the environment variable named by {field} must be valid Unicode")
        }
    })
}

fn read_env(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(anyhow!("{name} must be valid Unicode")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FileConfig, ModelOption, ProviderConfig, load_draft_model_listing_config,
        resolve_agent_config, resolve_api_key,
    };

    #[test]
    fn model_listing_uses_explicit_draft_credentials_without_a_saved_provider() {
        let (url, key) = load_draft_model_listing_config(
            " https://draft.example/v1 ",
            Some(" fixture-key "),
            None,
        )
        .unwrap();
        assert_eq!(url.as_str(), "https://draft.example/v1");
        assert_eq!(key, "fixture-key");
        assert!(load_draft_model_listing_config("https://draft.example", None, None).is_err());
        let error = load_draft_model_listing_config(
            "https://fixture-secret@draft.example",
            Some("fixture-key"),
            None,
        )
        .unwrap_err();
        assert!(!error.to_string().contains("fixture-secret"));
    }

    #[test]
    fn model_listing_only_reuses_credentials_on_the_saved_origin() {
        let provider: ProviderConfig = toml::from_str(
            r#"base_url = "https://service.example/v1"
            api_key = "fixture-key""#,
        )
        .unwrap();
        let same_origin = "https://service.example:443/alternate/v1".parse().unwrap();
        assert_eq!(
            provider.listing_api_key(&same_origin).unwrap(),
            "fixture-key"
        );
        for changed in [
            "http://service.example/v1",
            "https://service.example:444/v1",
            "https://other.example/v1",
        ] {
            assert!(provider.listing_api_key(&changed.parse().unwrap()).is_err());
        }
    }

    #[test]
    fn catalog_keeps_provider_routes_distinct_and_skips_blank_models() {
        let file: FileConfig = toml::from_str(
            r#"
            model = "shared"
            models = ["  shared  ", "alternate", " "]
            provider = "second"

            [providers.first]
            model = "shared"
            models = ["shared", "first-only"]
            base_url = "https://first.example"
            api_key_env = "YOKE_FIXTURE_KEY_NOT_SET"

            [providers.second]
            model = " shared "
            base_url = "https://second.example"
            "#,
        )
        .unwrap();
        let catalog = file.model_catalog(Some("env-model")).unwrap();
        assert_eq!(catalog.current, ModelOption::new("shared", Some("second")));
        assert_eq!(catalog.providers, ["first", "second"]);
        assert_eq!(catalog.configured_provider.as_deref(), Some("second"));
        let models = catalog
            .models
            .iter()
            .map(|option| (option.model.as_str(), option.provider.as_deref()))
            .collect::<Vec<_>>();
        assert_eq!(
            models,
            [
                ("env-model", None),
                ("shared", None),
                ("alternate", None),
                ("shared", Some("first")),
                ("first-only", Some("first")),
                ("shared", Some("second")),
            ]
        );
    }

    #[test]
    fn catalog_uses_environment_then_file_default_for_top_level_route() {
        let file: FileConfig = toml::from_str(r#"model = "file-model""#).unwrap();
        assert_eq!(
            file.model_catalog(Some("env-model")).unwrap().current,
            ModelOption::new("env-model", None)
        );
        assert_eq!(
            file.model_catalog(None).unwrap().current,
            ModelOption::new("file-model", None)
        );
    }

    #[test]
    fn catalog_lists_models_without_a_default() {
        let file: FileConfig = toml::from_str(r#"models = ["choice"]"#).unwrap();
        let catalog = file.model_catalog(None).unwrap();
        assert!(catalog.current.is_none());
        assert_eq!(catalog.models, [ModelOption::new("choice", None).unwrap()]);
    }

    #[test]
    fn explicit_model_uses_selected_provider_endpoint_and_credentials() {
        let file: FileConfig = toml::from_str(
            r#"
            provider = "first"

            [providers.first]
            model = "default"
            base_url = "https://first.example"
            api_key = "first-key"

            [providers.second]
            models = ["choice"]
            base_url = "https://second.example"
            api_key = "second-key"
            "#,
        )
        .unwrap();
        let config =
            resolve_agent_config(file, Some("second"), Some("choice".into()), ".".into()).unwrap();
        assert_eq!(config.model, "choice");
        assert_eq!(config.base_url, "https://second.example");
        assert_eq!(config.api_key, "second-key");
    }

    #[test]
    fn api_key_accepts_a_literal() {
        assert_eq!(resolve_api_key("sk-fixture-key").unwrap(), "sk-fixture-key");
    }

    #[test]
    fn api_key_environment_references_do_not_echo_the_supplied_value() {
        for value in [
            "$YOKE_FIXTURE_API_KEY_NOT_SET_7A91",
            "${YOKE_FIXTURE_API_KEY_NOT_SET_7A91}",
        ] {
            let error = resolve_api_key(value).unwrap_err();
            assert!(
                !format!("{error:#}").contains("YOKE_FIXTURE_API_KEY_NOT_SET_7A91"),
                "credential configuration error echoed the supplied value"
            );
        }
    }

    #[test]
    fn credential_errors_do_not_echo_api_key_env() {
        let fake_key = "sk-fixture-key-that-must-not-appear";
        let provider = ProviderConfig {
            model: None,
            models: Vec::new(),
            base_url: String::new(),
            api_key: None,
            api_key_env: Some(fake_key.into()),
        };

        let error = provider.resolve_api_key().unwrap_err();
        assert!(
            !format!("{error:#}").contains(fake_key),
            "credential configuration error echoed the supplied value"
        );
    }
}
