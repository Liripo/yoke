use std::{collections::BTreeMap, env, fs, io, path::PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;

use crate::agent::AgentConfig;

#[derive(Default, Deserialize)]
struct FileConfig {
    model: Option<String>,
    base_url: Option<String>,
    api_key: Option<String>,
    provider: Option<String>,
    #[serde(default)]
    providers: BTreeMap<String, ProviderConfig>,
}

#[derive(Deserialize)]
struct ProviderConfig {
    model: Option<String>,
    base_url: String,
    api_key: Option<String>,
    api_key_env: Option<String>,
}

impl ProviderConfig {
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
    let mut file = read_config()?;
    let provider_name = provider_override.or(file.provider);
    let (model, base_url, api_key) = if let Some(name) = &provider_name {
        let provider = file.providers.remove(name).with_context(|| {
            format!(
                "unknown provider {name:?}; configure it under [providers] in ~/.yoke/config.toml"
            )
        })?;
        let api_key = provider
            .resolve_api_key()
            .with_context(|| format!("configure credentials for provider {name:?}"))?;
        let model = model_override
            .or(provider.model)
            .with_context(|| format!("pass --model <MODEL> or set model for provider {name:?}"))?;
        (model, provider.base_url, api_key)
    } else {
        let model = match model_override {
            Some(model) => Some(model),
            None => read_env("OPENAI_MODEL")?.or(file.model),
        }
        .context("pass --model <MODEL>, set OPENAI_MODEL, or set model in ~/.yoke/config.toml")?;
        let base_url = read_env("OPENAI_BASE_URL")?
            .or(file.base_url)
            .unwrap_or_else(|| "https://api.openai.com/v1".into());
        let api_key = match read_env("OPENAI_API_KEY")? {
            Some(key) => key,
            None => resolve_api_key(
                file.api_key
                    .as_deref()
                    .context("set OPENAI_API_KEY or api_key in ~/.yoke/config.toml")?,
            )?,
        };
        (model, base_url, api_key)
    };
    ensure!(!model.trim().is_empty(), "model must not be empty");
    ensure!(!api_key.trim().is_empty(), "API key must not be empty");
    ensure!(!base_url.trim().is_empty(), "base URL must not be empty");

    Ok((
        AgentConfig {
            base_url,
            api_key,
            model,
            work_dir,
        },
        provider_name,
    ))
}

fn read_config() -> Result<FileConfig> {
    let Some(home) = env::home_dir().filter(|path| !path.as_os_str().is_empty()) else {
        return Ok(FileConfig::default());
    };
    let path = home.join(".yoke").join("config.toml");
    let source = match fs::read_to_string(&path) {
        Ok(source) => source,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(FileConfig::default()),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };

    toml::from_str(&source).map_err(|error| {
        let location = error
            .span()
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
    })
}

fn resolve_api_key(value: &str) -> Result<String> {
    let Some(name) = value.strip_prefix('$') else {
        return Ok(value.to_owned());
    };

    let mut characters = name.bytes();
    ensure!(
        characters
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == b'_')
            && characters.all(|ch| ch.is_ascii_alphanumeric() || ch == b'_'),
        "api_key environment references must use $NAME"
    );
    read_api_key_env(name, "api_key")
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
    use super::{ProviderConfig, resolve_api_key};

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
