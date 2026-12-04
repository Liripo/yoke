use super::*;

#[test]
fn removing_a_provider_clears_only_its_own_default_and_preserves_the_fallback() {
    let mut doc: DocumentMut = r#"
provider = "service.one"
model = "local-fallback"

[providers."service.one"]
base_url = "https://one.example/v1"
api_key = "fixture-key"

[providers."service.two"]
base_url = "https://two.example/v1"
"#
    .parse()
    .unwrap();
    remove_provider_entry(&mut doc, "service.two");
    assert_eq!(doc["provider"].as_str(), Some("service.one"));
    assert!(doc["providers"].get("service.two").is_none());
    remove_provider_entry(&mut doc, "service.one");
    remove_provider_entry(&mut doc, "service.one");
    let config: FileConfig = toml::from_str(&doc.to_string()).unwrap();
    assert!(config.providers.is_empty());
    assert!(config.provider.is_none());
    assert_eq!(config.model.as_deref(), Some("local-fallback"));
    assert!(!doc.to_string().contains("fixture-key"));
}

#[test]
fn editor_updates_a_provider_without_replacing_unrelated_toml() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("config.toml");
    fs::write(
        &path,
        r#"# Top-level fallback
model = "fallback"
api_key = "top-level-fixture"

[providers."legacy.one"]
base_url = 'https://legacy.example/v1' # gateway
models = [
    'first', # static catalog
]
api_key_env = 'YOKE_FIXTURE_LEGACY_KEY'
retry_count = 2 # extra provider settings

[unrelated]
setting = 42 # extra configuration
"#,
    )
    .unwrap();

    let models = ["first".into(), "  first  ".into(), " ".into()];
    let settings = update_config(&path, Some("from-environment".into()), |doc| {
        edit_provider(
            doc,
            "legacy.one",
            " https://updated.example/v1 ",
            " primary ",
            &models,
            Some(" "),
            false,
        )
    })
    .unwrap();
    assert_eq!(settings.top_level_model.as_deref(), Some("fallback"));
    assert_eq!(
        settings.environment_model.as_deref(),
        Some("from-environment")
    );
    assert_eq!(settings.providers[0].name, "legacy.one");
    assert!(settings.providers[0].has_credentials);
    assert_eq!(settings.providers[0].base_url, "https://updated.example/v1");
    assert_eq!(settings.providers[0].model.as_deref(), Some("primary"));
    assert_eq!(settings.providers[0].models, ["first"]);
    let edited = fs::read_to_string(&path).unwrap();
    for expected in [
        "# Top-level fallback",
        "api_key = \"top-level-fixture\"",
        "api_key_env = 'YOKE_FIXTURE_LEGACY_KEY'",
        "base_url = \"https://updated.example/v1\" # gateway",
        "'first', # static catalog",
        "retry_count = 2 # extra provider settings",
        "setting = 42 # extra configuration",
    ] {
        assert!(edited.contains(expected), "missing {expected}");
    }

    update_config(&path, None, |doc| {
        edit_provider(
            doc,
            "legacy.one",
            "https://updated.example/v1",
            "",
            &models,
            Some(" $YOKE_FIXTURE_NEW_KEY "),
            false,
        )
    })
    .unwrap();
    let edited = fs::read_to_string(&path).unwrap();
    let file = parse_file_config(&path, &edited).unwrap();
    let provider = file.provider("legacy.one").unwrap();
    assert_eq!(provider.api_key.as_deref(), Some("$YOKE_FIXTURE_NEW_KEY"));
    assert!(provider.api_key_env.is_none());
    assert!(provider.model.is_none());
}

#[test]
fn editor_creates_provider_and_persists_model_in_the_selected_scope() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join(".yoke/config.toml");
    let provider = "local.dev";
    update_config(&path, None, |doc| {
        edit_provider(
            doc,
            " local.dev ",
            "http://localhost:3000/v1",
            "first",
            &["second".into()],
            Some("fixture-literal"),
            true,
        )
    })
    .unwrap();
    let settings =
        update_config(&path, None, |doc| edit_default_model(doc, "", "fallback")).unwrap();
    assert!(settings.default_provider.is_none());
    assert_eq!(settings.top_level_model.as_deref(), Some("fallback"));
    assert_eq!(settings.providers[0].model.as_deref(), Some("first"));

    let settings = update_config(&path, None, |doc| {
        edit_default_model(doc, provider, " second ")
    })
    .unwrap();
    assert_eq!(settings.default_provider.as_deref(), Some(provider));
    assert_eq!(settings.top_level_model.as_deref(), Some("fallback"));
    assert_eq!(settings.providers[0].model.as_deref(), Some("second"));

    let settings = update_config(&path, None, |doc| edit_default_model(doc, "", "third")).unwrap();
    assert!(settings.default_provider.is_none());
    assert_eq!(settings.top_level_model.as_deref(), Some("third"));
    assert_eq!(settings.providers[0].model.as_deref(), Some("second"));
    let source = fs::read_to_string(&path).unwrap();
    assert!(source.contains("[providers.\"local.dev\"]"));
    let file = parse_file_config(&path, &source).unwrap();
    assert_eq!(
        file.provider(provider).unwrap().resolve_api_key().unwrap(),
        "fixture-literal"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn editor_repairs_invalid_endpoints_and_rejects_invalid_edits_without_a_write() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("config.toml");
    let source = r#"
[providers.unusable]
base_url = "https://secret-user:secret-password@example.com/v1?api_key=fixture-private"

[providers.missing]
model = "fallback"
"#;
    fs::write(&path, source).unwrap();
    let settings = ProviderSettings::from_config(parse_file_config(&path, source).unwrap(), None);
    assert!(
        settings
            .providers
            .iter()
            .all(|provider| provider.base_url.is_empty())
    );

    for (name, url, key, create) in [
        ("unusable", "https://example.com", None, true),
        ("absent", "https://example.com", None, false),
        ("unusable", "ftp://example.com", None, false),
        ("unusable", "https://secret@example.com", None, false),
        ("unusable", "https://example.com?secret", None, false),
        ("unusable", "https://example.com#secret", None, false),
        ("unusable", "https://example.com", Some("${SECRET}"), false),
    ] {
        let error = update_config(&path, None, |doc| {
            edit_provider(doc, name, url, "", &[], key, create)
        })
        .err()
        .unwrap();
        assert!(!format!("{error:#}").to_ascii_lowercase().contains("secret"));
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
    }
    assert!(
        update_config(&path, None, |doc| edit_default_model(
            doc, "absent", "model"
        ))
        .is_err()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    let settings = update_config(&path, None, |doc| {
        edit_provider(
            doc,
            "unusable",
            "https://example.com/v1",
            "",
            &[],
            None,
            false,
        )
    })
    .unwrap();
    assert_eq!(settings.providers[1].base_url, "https://example.com/v1");
}

#[test]
fn editor_does_not_include_existing_credentials_in_parse_errors() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("config.toml");
    let source = "[providers.fixture]\napi_key = \"fixture-private\n";
    fs::write(&path, source).unwrap();
    let error = update_config(&path, None, |doc| edit_default_model(doc, "", "model"))
        .err()
        .unwrap();
    let error = format!("{error:#}");
    assert!(error.contains("invalid TOML configuration"));
    assert!(!error.contains("fixture-private"));
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
}
