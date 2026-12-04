use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use crate::permissions::CommandRule;
use anyhow::{Context, Result, ensure};
use nsh_core::prelude::JsObject;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, TableLike, Value};

use super::{
    FileConfig, ProviderApi, api_key_env_reference, command_rules_path, config_parse_error,
    config_path, parse_command_rules, parse_file_config, parse_provider_base_url, read_config,
    read_config_source, read_env,
};

static CONFIG_REVISION: AtomicU64 = AtomicU64::new(0);

#[derive(JsObject)]
pub struct ProviderSettings {
    #[prop(skip_none)]
    pub default_provider: Option<String>,
    #[prop(skip_none)]
    pub top_level_model: Option<String>,
    pub top_level_models: Vec<String>,
    #[prop(skip_none)]
    pub environment_model: Option<String>,
    pub providers: Vec<ProviderEntry>,
}

#[derive(JsObject)]
pub struct ProviderEntry {
    pub name: String,
    pub base_url: String,
    pub api: String,
    #[prop(skip_none)]
    pub model: Option<String>,
    pub models: Vec<String>,
    pub has_credentials: bool,
}

impl ProviderSettings {
    fn from_config(config: FileConfig, environment_model: Option<String>) -> Self {
        Self {
            default_provider: config.provider,
            top_level_model: clean_optional(config.model.as_deref()).map(str::to_owned),
            top_level_models: clean_models(&config.models),
            environment_model,
            providers: config
                .providers
                .into_iter()
                .map(|(name, provider)| {
                    let base_url = provider.base_url.trim();
                    let base_url = parse_provider_base_url(base_url)
                        .map(|_| base_url.to_owned())
                        .unwrap_or_default();
                    ProviderEntry {
                        name,
                        base_url,
                        api: provider.api.as_str().into(),
                        model: clean_optional(provider.model.as_deref()).map(str::to_owned),
                        models: clean_models(&provider.models),
                        has_credentials: clean_optional(provider.api_key.as_deref()).is_some()
                            || clean_optional(provider.api_key_env.as_deref()).is_some(),
                    }
                })
                .collect(),
        }
    }
}

pub(crate) fn config_revision() -> u64 {
    CONFIG_REVISION.load(Ordering::Acquire)
}

pub(crate) fn load_provider_settings() -> Result<ProviderSettings> {
    Ok(ProviderSettings::from_config(
        read_config()?,
        read_env("OPENAI_MODEL")?,
    ))
}

pub(crate) fn save_provider(
    name: &str,
    base_url: &str,
    model: &str,
    models: &[String],
    api_key: Option<&str>,
    create: bool,
    make_default: bool,
    api: Option<ProviderApi>,
) -> Result<ProviderSettings> {
    let path = config_path().context("cannot locate ~/.yoke/config.toml")?;
    update_config(&path, read_env("OPENAI_MODEL")?, |doc| {
        edit_provider(doc, name, base_url, model, models, api_key, create)?;
        let name = if create { name.trim() } else { name };
        if let Some(api) = api {
            set_string(provider_table(doc, name)?, "api", api.as_str());
        }
        if make_default {
            edit_default_model(doc, name, model)?;
        }
        Ok(())
    })
}

pub(crate) fn remove_provider(name: &str) -> Result<ProviderSettings> {
    let path = config_path().context("cannot locate ~/.yoke/config.toml")?;
    update_config(&path, read_env("OPENAI_MODEL")?, |doc| {
        remove_provider_entry(doc, name);
        Ok(())
    })
}

fn remove_provider_entry(doc: &mut DocumentMut, name: &str) {
    if let Some(providers) = doc.get_mut("providers").and_then(Item::as_table_like_mut) {
        providers.remove(name);
    }
    if doc.get("provider").and_then(Item::as_str) == Some(name) {
        doc.remove("provider");
    }
}

pub(crate) fn save_default_model(provider: &str, model: &str) -> Result<ProviderSettings> {
    let path = config_path().context("cannot locate ~/.yoke/config.toml")?;
    let environment_model = read_env("OPENAI_MODEL")?;
    let use_environment = provider.is_empty()
        && clean_optional(environment_model.as_deref()).is_some_and(|value| value == model.trim());
    update_config(&path, environment_model, |doc| {
        if use_environment {
            doc.remove("provider");
            Ok(())
        } else {
            edit_default_model(doc, provider, model)
        }
    })
}

pub(crate) fn save_project_trust(directory: &Path) -> Result<()> {
    let path = config_path().context("cannot locate ~/.yoke/config.toml")?;
    let directory = directory.to_str().context("目录路径必须为有效的 UTF-8。")?;
    update_config(&path, None, |doc| {
        let project = project_table(doc, directory)?;
        ensure!(
            project.get("trust_level").and_then(Item::as_str) != Some("untrusted"),
            "此目录已标记为不受信任。"
        );
        set_string(project, "trust_level", "trusted");
        Ok(())
    })?;
    Ok(())
}

pub(crate) fn save_skill_enabled(skill_path: &str, enabled: bool) -> Result<()> {
    let path = config_path().context("cannot locate ~/.yoke/config.toml")?;
    update_toml(&path, parse_file_config, |doc| {
        let skills = doc
            .entry("skills")
            .or_insert_with(|| {
                let mut table = Table::new();
                table.set_implicit(true);
                Item::Table(table)
            })
            .as_table_like_mut()
            .context("skills 必须为 TOML 表。")?;
        let overrides = skills
            .entry("config")
            .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
            .as_array_of_tables_mut()
            .context("skills.config 必须为 TOML 表的数组。")?;
        overrides.retain(|item| {
            item.get("path")
                .and_then(Item::as_str)
                .is_none_or(|path| super::expand_home(Path::new(path)) != Path::new(skill_path))
        });
        if !enabled {
            let mut item = Table::new();
            set_string(&mut item, "path", skill_path);
            set_value(&mut item, "enabled", false.into());
            overrides.push(item);
        }
        if overrides.is_empty() {
            skills.remove("config");
        }
        Ok(())
    })?;
    Ok(())
}

pub(crate) fn save_command_rule(directory: &str, rule: &CommandRule) -> Result<()> {
    let path = command_rules_path().context("cannot locate ~/.yoke/rules/commands.toml")?;
    update_toml(&path, parse_command_rules, |doc| {
        let rules = project_table(doc, directory)?
            .entry("command_approvals")
            .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
            .as_array_of_tables_mut()
            .context("command_approvals 必须为 TOML 表的数组。")?;
        let exists = rules.iter().any(|existing| {
            existing.get("scope").and_then(Item::as_str) == Some(rule.scope.name())
                && existing
                    .get("prefix")
                    .and_then(Item::as_array)
                    .is_some_and(|prefix| {
                        prefix
                            .iter()
                            .map(Value::as_str)
                            .eq(rule.prefix.iter().map(|word| Some(word.as_str())))
                    })
        });
        if !exists {
            let mut item = Table::new();
            set_string(&mut item, "scope", rule.scope.name());
            let prefix: Array = rule.prefix.iter().map(String::as_str).collect();
            set_value(&mut item, "prefix", Value::Array(prefix));
            rules.push(item);
        }
        Ok(())
    })?;
    Ok(())
}

fn project_table<'a>(doc: &'a mut DocumentMut, directory: &str) -> Result<&'a mut dyn TableLike> {
    let projects = doc
        .entry("projects")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .context("projects 必须为 TOML 表。")?;
    projects
        .entry(directory)
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .context("项目配置必须为 TOML 表。")
}

fn edit_provider(
    doc: &mut DocumentMut,
    name: &str,
    base_url: &str,
    model: &str,
    models: &[String],
    api_key: Option<&str>,
    create: bool,
) -> Result<()> {
    let name = if create { name.trim() } else { name };
    ensure!(!name.is_empty(), "Provider 名称不能为空。");
    ensure!(
        !create || !name.chars().any(char::is_control),
        "Provider 名称不能包含控制字符。"
    );
    let base_url = base_url.trim();
    ensure!(
        parse_provider_base_url(base_url).is_some(),
        "请输入 HTTP 或 HTTPS 地址，地址中不能包含凭据、查询参数或片段。"
    );
    let api_key = clean_optional(api_key);
    if let Some(key) = api_key {
        api_key_env_reference(key)?;
        ensure!(
            !key.chars().any(char::is_control),
            "API Key 不能包含控制字符。"
        );
    }

    if create {
        if !doc.contains_key("providers") {
            let mut providers = Table::new();
            providers.set_implicit(true);
            doc.insert("providers", Item::Table(providers));
        }
        let providers = doc
            .get_mut("providers")
            .and_then(Item::as_table_like_mut)
            .context("providers 必须是 TOML 表。")?;
        ensure!(!providers.contains_key(name), "该 Provider 名称已存在。");
        let mut provider = Table::new();
        provider.set_dotted(providers.is_dotted());
        providers.insert(name, Item::Table(provider));
    }

    let provider = provider_table(doc, name)?;
    set_string(provider, "base_url", base_url);
    let model = model.trim();
    if model.is_empty() {
        provider.remove("model");
    } else {
        set_string(provider, "model", model);
    }
    set_models(provider, clean_models(models));
    if let Some(key) = api_key {
        set_string(provider, "api_key", key);
        provider.remove("api_key_env");
    }
    Ok(())
}

fn edit_default_model(doc: &mut DocumentMut, provider: &str, model: &str) -> Result<()> {
    let model = model.trim();
    ensure!(!model.is_empty(), "默认模型不能为空。");
    if provider.is_empty() {
        doc.remove("provider");
        set_string(doc.as_table_mut(), "model", model);
    } else {
        set_string(provider_table(doc, provider)?, "model", model);
        set_string(doc.as_table_mut(), "provider", provider);
    }
    Ok(())
}

fn provider_table<'a>(doc: &'a mut DocumentMut, name: &str) -> Result<&'a mut dyn TableLike> {
    doc.get_mut("providers")
        .and_then(Item::as_table_like_mut)
        .and_then(|providers| providers.get_mut(name))
        .and_then(Item::as_table_like_mut)
        .context("找不到该 Provider。")
}

fn clean_optional(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn clean_models(models: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    models
        .iter()
        .map(|model| model.trim())
        .filter(|model| !model.is_empty() && seen.insert(*model))
        .map(str::to_owned)
        .collect()
}

fn set_string(table: &mut dyn TableLike, key: &str, value: &str) {
    if table.get(key).and_then(Item::as_str) != Some(value) {
        set_value(table, key, value.into());
    }
}

fn set_models(table: &mut dyn TableLike, models: Vec<String>) {
    let item = table.get("models");
    let unchanged = match item.and_then(Item::as_array) {
        Some(array) => array
            .iter()
            .map(Value::as_str)
            .eq(models.iter().map(|model| Some(model.as_str()))),
        None => item.is_none() && models.is_empty(),
    };
    if !unchanged {
        let array: Array = models.into_iter().collect();
        set_value(table, "models", Value::Array(array));
    }
}

fn set_value(table: &mut dyn TableLike, key: &str, mut value: Value) {
    if let Some(existing) = table.get_mut(key).and_then(Item::as_value_mut) {
        *value.decor_mut() = existing.decor().clone();
        *existing = value;
    } else {
        table.insert(key, Item::Value(value));
    }
}

fn update_config(
    path: &Path,
    environment_model: Option<String>,
    edit: impl FnOnce(&mut DocumentMut) -> Result<()>,
) -> Result<ProviderSettings> {
    let config = update_toml(path, parse_file_config, edit)?;
    CONFIG_REVISION.fetch_add(1, Ordering::AcqRel);
    Ok(ProviderSettings::from_config(config, environment_model))
}

fn update_toml<T>(
    path: &Path,
    parse: impl FnOnce(&Path, &str) -> Result<T>,
    edit: impl FnOnce(&mut DocumentMut) -> Result<()>,
) -> Result<T> {
    let path = resolve_write_path(path)?;
    let parent = path.parent().context("找不到 Yoke 配置目录。")?;
    fs::create_dir_all(parent).context("创建 Yoke 配置目录失败。")?;
    let mut lock_name = path
        .file_name()
        .context("找不到 Yoke 配置文件名。")?
        .to_os_string();
    lock_name.push(".lock");
    let lock_path = parent.join(lock_name);
    ensure!(!lock_path.is_symlink(), "Yoke 配置锁必须为普通文件。");
    let mut options = fs::OpenOptions::new();
    options.create(true).read(true).write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options.open(lock_path).context("打开 Yoke 配置锁失败。")?;
    ensure!(lock.metadata()?.is_file(), "Yoke 配置锁必须为普通文件。");
    lock.lock().context("锁定 Yoke 配置文件失败。")?;
    let source = read_config_source(&path)?;
    let mut doc = source
        .parse::<DocumentMut>()
        .map_err(|error| config_parse_error(&path, &source, error.span()))?;
    edit(&mut doc)?;
    let updated = doc.to_string();
    let config = parse(&path, &updated)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(updated.as_bytes())?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(&path)
        .context("保存 Yoke 配置文件失败。")?;
    Ok(config)
}

fn resolve_write_path(path: &Path) -> Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(path) => {
            ensure!(path.is_file(), "Yoke 配置路径必须指向普通文件。");
            Ok(path)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            Ok(path.to_owned())
        }
        Err(error) => Err(error).with_context(|| format!("resolve {}", path.display())),
    }
}

#[cfg(test)]
#[path = "editor_tests.rs"]
mod tests;
