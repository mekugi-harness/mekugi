use crate::config_layer::config_layer_metadata_to_api;
use crate::config_layer::config_layer_to_api;
use crate::config_layer::redact_legacy_exporter_headers;
use crate::config_manager::ConfigManager;
use codex_app_server_protocol::Config as ApiConfig;
use codex_app_server_protocol::ConfigBatchWriteParams;
use codex_app_server_protocol::ConfigEdit as ApiConfigEdit;
use codex_app_server_protocol::ConfigReadParams;
use codex_app_server_protocol::ConfigReadResponse;
use codex_app_server_protocol::ConfigValueWriteParams;
use codex_app_server_protocol::ConfigWriteErrorCode;
use codex_app_server_protocol::ConfigWriteResponse;
use codex_app_server_protocol::MergeStrategy;
use codex_app_server_protocol::OverriddenMetadata;
use codex_app_server_protocol::WriteStatus;
use codex_config::CONFIG_TOML_FILE;
use codex_config::ConfigLayerEntry;
use codex_config::ConfigLayerMetadata;
use codex_config::ConfigLayerSource;
use codex_config::ConfigLayerStack;
use codex_config::ConfigRequirementsToml;
use codex_config::ConfigWriteLock;
use codex_config::ShellEnvironmentPolicyFilterRepresentation;
use codex_config::config_toml::ConfigToml;
use codex_config::is_structured_feature_path;
use codex_config::merge_toml_values;
use codex_config::shell_environment_filter_entry;
use codex_config::validate_shell_environment_policy_filter_config;
use codex_core::config::deserialize_config_toml_with_base;
use codex_core::config::edit::ConfigEdit;
use codex_core::config::edit::apply_locked;
use codex_core::config::validate_feature_requirements_for_config_toml;
use codex_core::path_utils;
use codex_model_provider_info::ModelProviderInfo;
use codex_protocol::protocol::AskForApproval;
use codex_utils_absolute_path::AbsolutePathBuf;
use serde_json::Value as JsonValue;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use thiserror::Error;
use toml::Value as TomlValue;
use toml_edit::Item as TomlItem;

#[path = "config_manager_service_model_providers.rs"]
mod model_providers;
#[path = "config_manager_service_provider_setup.rs"]
mod provider_setup;
#[path = "config_manager_service_provider_write.rs"]
mod provider_write;

#[derive(Debug, Error)]
pub(crate) enum ConfigManagerError {
    #[error("{message}")]
    Write {
        code: ConfigWriteErrorCode,
        message: String,
    },

    #[error("{context}: {source}")]
    Io {
        context: &'static str,
        #[source]
        source: std::io::Error,
    },

    #[error("{context}: {source}")]
    Json {
        context: &'static str,
        #[source]
        source: serde_json::Error,
    },

    #[error("{context}: {source}")]
    Toml {
        context: &'static str,
        #[source]
        source: toml::de::Error,
    },

    #[error("{context}: {source}")]
    Anyhow {
        context: &'static str,
        #[source]
        source: anyhow::Error,
    },
}

impl ConfigManagerError {
    fn write(code: ConfigWriteErrorCode, message: impl Into<String>) -> Self {
        Self::Write {
            code,
            message: message.into(),
        }
    }

    fn io(context: &'static str, source: std::io::Error) -> Self {
        Self::Io { context, source }
    }

    fn json(context: &'static str, source: serde_json::Error) -> Self {
        Self::Json { context, source }
    }

    fn toml(context: &'static str, source: toml::de::Error) -> Self {
        Self::Toml { context, source }
    }

    fn anyhow(context: &'static str, source: anyhow::Error) -> Self {
        Self::Anyhow { context, source }
    }

    pub(crate) fn write_error_code(&self) -> Option<ConfigWriteErrorCode> {
        match self {
            Self::Write { code, .. } => Some(code.clone()),
            _ => None,
        }
    }
}

pub(crate) struct PreparedProviderWrite {
    edits: Vec<ApiConfigEdit>,
    expected_version: String,
}

impl ConfigManager {
    pub(crate) async fn read(
        &self,
        params: ConfigReadParams,
    ) -> Result<ConfigReadResponse, ConfigManagerError> {
        let cwd = params
            .cwd
            .as_deref()
            .map(|cwd| {
                AbsolutePathBuf::try_from(PathBuf::from(cwd)).map_err(|err| {
                    ConfigManagerError::io("failed to resolve config cwd to an absolute path", err)
                })
            })
            .transpose()?;
        let layers = self
            .load_config_layers(cwd)
            .await
            .map_err(|err| ConfigManagerError::io("failed to read configuration layers", err))?;
        Self::config_read_response(&layers, &params)
    }

    pub(super) fn config_read_response(
        layers: &ConfigLayerStack,
        params: &ConfigReadParams,
    ) -> Result<ConfigReadResponse, ConfigManagerError> {
        let effective = layers.effective_config();
        let mut origins = if params.exclude_origins == Some(true) {
            None
        } else {
            Some(layers.origins_with_path_filter(|segments| {
                // Clearing omit_tools_from also removes the lower layer's list entries.
                let app_field = matches!(segments, [root, ..] if root == "apps")
                    || matches!(segments, [root, _, table, ..] if root == "plugins" && table == "apps");
                (!app_field || value_at_path(&effective, segments).is_some())
                    && layers
                        .requirements_toml()
                        .exact_requirement_for_config_path(segments)
                        .is_none()
            }))
        };
        let mut effective_config_toml = config_with_plugin_apps(effective, origins.as_mut())
            .map_err(|err| ConfigManagerError::toml("invalid configuration", err))?;
        layers
            .requirements_toml()
            .apply_exact_to_config(&mut effective_config_toml);
        effective_config_toml.allow_login_shell.get_or_insert(true);

        let json_value = serde_json::to_value(&effective_config_toml)
            .map_err(|err| ConfigManagerError::json("failed to serialize configuration", err))?;
        let config: ApiConfig = serde_json::from_value(json_value)
            .map_err(|err| ConfigManagerError::json("failed to deserialize configuration", err))?;

        let origins = match origins {
            None => HashMap::new(),
            Some(mut origins) => {
                origins.retain(|_, metadata| {
                    !matches!(&metadata.name, ConfigLayerSource::PackagedDefaults { .. })
                });
                origins
                    .into_iter()
                    .map(|(path, metadata)| (path, config_layer_metadata_to_api(metadata)))
                    .collect()
            }
        };

        let response = ConfigReadResponse {
            config,
            origins,
            layers: params.include_layers.then(|| {
                layers
                    .all_layers_high_to_low()
                    .filter(|layer| {
                        !matches!(&layer.name, ConfigLayerSource::PackagedDefaults { .. })
                    })
                    .map(|layer| config_layer_to_api(layer.as_layer()))
                    .collect()
            }),
        };

        Ok(response)
    }

    pub(crate) async fn read_requirements(
        &self,
    ) -> Result<Option<ConfigRequirementsToml>, ConfigManagerError> {
        let layers = self
            .load_thread_agnostic_config()
            .await
            .map_err(|err| ConfigManagerError::io("failed to read configuration layers", err))?;

        let requirements = layers.requirements_toml().clone();
        if requirements.is_empty() {
            Ok(None)
        } else {
            Ok(Some(requirements))
        }
    }

    pub(crate) async fn write_value(
        &self,
        params: ConfigValueWriteParams,
    ) -> Result<ConfigWriteResponse, ConfigManagerError> {
        let edits = vec![(params.key_path, params.value, params.merge_strategy)];
        self.apply_edits(params.file_path, params.expected_version, edits)
            .await
    }

    pub(crate) fn prepare_provider_config<'a>(
        &self,
        layers: &ConfigLayerStack,
        provider_id: &'a str,
        settings: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
    ) -> Result<(PreparedProviderWrite, ModelProviderInfo), ConfigManagerError> {
        let selection = match layers.required_model_provider() {
            Some(required) if required == provider_id => None,
            Some(required) => {
                return Err(ConfigManagerError::write(
                    ConfigWriteErrorCode::ConfigRequirementReadonly,
                    format!(
                        "Cannot select `{provider_id}` because requirements set `model_provider` to `{required}`."
                    ),
                ));
            }
            None => Some(("model_provider".to_owned(), Some(provider_id))),
        };
        let settings = settings
            .into_iter()
            .map(|(key, value)| (format!("model_providers.{provider_id}.{key}"), value));
        let edits = selection
            .into_iter()
            .chain(settings)
            .map(|(key_path, value)| ApiConfigEdit {
                key_path,
                value: value.into(),
                merge_strategy: MergeStrategy::Replace,
            })
            .collect();
        let user_path = self
            .user_config_path()
            .map_err(|err| ConfigManagerError::io("failed to resolve user config path", err))?;
        provider_setup::preview(layers, &user_path, provider_id, edits)
    }

    pub(crate) async fn commit_provider_config(
        &self,
        write: PreparedProviderWrite,
    ) -> Result<(), ConfigManagerError> {
        let response = self
            .batch_write(ConfigBatchWriteParams {
                edits: write.edits,
                file_path: None,
                expected_version: Some(write.expected_version),
                reload_user_config: false,
            })
            .await?;
        if let Some(overridden) = response.overridden_metadata {
            return Err(ConfigManagerError::write(
                ConfigWriteErrorCode::ConfigLayerReadonly,
                overridden.message,
            ));
        }
        Ok(())
    }

    pub(crate) async fn batch_write(
        &self,
        params: ConfigBatchWriteParams,
    ) -> Result<ConfigWriteResponse, ConfigManagerError> {
        let edits = params
            .edits
            .into_iter()
            .map(|edit| (edit.key_path, edit.value, edit.merge_strategy))
            .collect();

        self.apply_edits(params.file_path, params.expected_version, edits)
            .await
    }

    #[tracing::instrument(skip_all)]
    async fn lock_user_config(
        &self,
        file_path: Option<String>,
    ) -> Result<(AbsolutePathBuf, ConfigWriteLock), ConfigManagerError> {
        let allowed_path = self
            .user_config_path()
            .map_err(|err| ConfigManagerError::io("failed to resolve user config path", err))?;
        let provided_path = match file_path {
            Some(path) => AbsolutePathBuf::from_absolute_path(PathBuf::from(path))
                .map_err(|err| ConfigManagerError::io("failed to resolve user config path", err))?,
            None => allowed_path.clone(),
        };

        if !paths_match(&allowed_path, &provided_path) {
            return Err(ConfigManagerError::write(
                ConfigWriteErrorCode::ConfigLayerReadonly,
                "Only writes to the user config are allowed",
            ));
        }

        // Lock and write through the authorized path, even for an equivalent
        // caller-supplied alias. Keep the requested path in the response.
        let lock = ConfigWriteLock::acquire(allowed_path.as_path())
            .await
            .map_err(|err| ConfigManagerError::io("failed to lock user config", err))?;
        Ok((provided_path, lock))
    }

    async fn apply_edits(
        &self,
        file_path: Option<String>,
        expected_version: Option<String>,
        edits: Vec<(String, JsonValue, MergeStrategy)>,
    ) -> Result<ConfigWriteResponse, ConfigManagerError> {
        let (provided_path, lock) = self.lock_user_config(file_path).await?;
        let layers = self
            .load_thread_agnostic_config()
            .await
            .map_err(|err| ConfigManagerError::io("failed to load configuration", err))?;
        // The loader supplies an empty user layer even for a missing file.
        let user_layer = layers.get_active_user_layer().ok_or_else(|| {
            ConfigManagerError::write(
                ConfigWriteErrorCode::UserLayerNotFound,
                "user layer not found",
            )
        })?;

        if let Some(expected) = expected_version.as_deref()
            && expected != user_layer.version
        {
            return Err(ConfigManagerError::write(
                ConfigWriteErrorCode::ConfigVersionConflict,
                "Configuration was modified since last read. Fetch latest version and retry.",
            ));
        }

        self.persist_user_edits(&layers, user_layer, provided_path, lock, edits)
            .await
    }

    async fn persist_user_edits(
        &self,
        layers: &ConfigLayerStack,
        user_layer: &ConfigLayerEntry,
        provided_path: AbsolutePathBuf,
        lock: ConfigWriteLock,
        edits: Vec<(String, JsonValue, MergeStrategy)>,
    ) -> Result<ConfigWriteResponse, ConfigManagerError> {
        let mut user_config = user_layer.config.clone();
        let mut written_features = BTreeSet::new();
        let mut parsed_segments = Vec::new();
        let mut config_edits = Vec::new();

        for (key_path, value, strategy) in edits.into_iter() {
            let mut segments = writable_key_path(layers, &key_path)?;
            if (value.is_null() || matches!(strategy, MergeStrategy::Upsert))
                && let Some(pattern) = shell_environment_filter_entry(&user_config, &segments)
                    .map(|(pattern, _)| pattern.clone())
            {
                segments[2] = pattern;
            }
            if !value.is_null() {
                match segments.as_slice() {
                    [segment] if segment == "profile" => {
                        return Err(ConfigManagerError::write(
                            ConfigWriteErrorCode::ConfigValidationError,
                            "`profile` is a legacy config selector and can no longer be written; use `--profile <name>` with `<name>.config.toml` instead",
                        ));
                    }
                    [segment, ..] if segment == "profiles" => {
                        return Err(ConfigManagerError::write(
                            ConfigWriteErrorCode::ConfigValidationError,
                            "`profiles` contains legacy config profile tables and can no longer be written; use `--profile <name>` with `<name>.config.toml` instead",
                        ));
                    }
                    _ => {}
                }
            }
            let parsed_value = parse_value(value)?;
            if matches!(strategy, MergeStrategy::Upsert)
                && let Some(value) = parsed_value.as_ref()
                && matches!(segments.as_slice(), [policy, ..] if policy == "shell_environment_policy")
            {
                validate_shell_environment_policy_filter_config(&sparse_overlay(&segments, value))
                    .map_err(|err| {
                        ConfigManagerError::write(
                            ConfigWriteErrorCode::ConfigValidationError,
                            format!("Invalid configuration: {err}"),
                        )
                    })?;
            }

            let structured_feature_toggle = is_structured_feature_path(&segments)
                && parsed_value.as_ref().is_some_and(|value| {
                    value.is_bool()
                        || matches!(strategy, MergeStrategy::Upsert)
                            && value.as_table().is_some_and(|table| {
                                table.len() == 1 && table.contains_key("enabled")
                            })
                });

            match segments.as_slice() {
                [root, feature, ..] if root == "features" => {
                    written_features.insert(feature.clone());
                }
                [root] if root == "features" => {
                    if let Some(table) = parsed_value.as_ref().and_then(TomlValue::as_table) {
                        written_features.extend(table.keys().cloned());
                    }
                }
                _ => {}
            }

            // Switching filter representations can change siblings of the edited key.
            let persist_path = if matches!(strategy, MergeStrategy::Upsert)
                && parsed_value.as_ref().is_some_and(|value| {
                    shell_environment_policy_representation_switch(&user_config, &segments, value)
                }) {
                &segments[..1]
            } else {
                &segments[..]
            };
            let before = value_at_path(&user_config, persist_path).cloned();
            apply_merge(&mut user_config, &segments, parsed_value.as_ref(), strategy).map_err(
                |MergeError::Validation(message)| {
                    ConfigManagerError::write(ConfigWriteErrorCode::ConfigValidationError, message)
                },
            )?;
            let after = value_at_path(&user_config, persist_path);
            if before.as_ref() != after {
                let segments = persist_path.to_vec();
                config_edits.push(match after {
                    Some(value) => ConfigEdit::SetPath {
                        segments,
                        value: toml_value_to_item(value).map_err(|err| {
                            ConfigManagerError::anyhow("failed to build config edits", err)
                        })?,
                    },
                    None => ConfigEdit::ClearPath { segments },
                });
            }

            if structured_feature_toggle {
                segments.push("enabled".to_string());
            }
            parsed_segments.push(segments);
        }

        // hooks/list returns an opaque declaration/content approval value. Split it
        // on persistence so older clients still recognize the declaration approval.
        if let Some(states) = user_config
            .get_mut("hooks")
            .and_then(|hooks| hooks.get_mut("state"))
            .and_then(TomlValue::as_table_mut)
        {
            for (key, state) in states {
                let Some(state) = state.as_table_mut() else {
                    continue;
                };
                let Some((declaration, content)) = state
                    .get("trusted_hash")
                    .and_then(TomlValue::as_str)
                    .and_then(|hash| hash.split_once('/'))
                else {
                    continue;
                };
                let hashes = [
                    ("trusted_hash", declaration.to_owned()),
                    ("trusted_content_hash", content.to_owned()),
                ];
                for (field, hash) in hashes {
                    state.insert(field.to_string(), TomlValue::String(hash.clone()));
                    config_edits.push(ConfigEdit::SetPath {
                        segments: vec!["hooks".into(), "state".into(), key.clone(), field.into()],
                        value: toml_edit::value(hash),
                    });
                }
            }
        }

        validate_config(&user_config).map_err(|err| {
            ConfigManagerError::write(
                ConfigWriteErrorCode::ConfigValidationError,
                format!("Invalid configuration: {err}"),
            )
        })?;
        let parse_config = |value| {
            deserialize_config_toml_with_base(value, self.codex_home()).map_err(|err| {
                ConfigManagerError::write(
                    ConfigWriteErrorCode::ConfigValidationError,
                    format!("Invalid configuration: {err}"),
                )
            })
        };
        let candidate = parse_config(user_config.clone())?;
        if let Some(requirements) = layers.requirements().feature_requirements.as_ref() {
            // A table upsert can leave sibling features from an older config. Validate
            // the final values of the supplied features, even for explicit no-op edits.
            let mut explicit = toml::Table::new();
            if let Some(features) = user_config.get("features").and_then(TomlValue::as_table) {
                let written = written_features
                    .into_iter()
                    .filter_map(|key| features.get(&key).map(|value| (key, value.clone())))
                    .collect();
                explicit.insert("features".into(), TomlValue::Table(written));
            }
            // Core knows which top-level booleans are feature toggles.
            for path in &parsed_segments {
                let key = &path[0];
                if let Some(value @ TomlValue::Boolean(_)) = user_config.get(key) {
                    explicit.insert(key.clone(), value.clone());
                }
            }
            let explicit = parse_config(TomlValue::Table(explicit))?;
            validate_feature_requirements_for_config_toml(
                &candidate,
                &explicit,
                Some(requirements),
            )
            .map_err(|err| {
                ConfigManagerError::write(
                    ConfigWriteErrorCode::ConfigValidationError,
                    format!("Invalid configuration: {err}"),
                )
            })?;
        }
        let updated_layers = layers
            .with_user_config(&provided_path, user_config.clone())
            .map_err(|err| {
                ConfigManagerError::write(
                    ConfigWriteErrorCode::ConfigValidationError,
                    format!("Invalid configuration: {err}"),
                )
            })?;
        let effective = updated_layers.effective_config();
        validate_config(&effective).map_err(|err| {
            ConfigManagerError::write(
                ConfigWriteErrorCode::ConfigValidationError,
                format!("Invalid configuration: {err}"),
            )
        })?;

        if !config_edits.is_empty() {
            apply_locked(lock, config_edits)
                .await
                .map_err(|err| ConfigManagerError::anyhow("failed to persist config.toml", err))?;
        }

        let overridden = first_overridden_edit(&updated_layers, &effective, &parsed_segments);
        let status = overridden
            .as_ref()
            .map(|_| WriteStatus::OkOverridden)
            .unwrap_or(WriteStatus::Ok);

        Ok(ConfigWriteResponse {
            status,
            version: updated_layers
                .get_active_user_layer()
                .ok_or_else(|| {
                    ConfigManagerError::write(
                        ConfigWriteErrorCode::UserLayerNotFound,
                        "user layer not found in updated layers",
                    )
                })?
                .version
                .clone(),
            file_path: provided_path,
            overridden_metadata: overridden,
        })
    }

    /// Loads a "thread-agnostic" config, which means the config layers do not
    /// include any in-repo .codex/ folders because there is no cwd/project root
    /// associated with this query.
    async fn load_thread_agnostic_config(&self) -> std::io::Result<ConfigLayerStack> {
        self.load_config_layers(/*cwd*/ None).await
    }
}

fn config_with_plugin_apps(
    mut effective: TomlValue,
    origins: Option<&mut HashMap<String, ConfigLayerMetadata>>,
) -> Result<ConfigToml, toml::de::Error> {
    // Only supplied fields can override a plugin. In particular, decoding an
    // app before the merge would turn an omitted `enabled` into explicit true.
    let mut overlays = BTreeMap::new();
    if let Some(plugins) = effective.get("plugins").and_then(TomlValue::as_table) {
        for (name, plugin) in plugins {
            if let Some(apps) = plugin.get("apps").and_then(TomlValue::as_table) {
                let mut apps = apps.clone();
                // Global defaults can only come from the top-level apps table.
                apps.remove("_default");
                if !apps.is_empty() {
                    overlays.insert(name.clone(), TomlValue::Table(apps));
                }
            }
        }
    }
    if overlays.is_empty() {
        return ConfigToml::try_from(effective);
    }

    let explicit = effective
        .as_table_mut()
        .and_then(|root| root.remove("apps"));
    let mut config = ConfigToml::try_from(effective)?;
    overlays.retain(|name, _| {
        config.plugins.plugins.contains_key(name) && config.plugins.allows_plugin(name)
    });

    // Earlier plugin names take precedence. Top-level app fields win across
    // all plugins, independently of which config layer supplied them.
    let mut apps = TomlValue::Table(toml::Table::new());
    for overlay in overlays.values().rev() {
        merge_toml_values(&mut apps, overlay);
    }
    if let Some(explicit) = explicit {
        merge_toml_values(&mut apps, &explicit);
    } else if overlays.is_empty() {
        return Ok(config);
    }
    if let Some(origins) = origins {
        for (name, overlay) in overlays {
            inherit_app_origins(&apps, &overlay, "apps", &name, origins);
        }
    }
    config.apps = Some(apps.try_into()?);
    Ok(config)
}

// Walk only the supplied plugin fields that survived the merge. Existing
// origins belong to explicit fields or an earlier plugin.
fn inherit_app_origins(
    effective: &TomlValue,
    overlay: &TomlValue,
    path: &str,
    plugin: &str,
    origins: &mut HashMap<String, ConfigLayerMetadata>,
) {
    match overlay {
        TomlValue::Table(fields) => {
            for (key, value) in fields {
                if let Some(field) = effective.get(key) {
                    inherit_app_origins(field, value, &format!("{path}.{key}"), plugin, origins);
                }
            }
        }
        TomlValue::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                if let Some(field) = effective.get(index) {
                    inherit_app_origins(field, item, &format!("{path}.{index}"), plugin, origins);
                }
            }
        }
        _ => {
            if !origins.contains_key(path)
                && let Some(origin) = origins.get(&format!("plugins.{plugin}.{path}"))
            {
                origins.insert(path.to_string(), origin.clone());
            }
        }
    }
}

fn parse_value(value: JsonValue) -> Result<Option<TomlValue>, ConfigManagerError> {
    if value.is_null() {
        return Ok(None);
    }

    serde_json::from_value::<TomlValue>(value)
        .map(Some)
        .map_err(|err| {
            ConfigManagerError::write(
                ConfigWriteErrorCode::ConfigValidationError,
                format!("invalid value: {err}"),
            )
        })
}

fn writable_key_path(
    layers: &ConfigLayerStack,
    key_path: &str,
) -> Result<Vec<String>, ConfigManagerError> {
    let segments = parse_key_path(key_path).map_err(|message| {
        ConfigManagerError::write(ConfigWriteErrorCode::ConfigValidationError, message)
    })?;
    if let Some(field) = layers
        .requirements_toml()
        .exact_requirement_for_config_path(&segments)
    {
        return Err(ConfigManagerError::write(
            ConfigWriteErrorCode::ConfigRequirementReadonly,
            format!("`{field}` is managed by requirements and cannot be changed"),
        ));
    }
    Ok(segments)
}

pub(crate) fn hook_trusted_hash_edit(hook_key: &str, current_hash: &str) -> ApiConfigEdit {
    let escaped_hook_key = hook_key.replace('\\', "\\\\").replace('"', "\\\"");
    ApiConfigEdit {
        key_path: format!(r#"hooks.state."{escaped_hook_key}".trusted_hash"#),
        value: serde_json::json!(current_hash),
        merge_strategy: MergeStrategy::Replace,
    }
}

fn parse_key_path(path: &str) -> Result<Vec<String>, String> {
    if path.trim().is_empty() {
        return Err("keyPath must not be empty".to_string());
    }

    let mut segments = Vec::new();
    let mut segment = String::new();
    let mut chars = path.chars();
    let mut quoted = false;

    // Split on dots unless they appear inside a quoted segment. Bare segments
    // intentionally stay permissive so existing paths like `sample@catalog`
    // remain valid.
    while let Some(ch) = chars.next() {
        match ch {
            '"' if segment.is_empty() && !quoted => quoted = true,
            '"' if quoted => quoted = false,
            '\\' if quoted => {
                // Quoted segments may escape punctuation that would otherwise
                // participate in parsing, such as `.` or `"`.
                let Some(escaped) = chars.next() else {
                    return Err("unterminated escape in keyPath".to_string());
                };
                segment.push(escaped);
            }
            '.' if !quoted => {
                if segment.is_empty() {
                    return Err("keyPath segments must not be empty".to_string());
                }
                segments.push(std::mem::take(&mut segment));
            }
            '"' => return Err("invalid quoted keyPath segment".to_string()),
            _ => segment.push(ch),
        }
    }

    if quoted {
        return Err("unterminated quoted keyPath segment".to_string());
    }
    if segment.is_empty() {
        return Err("keyPath segments must not be empty".to_string());
    }

    segments.push(segment);
    Ok(segments)
}

#[derive(Debug)]
enum MergeError {
    Validation(String),
}

fn structured_feature_depth(segments: &[String]) -> Option<usize> {
    let depth = match segments {
        [profiles, _, _, _, ..] if profiles == "profiles" => 4,
        [_, _, ..] => 2,
        _ => return None,
    };

    is_structured_feature_path(&segments[..depth]).then_some(depth)
}

fn apply_merge(
    root: &mut TomlValue,
    segments: &[String],
    value: Option<&TomlValue>,
    strategy: MergeStrategy,
) -> Result<bool, MergeError> {
    let Some(value) = value else {
        return clear_path(root, segments);
    };

    let Some((last, parents)) = segments.split_last() else {
        return Err(MergeError::Validation(
            "keyPath must not be empty".to_string(),
        ));
    };

    let preserves_structured_feature_config =
        structured_feature_depth(segments).is_some_and(|feature_depth| {
            match value_at_path(root, &segments[..feature_depth]) {
                Some(TomlValue::Boolean(_)) => {
                    segments.len() > feature_depth || matches!(value, TomlValue::Table(_))
                }
                Some(TomlValue::Table(_)) => {
                    segments.len() == feature_depth && matches!(value, TomlValue::Boolean(_))
                }
                _ => false,
            }
        });

    if preserves_structured_feature_config
        || matches!(strategy, MergeStrategy::Upsert)
            && (shell_environment_policy_representation_switch(root, segments, value)
                || (matches!(value_at_path(root, segments), Some(TomlValue::Table(_)))
                    && matches!(value, TomlValue::Table(_))))
    {
        let overlay = sparse_overlay(segments, value);
        merge_toml_values(root, &overlay);
        return Ok(true);
    }

    let mut current = root;

    for segment in parents {
        match current {
            TomlValue::Table(table) => {
                current = table
                    .entry(segment.clone())
                    .or_insert_with(|| TomlValue::Table(toml::map::Map::new()));
            }
            _ => {
                *current = TomlValue::Table(toml::map::Map::new());
                if let TomlValue::Table(table) = current {
                    current = table
                        .entry(segment.clone())
                        .or_insert_with(|| TomlValue::Table(toml::map::Map::new()));
                }
            }
        }
    }

    let table = current.as_table_mut().ok_or_else(|| {
        MergeError::Validation("cannot set value on non-table parent".to_string())
    })?;

    let changed = table
        .get(last)
        .map(|existing| Some(existing) != Some(value))
        .unwrap_or(true);
    table.insert(last.clone(), value.clone());
    Ok(changed)
}

fn sparse_overlay(path: &[String], value: &TomlValue) -> TomlValue {
    path.iter().rev().fold(value.clone(), |value, segment| {
        TomlValue::Table(toml::map::Map::from_iter([(segment.clone(), value)]))
    })
}

fn shell_environment_policy_representation_switch(
    root: &TomlValue,
    segments: &[String],
    value: &TomlValue,
) -> bool {
    let current = root
        .get("shell_environment_policy")
        .and_then(ShellEnvironmentPolicyFilterRepresentation::from_policy);
    let edited = ShellEnvironmentPolicyFilterRepresentation::from_edit(segments, value);
    current
        .zip(edited)
        .is_some_and(|(current, edited)| current != edited)
}

fn clear_path(root: &mut TomlValue, segments: &[String]) -> Result<bool, MergeError> {
    let Some((last, parents)) = segments.split_last() else {
        return Err(MergeError::Validation(
            "keyPath must not be empty".to_string(),
        ));
    };

    let mut current = root;
    for segment in parents {
        match current {
            TomlValue::Table(table) => {
                let Some(next) = table.get_mut(segment) else {
                    return Ok(false);
                };
                current = next;
            }
            _ => return Ok(false),
        }
    }

    let Some(parent) = current.as_table_mut() else {
        return Ok(false);
    };

    Ok(parent.remove(last).is_some())
}

fn toml_value_to_item(value: &TomlValue) -> anyhow::Result<TomlItem> {
    match value {
        TomlValue::Table(table) => {
            let mut table_item = toml_edit::Table::new();
            table_item.set_implicit(false);
            for (key, val) in table {
                table_item.insert(key, toml_value_to_item(val)?);
            }
            Ok(TomlItem::Table(table_item))
        }
        other => Ok(TomlItem::Value(toml_value_to_value(other)?)),
    }
}

fn toml_value_to_value(value: &TomlValue) -> anyhow::Result<toml_edit::Value> {
    match value {
        TomlValue::String(val) => Ok(toml_edit::Value::from(val.clone())),
        TomlValue::Integer(val) => Ok(toml_edit::Value::from(*val)),
        TomlValue::Float(val) => Ok(toml_edit::Value::from(*val)),
        TomlValue::Boolean(val) => Ok(toml_edit::Value::from(*val)),
        TomlValue::Datetime(val) => Ok(toml_edit::Value::from(*val)),
        TomlValue::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items {
                array.push(toml_value_to_value(item)?);
            }
            Ok(toml_edit::Value::Array(array))
        }
        TomlValue::Table(table) => {
            let mut inline = toml_edit::InlineTable::new();
            for (key, val) in table {
                inline.insert(key, toml_value_to_value(val)?);
            }
            Ok(toml_edit::Value::InlineTable(inline))
        }
    }
}

fn validate_config(value: &TomlValue) -> anyhow::Result<()> {
    let config = ConfigToml::try_from(value.clone())?;
    if config.approval_policy == Some(AskForApproval::UnlessTrusted) {
        anyhow::bail!(
            "approval_policy = \"untrusted\" is no longer supported; remove this setting"
        );
    }
    Ok(())
}

fn paths_match(expected: impl AsRef<Path>, provided: impl AsRef<Path>) -> bool {
    path_utils::paths_match_after_normalization(expected, provided)
}

fn value_at_path<'a>(root: &'a TomlValue, segments: &[String]) -> Option<&'a TomlValue> {
    let mut current = root;
    for segment in segments {
        match current {
            TomlValue::Table(table) => {
                current = table.get(segment)?;
            }
            TomlValue::Array(items) => {
                let idx = segment.parse::<i64>().ok()?;
                let idx = usize::try_from(idx).ok()?;
                current = items.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(current)
}

fn value_at_semantic_path<'a>(root: &'a TomlValue, segments: &[String]) -> Option<&'a TomlValue> {
    shell_environment_filter_entry(root, segments)
        .map(|(_, value)| value)
        .or_else(|| value_at_path(root, segments))
        .or_else(|| {
            let (field, parents) = segments.split_last()?;
            if field != "enabled" {
                return None;
            }
            if structured_feature_depth(parents) != Some(parents.len()) {
                return None;
            }
            let feature = value_at_path(root, parents)?;
            matches!(feature, TomlValue::Boolean(_)).then_some(feature)
        })
}

fn override_message(layer: &ConfigLayerSource) -> String {
    match layer {
        ConfigLayerSource::PackagedDefaults { file } => {
            format!("Overridden by packaged defaults: {}", file.display())
        }
        ConfigLayerSource::Mdm { domain, key: _ } => {
            format!("Overridden by managed policy (MDM): {domain}")
        }
        ConfigLayerSource::System { file } => {
            format!("Overridden by managed config (system): {}", file.display())
        }
        ConfigLayerSource::EnterpriseManaged { id: _, name } => {
            format!("Overridden by enterprise-managed config: {name}")
        }
        ConfigLayerSource::Project { dot_codex_folder } => format!(
            "Overridden by project config: {}/{CONFIG_TOML_FILE}",
            dot_codex_folder.display(),
        ),
        ConfigLayerSource::SessionFlags => "Overridden by session flags".to_string(),
        ConfigLayerSource::User { file, .. } => {
            format!("Overridden by user config: {}", file.display())
        }
        ConfigLayerSource::LegacyManagedConfigTomlFromFile { file } => {
            format!(
                "Overridden by legacy managed_config.toml: {}",
                file.display()
            )
        }
        ConfigLayerSource::LegacyManagedConfigTomlFromMdm => {
            "Overridden by legacy managed configuration from MDM".to_string()
        }
    }
}

fn compute_override_metadata(
    layers: &ConfigLayerStack,
    effective: &TomlValue,
    segments: &[String],
) -> Option<OverriddenMetadata> {
    let user_layer = layers.get_active_user_layer()?;
    let user_value = value_at_semantic_path(&user_layer.config, segments);
    let effective_value = value_at_semantic_path(effective, segments);

    if user_value.is_some() && user_value == effective_value {
        return None;
    }

    if user_value.is_none() && effective_value.is_none() {
        return None;
    }

    let overriding_layer = find_effective_layer(layers, segments)?;
    if overriding_layer.name.precedence() <= user_layer.name.precedence() {
        return None;
    }
    let message = override_message(&overriding_layer.name);

    // A leaf edit can select a single credential. Mask the headers while we
    // still have the exporter context, after comparing the original values.
    let effective_value = if let [root, path @ ..] = segments
        && root == "otel"
    {
        let mut otel = serde_json::to_value(effective.get(root)).unwrap_or(JsonValue::Null);
        redact_legacy_exporter_headers(&mut otel);
        path.iter()
            .try_fold(&mut otel, |node, key| node.get_mut(key))
            .map(JsonValue::take)
    } else {
        effective_value.and_then(|value| serde_json::to_value(value).ok())
    }
    .unwrap_or(JsonValue::Null);

    Some(OverriddenMetadata {
        message,
        overriding_layer: config_layer_metadata_to_api(overriding_layer),
        effective_value,
    })
}

fn first_overridden_edit(
    layers: &ConfigLayerStack,
    effective: &TomlValue,
    edits: &[Vec<String>],
) -> Option<OverriddenMetadata> {
    for segments in edits {
        if let Some(meta) = compute_override_metadata(layers, effective, segments) {
            return Some(meta);
        }
    }
    None
}

fn find_effective_layer(
    layers: &ConfigLayerStack,
    segments: &[String],
) -> Option<ConfigLayerMetadata> {
    for layer in layers.layers_high_to_low() {
        if value_at_semantic_path(&layer.config, segments).is_some() {
            return Some(layer.metadata());
        }

        let Some(layer_representation) = layer
            .config
            .get("shell_environment_policy")
            .and_then(ShellEnvironmentPolicyFilterRepresentation::from_policy)
        else {
            continue;
        };
        if ShellEnvironmentPolicyFilterRepresentation::from_path(segments)
            .is_some_and(|edit_representation| edit_representation != layer_representation)
        {
            return Some(layer.metadata());
        }
    }

    None
}

#[cfg(test)]
#[path = "config_manager_service_tests.rs"]
mod tests;
