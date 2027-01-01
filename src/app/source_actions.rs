//! Listing, choosing and installing sources.
use super::*;

impl Controller {
    pub(super) fn sources(&self, adult: bool) -> Result<Vec<Choice>> {
        self.source_choices(adult, false)
    }
    pub(super) fn source_choices(&self, adult: bool, include_hidden: bool) -> Result<Vec<Choice>> {
        let mut choices = Vec::new();
        for package in self
            .services
            .sources
            .list()
            .map_err(error)?
            .into_iter()
            .filter(|s| !s.nsfw || adult)
        {
            let variants = if package.enabled {
                self.services
                    .sources
                    .source(&package.id)
                    .and_then(|s| s.call("capabilities", &json!({})))
                    .ok()
                    .and_then(|r| r.get("sources").and_then(|s| s.as_array()).cloned())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            // One malformed addon must not hide every other source in Browse.
            match package_choices(
                &package.id,
                &package.name,
                &package.language,
                package.enabled,
                &variants,
            ) {
                Ok(found) => choices.extend(found.into_iter().map(|choice| Choice {
                    adult: package.nsfw,
                    ..choice
                })),
                Err(reason) => tracing::warn!("skipping source package {}: {reason}", package.id),
            }
        }
        if !include_hidden {
            let mut disabled = BTreeMap::new();
            choices.retain(|choice| {
                !disabled
                    .entry(choice.package.clone())
                    .or_insert_with(|| crate::source_catalogs::disabled(&choice.package))
                    .contains(&choice.id)
            });
        }
        Ok(choices)
    }
    pub(super) fn catalogue_choices(
        &self,
        package: &str,
    ) -> Result<(Vec<Choice>, BTreeSet<String>)> {
        Ok((
            self.source_choices(true, true)?
                .into_iter()
                .filter(|choice| choice.package == package)
                .collect(),
            crate::source_catalogs::disabled(package),
        ))
    }
    pub(super) fn extension_action(self: &Arc<Self>, ui: &AppWindow, package: &str, action: &str) {
        if action == "settings" {
            let package = package.to_owned();
            self.task(
                ui,
                move |app, _| {
                    let schema = app
                        .services
                        .sources
                        .settings_schema(&package)
                        .map_err(error)?;
                    let values = app.services.sources.settings(&package).map_err(error)?;
                    let secrets = app
                        .services
                        .sources
                        .settings_secrets(&package)
                        .map_err(error)?;
                    let catalogues = app.catalogue_choices(&package)?;
                    Ok((package, schema, values, secrets, catalogues))
                },
                |app, ui, (package, schema, values, secrets, catalogues)| {
                    {
                        let mut view = app.view();
                        view.section = 8;
                        view.settings_package = Some(package.clone());
                        crate::source_compression::select(ui, &package);
                    }
                    let rows = setting_rows(schema, &values, &secrets);
                    ui.set_source_catalog_settings(ModelRc::new(VecModel::from(catalogue_rows(
                        catalogues,
                    ))));
                    ui.set_settings(ModelRc::new(VecModel::from(rows)));
                    app.render(ui);
                },
            );
            return;
        }
        if !matches!(action, "remove" | "toggle") {
            ui.set_status(text::tr("Unknown source action").into());
            return;
        }
        // Listing and the addon snapshot re-read and re-validate every
        // installed package, so this runs on a worker.
        let package = package.to_owned();
        let action = action.to_owned();
        self.task(
            ui,
            move |app, _| {
                let current = app
                    .services
                    .sources
                    .list()
                    .ok()
                    .and_then(|items| items.into_iter().find(|e| e.id == package))
                    .ok_or_else(|| text::tr("Source unavailable"))?;
                crate::sync_addons::local_change(&app.services, || {
                    if action == "remove" {
                        app.services.sources.remove(&package)
                    } else {
                        app.services.sources.set_enabled(&package, !current.enabled)
                    }
                    .map_err(error)
                })
            },
            |app, ui, ()| app.navigate(ui, 3),
        );
    }
    pub(super) fn select_source(self: &Arc<Self>, ui: &AppWindow, index: i32, kind: &str) {
        self.select_source_with(ui, index, kind, String::new());
    }
    /// Open a source's catalogue; a non-empty `query` opens it searching.
    pub(super) fn select_source_with(
        self: &Arc<Self>,
        ui: &AppWindow,
        index: i32,
        kind: &str,
        query: String,
    ) {
        // Cancel before an unavailable/disabled choice can return early.
        self.flush_detached();
        self.invalidate();
        ui.set_busy(false);
        ui.set_status("".into());
        ui.invoke_reset_catalogue_scroll();
        ui.set_catalogue_page_error("".into());
        ui.set_source_query("".into());
        {
            let mut view = self.view();
            let index = index.max(0) as usize;
            let Some(choice) = view.choices.get(index).cloned() else {
                return;
            };
            view.selected = index;
            if let Err(e) = view.source_browser.used(ui, &choice.id) {
                tracing::warn!("{e}");
            }
            view.source_filters = crate::source_filters::FilterSet::default();
            view.source_filters_loaded = false;
            view.source_filters_loading = false;
            view.applied_filters = serde_json::Value::Null;
            view.filters_active = false;
            view.query.clear();
            view.page = 0;
            view.has_more = false;
            view.saved_catalogue = None;
            view.catalogue_page_error.clear();
            view.rows.clear();
            ui.set_source_title(choice.name.into());
            ui.set_source_has_filters(choice.filters && choice.enabled);
        }
        crate::artwork::set_items(ui, ModelRc::default());
        ui.set_has_more(false);
        ui.set_source_catalog_open(true);
        ui.set_source_filters_open(false);
        ui.set_source_query(query.clone().into());
        self.browse(ui, kind, Some(query), false);
    }
    pub(super) fn browse_sources(&self, adult: bool) -> Result<BrowseSources> {
        let extensions = self.services.sources.list().map_err(error)?;
        let icons = crate::addon_icons::prepare(&self.services.sources, &extensions);
        Ok(BrowseSources {
            choices: self.sources(adult)?,
            extensions,
            icons,
        })
    }
    pub(super) fn publish_sources(&self, ui: &AppWindow, sources: BrowseSources) {
        crate::addon_icons::publish(sources.icons);
        browse_page::publish_attention(
            ui,
            sources.extensions.iter().filter(|e| !e.enabled).count(),
        );
        ui.set_extensions(ModelRc::new(VecModel::from(
            sources
                .extensions
                .into_iter()
                .map(|e| ExtensionRow {
                    icon: crate::addon_icons::image(&e.id),
                    sources: sources.choices.iter().filter(|c| c.package == e.id).count() as i32,
                    id: e.id.into(),
                    name: e.name.into(),
                    version: e.version.into(),
                    language: e.language.into(),
                    enabled: e.enabled,
                })
                .collect::<Vec<_>>(),
        )));
        {
            let mut view = self.view();
            view.choices = sources.choices;
            view.rows.clear();
            view.selected = 0;
        }
        self.render(ui);
    }
    pub(super) fn install_sources(
        &self,
        path: PathBuf,
        adult: bool,
    ) -> Result<(SourceDescriptor, BrowseSources)> {
        let metadata = std::fs::metadata(&path).map_err(error)?;
        if metadata.len() > 8 * 1024 * 1024 {
            return Err("Addon ZIP exceeds 8 MiB".into());
        }
        self.install_source_bytes(&std::fs::read(path).map_err(error)?, adult)
    }
    fn install_source_bytes(
        &self,
        bytes: &[u8],
        adult: bool,
    ) -> Result<(SourceDescriptor, BrowseSources)> {
        let id = self.services.install(bytes)?;
        let sources = self.browse_sources(adult)?;
        let descriptor = sources
            .extensions
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| "Installed source is unavailable".to_string())?;
        Ok((descriptor, sources))
    }
    pub(super) fn install(self: &Arc<Self>, ui: &AppWindow, path: PathBuf) {
        self.install_task(ui, move |app, adult| app.install_sources(path, adult));
    }
    #[cfg(not(target_os = "android"))]
    pub(super) fn install_bytes(self: &Arc<Self>, ui: &AppWindow, bytes: Vec<u8>) {
        self.install_task(ui, move |app, adult| {
            app.install_source_bytes(&bytes, adult)
        });
    }
    fn install_task(
        self: &Arc<Self>,
        ui: &AppWindow,
        work: impl FnOnce(&Arc<Self>, bool) -> Result<(SourceDescriptor, BrowseSources)>
        + Send
        + 'static,
    ) {
        let adult = ui.get_show_adult();
        self.task(
            ui,
            move |app, _| work(app, adult),
            |app, ui, (descriptor, sources)| {
                app.view().section = 3;
                ui.set_source_catalog_open(false);
                app.publish_sources(ui, sources);
                ui.set_status(
                    text::tr(if descriptor.nsfw && !ui.get_show_adult() {
                        "Addon installed. Turn on Show adult sources to select it."
                    } else if !descriptor.enabled {
                        "Updated addon needs explicit enabling before use."
                    } else {
                        "Addon installed. Choose Popular or Latest to browse."
                    })
                    .into(),
                );
            },
        );
    }
}
