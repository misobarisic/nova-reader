//! Rows for sources, packages and a source's settings and filters.
use super::*;

#[derive(Clone, Default)]
pub(super) struct Choice {
    pub(super) package: String,
    pub(super) id: String,
    pub(super) name: String,
    pub(super) enabled: bool,
    pub(super) filters: bool,
    pub(super) language: String,
    pub(super) latest: bool,
    /// The package is marked adult.
    pub(super) adult: bool,
    /// The package's display name ("MangaDex"), for source rows.
    pub(super) extension: String,
}

pub(super) fn catalogue_rows(
    (choices, disabled): (Vec<Choice>, BTreeSet<String>),
) -> Vec<SettingRow> {
    choices
        .into_iter()
        .map(|choice| SettingRow {
            checked: !disabled.contains(&choice.id),
            key: choice.id.into(),
            name: choice.name.into(),
            kind: "bool".into(),
            ..Default::default()
        })
        .collect()
}

pub(super) struct BrowseSources {
    pub(super) choices: Vec<Choice>,
    pub(super) extensions: Vec<SourceDescriptor>,
    pub(super) icons: Vec<crate::addon_icons::PreparedIcon>,
}

/// Browse choices one package contributes. A package whose capabilities claim
/// another package's source identity yields an error so the caller can skip just
/// that package instead of failing the whole source list.
pub(super) fn package_choices(
    package_id: &str,
    package_name: &str,
    package_language: &str,
    enabled: bool,
    variants: &[serde_json::Value],
) -> std::result::Result<Vec<Choice>, String> {
    if variants.is_empty() {
        return Ok(vec![Choice {
            id: package_id.into(),
            package: package_id.into(),
            name: format!(
                "{package_name}{}",
                if enabled {
                    String::new()
                } else {
                    text::disabled_suffix()
                }
            ),
            enabled,
            filters: false,
            language: package_language.into(),
            latest: false,
            adult: false,
            extension: package_name.into(),
        }]);
    }
    let mut choices = Vec::new();
    for variant in variants {
        let id = variant
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or(package_id);
        // A package cannot claim another package's source identity.
        if id != package_id && !id.starts_with(&format!("{package_id}.")) {
            return Err(text::tr("Source advertised an invalid identity"));
        }
        let language = variant
            .get("language")
            .and_then(|v| v.as_str())
            .unwrap_or(package_language);
        let operations = variant.get("operations").and_then(|v| v.as_array());
        choices.push(Choice {
            id: id.into(),
            package: package_id.into(),
            name: format!("{package_name} · {language}"),
            enabled,
            language: language.to_owned(),
            latest: operations.is_some_and(|v| v.iter().any(|op| op.as_str() == Some("browse"))),
            filters: operations.is_some_and(|v| v.iter().any(|op| op.as_str() == Some("filters"))),
            adult: false,
            extension: package_name.into(),
        });
    }
    Ok(choices)
}

/// Filters sent with a catalogue request: the snapshot taken on Apply, never
/// the live draft the filter panel is still editing.
pub(super) fn applied_browse_filters(view: &View) -> serde_json::Value {
    if view.filters_active && !view.applied_filters.is_null() {
        view.applied_filters.clone()
    } else {
        json!({})
    }
}

/// Remembers what the user applied; later draft edits stay local to the panel.
pub(super) fn apply_source_filters(view: &mut View) {
    view.applied_filters = view.source_filters.values();
}

/// Removes a hidden catalogue from the picker and keeps `selected` on the same
/// source (indices shift after `retain`). Returns false when the hidden source
/// was the one being browsed, so the caller can leave the catalogue.
pub(super) fn hide_choice(view: &mut View, id: &str) -> bool {
    let browsed = view.choices.get(view.selected).map(|c| c.id.clone());
    view.choices.retain(|choice| choice.id != id);
    match browsed {
        Some(current) if current == id => {
            view.saved_catalogue = None;
            view.rows.clear();
            view.selected = 0;
            false
        }
        Some(current) => {
            view.selected = view
                .choices
                .iter()
                .position(|c| c.id == current)
                .unwrap_or(0);
            true
        }
        None => true,
    }
}

/// Settings page rows. Secret values never leave the registry, so a secret row
/// only reports through `checked` whether one is stored.
pub(super) fn setting_rows(
    schema: Vec<reader_sources::SettingField>,
    values: &serde_json::Value,
    secrets: &BTreeMap<String, bool>,
) -> Vec<SettingRow> {
    schema
        .into_iter()
        .map(|f| {
            let value = values
                .get(&f.key)
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let selected = f
                .options
                .iter()
                .position(|o| Some(o.as_str()) == value.as_str())
                .unwrap_or(0) as i32;
            let secret = f.kind == reader_sources::SettingKind::Secret;
            SettingRow {
                checked: if secret {
                    secrets.get(&f.key).copied().unwrap_or(false)
                } else {
                    value.as_bool().unwrap_or(false)
                },
                key: f.key.into(),
                name: f.name.into(),
                kind: match f.kind {
                    reader_sources::SettingKind::Bool => "bool",
                    reader_sources::SettingKind::Select => "select",
                    reader_sources::SettingKind::Secret => "secret",
                    reader_sources::SettingKind::Text => "text",
                }
                .into(),
                value: value.as_str().unwrap_or_default().into(),
                options: ModelRc::new(VecModel::from(
                    f.options.into_iter().map(Into::into).collect::<Vec<_>>(),
                )),
                selected,
            }
        })
        .collect()
}

/// Saves one addon setting. Submitting an empty secret field is ignored (and
/// reported as not saved): Enter on an untouched field would otherwise erase the
/// stored token without the user ever seeing it.
pub(super) fn save_setting(
    sources: &reader_sources::SourceRegistry,
    package: &str,
    key: &str,
    value: &str,
) -> Result<bool> {
    let kind = sources
        .settings_schema(package)
        .ok()
        .and_then(|fields| fields.into_iter().find(|f| f.key == key).map(|f| f.kind));
    if kind == Some(reader_sources::SettingKind::Secret) && value.is_empty() {
        return Ok(false);
    }
    let value = if kind == Some(reader_sources::SettingKind::Bool) {
        serde_json::Value::Bool(value == "true")
    } else {
        serde_json::Value::String(value.to_string())
    };
    sources
        .set_settings(package, json!({key: value}))
        .map_err(error)?;
    Ok(true)
}

/// Rebuilds the addon settings model from stored values, discarding any
/// control state the user changed but that was not (or could not be) saved.
pub(super) fn republish_settings(app: &Controller, ui: &AppWindow, package: &str) {
    let schema = app.services.sources.settings_schema(package);
    let values = app.services.sources.settings(package);
    let secrets = app.services.sources.settings_secrets(package);
    if let (Ok(schema), Ok(values), Ok(secrets)) = (schema, values, secrets) {
        ui.set_settings(ModelRc::new(VecModel::from(setting_rows(
            schema, &values, &secrets,
        ))));
    }
}
