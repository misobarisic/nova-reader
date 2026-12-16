//! Reader's event-loop adapter for the shared sync settings surface.
//! Endpoint setup, shutdown, projection and clipboard I/O stay on workers.
use crate::perf::OnUi;
use crate::{
    AppWindow, ReaderSyncSettings, SyncInspectorRow, SyncInvite, SyncPeer, services::Services,
};
use nova_reader_ui::backend_text as text;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

const INTERVALS: &[u64] = &[30, 60, 300, 900];
static REQUEST_GENERATION: AtomicU64 = AtomicU64::new(0);
type Refresh = Arc<dyn Fn(&AppWindow) + Send + Sync>;

const PROJECT_RETRY_MIN: std::time::Duration = std::time::Duration::from_secs(5);
const PROJECT_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(5 * 60);

pub(crate) struct SyncController {
    services: Services,
    ui: slint::Weak<AppWindow>,
    refresh: Refresh,
    generation: AtomicU64,
    starting: AtomicBool,
    projecting: AtomicBool,
    pending: AtomicBool,
    closed: AtomicBool,
    addon_busy: AtomicBool,
    addon_cancel: std::sync::Mutex<Arc<AtomicBool>>,
    addon_status: std::sync::Mutex<crate::sync_addons::Status>,
    addon_check: AtomicU64,
    /// After a failed projection: when the tick may try again, and the delay
    /// to use after the next failure. Without it a persistent failure is
    /// retried (re-reading the whole state) every 600 ms tick.
    project_backoff: std::sync::Mutex<(Option<std::time::Instant>, std::time::Duration)>,
    /// Id of the invite whose ticket/QR are on screen, so unrelated cancels
    /// and refreshes cannot clear it and an expired one cannot linger.
    shown_invite: std::sync::Mutex<Option<String>>,
}

impl SyncController {
    pub(crate) fn initialize(
        services: Services,
        ui: &AppWindow,
        refresh: impl Fn(&AppWindow) + Send + Sync + 'static,
    ) -> Result<Arc<Self>, String> {
        crate::sync_settings::init(ui)?;
        let controller = Arc::new(Self {
            services,
            ui: ui.as_weak(),
            refresh: Arc::new(refresh),
            generation: AtomicU64::new(0),
            starting: AtomicBool::new(false),
            projecting: AtomicBool::new(false),
            pending: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            addon_busy: AtomicBool::new(false),
            addon_cancel: std::sync::Mutex::new(Arc::new(AtomicBool::new(false))),
            addon_status: std::sync::Mutex::default(),
            addon_check: AtomicU64::new(0),
            project_backoff: std::sync::Mutex::new((None, PROJECT_RETRY_MIN)),
            shown_invite: std::sync::Mutex::default(),
        });
        let settings = ui.global::<ReaderSyncSettings>();
        settings.set_sync_background_available(cfg!(target_os = "android"));
        settings.set_sync_qr_scan_available(cfg!(target_os = "android"));
        settings.set_invite_qr_available(true);

        // Preference editors may hold their cached settings lock while saving.
        // Never re-read their cache synchronously from the publisher callback.
        let weak = Arc::downgrade(&controller);
        crate::sync_settings::install_publisher(move || {
            nova_sync::request_local_sync();
            if let Some(controller) = weak.upgrade() {
                let next = controller.clone();
                let _ = controller.ui.on_ui(move |ui| next.refresh_status(&ui));
            }
        });

        macro_rules! action {
            ($callback:ident, |$this:ident, $window:ident| $body:expr) => {{
                let weak = Arc::downgrade(&controller);
                settings.$callback(move || {
                    if let Some($this) = weak.upgrade()
                        && let Some($window) = $this.ui.upgrade()
                    {
                        $body
                    }
                });
            }};
            ($callback:ident, |$this:ident, $window:ident, $value:ident| $body:expr) => {{
                let weak = Arc::downgrade(&controller);
                settings.$callback(move |$value| {
                    if let Some($this) = weak.upgrade()
                        && let Some($window) = $this.ui.upgrade()
                    {
                        $body
                    }
                });
            }};
        }
        action!(on_sync_changed, |this, window| {
            let enabled = window.global::<ReaderSyncSettings>().get_sync_enabled();
            this.change_settings(&window, |s| s.enabled = enabled, true);
        });
        action!(on_sync_device_name_edited, |this, window, name| {
            // Keep the raw text while typing (a trailing space starts the next
            // word); trim only for the stored value.
            window
                .global::<ReaderSyncSettings>()
                .set_sync_device_name(name.clone());
            let trimmed = name.trim();
            // Spaces alone must not rewrite storage or wake sync.
            if trimmed != nova_sync::read_settings().device_name {
                this.change_settings(&window, |s| s.device_name = trimmed.into(), false);
            }
        });
        action!(on_sync_pair_confirm_changed, |this, window, value| {
            this.change_settings(&window, |s| s.require_confirmation = value, false);
        });
        action!(on_sync_local_discovery_changed, |this, window, value| {
            this.change_settings(&window, |s| s.enable_local_discovery = value, true);
        });
        action!(on_sync_interval_picked, |this, window, index| {
            this.change_settings(&window, |s| s.interval_secs = interval(index), false);
        });
        action!(on_sync_background_changed, |this, window, value| {
            this.change_settings(&window, |s| s.background_enabled = value, false);
        });
        action!(on_sync_add_peer, |this, window, id| {
            if let Some(engine) = nova_sync::engine() {
                match engine.add_peer(id.trim()) {
                    Ok(()) => {
                        window
                            .global::<ReaderSyncSettings>()
                            .set_sync_peer_input("".into());
                        engine.sync_now();
                    }
                    Err(error) => this.notice(&window, "Could not add device", &error.to_string()),
                }
            }
            this.refresh_status(&window);
        });
        action!(on_sync_remove_peer, |this, window, id| {
            if let Some(engine) = nova_sync::engine() {
                engine.remove_peer(&id);
            }
            this.refresh_status(&window);
        });
        action!(on_sync_now, |this, window| {
            if let Some(engine) = nova_sync::engine() {
                engine.sync_now();
            }
            this.project();
            this.reconcile_addons();
            this.refresh_status(&window);
        });
        action!(on_sync_copy_identity, |this, window| {
            let identity = window.global::<ReaderSyncSettings>().get_sync_identity();
            this.copy(&window, identity.as_str());
        });
        action!(on_sync_copy_ticket, |this, window, ticket| this
            .copy(&window, &ticket));
        action!(on_sync_create_invite, |this, window| {
            if let Some(engine) = nova_sync::engine() {
                let before = engine
                    .invites()
                    .into_iter()
                    .map(|i| i.id)
                    .collect::<Vec<_>>();
                match engine.create_invite() {
                    Ok(ticket) => {
                        *this.shown_invite.lock().unwrap_or_else(|e| e.into_inner()) = engine
                            .invites()
                            .into_iter()
                            .map(|i| i.id)
                            .find(|id| !before.contains(id));
                        let global = window.global::<ReaderSyncSettings>();
                        global.set_sync_invite_qr(invite_qr(&ticket).unwrap_or_default());
                        global.set_sync_invite_ticket(ticket.into());
                        global.set_sync_link_notice(
                            text::tr("Invite ready; it expires in 15 minutes.").into(),
                        );
                    }
                    Err(error) => {
                        this.notice(&window, "Could not create invite", &error.to_string())
                    }
                }
            }
            this.refresh_status(&window);
        });
        action!(on_sync_cancel_invite, |this, window, id| {
            if let Some(engine) = nova_sync::engine() {
                engine.cancel_invite(&id);
            }
            let shown = this
                .shown_invite
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if shown.as_deref() == Some(id.as_str()) {
                this.clear_invite(&window);
            }
            this.refresh_status(&window);
        });
        action!(on_sync_join_invite, |this, window, ticket| this
            .join(&window, &ticket));
        action!(on_sync_scan_qr, |this, window| {
            #[cfg(target_os = "android")]
            {
                let weak = Arc::downgrade(&this);
                crate::android_sync::scan_invite(move |result| {
                    if let Some(controller) = weak.upgrade() {
                        let next = controller.clone();
                        let _ = controller.ui.on_ui(move |ui| match result {
                            Ok(ticket) => next.join(&ui, &ticket),
                            // Backing out of the camera is a choice, not a failure.
                            Err(error) if text::is_user_cancel(&error) => {}
                            Err(error) => next.notice(&ui, "Could not scan invite", &error),
                        });
                    }
                });
            }
            #[cfg(not(target_os = "android"))]
            this.notice(&window, "Camera scanning is available on Android only.", "");
        });
        let weak = Arc::downgrade(&controller);
        settings.on_sync_respond_pair(move |id, accept| {
            if let Some(controller) = weak.upgrade() {
                if let Some(engine) = nova_sync::engine() {
                    engine.respond_pair(&id, accept);
                }
                if let Some(ui) = controller.ui.upgrade() {
                    ui.global::<ReaderSyncSettings>()
                        .set_sync_pair_prompt_visible(false);
                }
            }
        });
        action!(on_sync_inspector_refresh, |this, window| this
            .inspector(&window));
        action!(on_sync_inspector_query_changed, |this, window, _query| this
            .inspector(&window));
        controller.refresh_status(ui);
        Ok(controller)
    }

    /// Start the sync endpoint for this window if sync is enabled. `app::run`
    /// calls this once after the first frame: binding the endpoint, and the
    /// Android JobScheduler/network-observer calls made when it attaches, are
    /// not needed to draw the first page. A settings change that already
    /// started or stopped this controller wins.
    pub(crate) fn start_if_enabled(self: &Arc<Self>) {
        if self.closed.load(Ordering::Acquire) || self.generation.load(Ordering::Acquire) != 0 {
            return;
        }
        if nova_sync::read_settings().enabled {
            self.start(false);
        }
    }

    fn clear_invite(&self, ui: &AppWindow) {
        *self.shown_invite.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let global = ui.global::<ReaderSyncSettings>();
        global.set_sync_invite_ticket("".into());
        global.set_sync_invite_qr(slint::Image::default());
    }

    fn notice(&self, ui: &AppWindow, message: &str, detail: &str) {
        let rendered = if detail.is_empty() {
            text::tr(message)
        } else {
            format!("{}: {detail}", text::tr(message))
        };
        ui.global::<ReaderSyncSettings>()
            .set_sync_link_notice(rendered.into());
    }

    fn change_settings(
        self: &Arc<Self>,
        ui: &AppWindow,
        change: impl FnOnce(&mut nova_sync::SyncSettings),
        restart: bool,
    ) {
        let mut settings = nova_sync::read_settings();
        let previous = settings.clone();
        change(&mut settings);
        if let Err(error) = serde_json::to_string(&settings)
            .map_err(|e| e.to_string())
            .and_then(|raw| {
                nova_storage::try_set_str("sync:settings", &raw).map_err(|e| e.to_string())
            })
        {
            self.notice(ui, "Could not save sync settings", &error);
            self.refresh_status(ui);
            return;
        }
        // The engine's setter also wakes cadence and pending edit schedules.
        nova_sync::write_settings(&settings);
        if !settings.enabled {
            self.stop();
        } else if restart && settings != previous {
            self.start(true);
        } else if nova_sync::engine().is_none() {
            self.start(false);
        }
        self.platform_settings(&settings);
        self.refresh_status(ui);
    }

    fn platform_settings(&self, settings: &nova_sync::SyncSettings) {
        #[cfg(target_os = "android")]
        {
            crate::android_sync::set_network_observer(settings.enabled);
            crate::android_sync::schedule_background(
                settings.enabled && settings.background_enabled,
            );
        }
        #[cfg(not(target_os = "android"))]
        let _ = settings;
    }

    fn start(self: &Arc<Self>, restart: bool) {
        let generation = REQUEST_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
        self.generation.store(generation, Ordering::Release);
        self.starting.store(true, Ordering::Release);
        let controller = self.clone();
        std::thread::spawn(move || {
            let weak = Arc::downgrade(&controller);
            let valid = || valid_start(&weak, generation);
            let result = nova_sync::foreground_engine_guarded(valid, restart);
            let next = controller.clone();
            let _ = controller.ui.on_ui(move |ui| {
                if !valid_start(&Arc::downgrade(&next), generation) {
                    return;
                }
                next.starting.store(false, Ordering::Release);
                match result {
                    Ok(Some(engine)) => next.attach(engine),
                    Ok(None) => {}
                    Err(error) => next.notice(&ui, "Could not start sync", &format!("{error:#}")),
                }
                next.refresh_status(&ui);
            });
        });
    }

    fn attach(self: &Arc<Self>, engine: Arc<nova_sync::SyncEngine>) {
        let generation = self.generation.load(Ordering::Acquire);
        let weak = Arc::downgrade(self);
        engine.set_on_remote(Arc::new(move |_| {
            if valid_start(&weak, generation)
                && let Some(controller) = weak.upgrade()
            {
                controller.project();
            }
        }));
        let weak = Arc::downgrade(self);
        engine.set_pair_callback(Arc::new(move |event| {
            if let Some(controller) = weak.upgrade() {
                let next = controller.clone();
                let _ = controller.ui.on_ui(move |ui| {
                    next.pair_event(&ui, event, generation);
                });
            }
        }));
        self.platform_settings(&nova_sync::read_settings());
        self.project();
        self.reconcile_addons();
        engine.sync_now();
    }

    fn stop(self: &Arc<Self>) {
        let previous = self.generation.load(Ordering::Acquire);
        let generation = previous.wrapping_add(1);
        // A retiring Android activity cannot invalidate a newer activity's
        // engine request or release its foreground lease.
        if REQUEST_GENERATION
            .compare_exchange(previous, generation, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        self.generation.store(generation, Ordering::Release);
        self.starting.store(false, Ordering::Release);
        self.addon_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .store(true, Ordering::Release);
        if let Some(ui) = self.ui.upgrade() {
            let global = ui.global::<ReaderSyncSettings>();
            global.set_sync_pair_prompt_visible(false);
            self.clear_invite(&ui);
        }
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || {
            nova_sync::uninstall_guarded(|| {
                REQUEST_GENERATION.load(Ordering::Acquire) == generation
                    && weak
                        .upgrade()
                        .is_none_or(|c| c.generation.load(Ordering::Acquire) == generation)
            });
        });
    }

    pub(crate) fn shutdown(self: &Arc<Self>) {
        self.closed.store(true, Ordering::Release);
        self.stop();
    }

    pub(crate) fn tick(self: &Arc<Self>, ui: &AppWindow) {
        if !ui.global::<ReaderSyncSettings>().get_sync_enabled()
            && !self.starting.load(Ordering::Acquire)
        {
            return;
        }
        // Hidden settings must not rebuild their models on every reading tick.
        if ui.get_section() == 20 || ui.global::<crate::ReaderSettingsSync>().get_open() {
            self.refresh_status(ui);
        }
        // try_lock: a save or a sync exchange holds this store while it
        // clones and commits it. Waiting here held the UI thread (input and
        // page drawing) on every such commit; the next tick looks again.
        let pending = nova_sync::local_store().ok().is_some_and(|owner| {
            let store = match owner.try_lock() {
                Ok(store) => store,
                Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => return false,
            };
            store
                .pending_domains()
                .iter()
                .any(|domain| crate::sync::handles_projection_domain(domain))
        });
        let waiting = self
            .project_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .is_some_and(|retry_at| retry_at > std::time::Instant::now());
        if pending && !waiting {
            self.project();
        }
        let now = crate::services::now().max(0) as u64;
        if now.saturating_sub(self.addon_check.load(Ordering::Relaxed)) >= 60 {
            self.addon_check.store(now, Ordering::Relaxed);
            self.reconcile_addons();
        }
    }

    fn project(self: &Arc<Self>) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        self.pending.store(true, Ordering::Release);
        if self.projecting.swap(true, Ordering::AcqRel) {
            return;
        }
        let controller = self.clone();
        let generation = self.generation.load(Ordering::Acquire);
        std::thread::spawn(move || {
            // Whether this pass carried settings. `refresh_ui` re-reads every
            // preference document and rewires its editor on the UI thread;
            // most batches are reading progress and need none of it.
            let mut settings = false;
            let result = loop {
                controller.pending.store(false, Ordering::Release);
                let result = nova_sync::flush_persistence().and_then(|_| {
                    settings |= settings_pending();
                    crate::sync::apply_remote(&controller.services.domain)
                });
                if result.is_err() || !controller.pending.load(Ordering::Acquire) {
                    break result;
                }
            };
            let next = controller.clone();
            let published = controller.ui.on_ui(move |ui| {
                next.projecting.store(false, Ordering::Release);
                if !current_generation(&next, generation) {
                    if next.pending.load(Ordering::Acquire) && !next.closed.load(Ordering::Acquire)
                    {
                        next.project();
                    }
                    return;
                }
                let failed = result.is_err();
                {
                    let mut backoff = next
                        .project_backoff
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    *backoff = if failed {
                        let delay = backoff.1;
                        (
                            Some(std::time::Instant::now() + delay),
                            (delay * 2).min(PROJECT_RETRY_MAX),
                        )
                    } else {
                        (None, PROJECT_RETRY_MIN)
                    };
                }
                match result {
                    Ok(()) => {
                        if settings && let Err(error) = crate::sync_settings::refresh_ui(&ui) {
                            next.notice(&ui, "Could not apply synced settings", &error);
                        }
                        (next.refresh)(&ui);
                        next.reconcile_addons();
                    }
                    Err(error) => {
                        next.notice(&ui, "Could not apply synced changes", &format!("{error:#}"))
                    }
                }
                next.refresh_status(&ui);
                // After a failure the tick retries once the backoff expires.
                if !failed && next.pending.load(Ordering::Acquire) {
                    next.project();
                }
            });
            if published.is_err() {
                controller.projecting.store(false, Ordering::Release);
            }
        });
    }

    fn reconcile_addons(self: &Arc<Self>) {
        if self.closed.load(Ordering::Acquire)
            || !nova_sync::read_settings().enabled
            || nova_sync::engine().is_none()
            || self.addon_busy.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *self.addon_cancel.lock().unwrap_or_else(|e| e.into_inner()) = cancel.clone();
        let controller = self.clone();
        let generation = self.generation.load(Ordering::Acquire);
        std::thread::spawn(move || {
            let result = crate::sync_addons::reconcile(&controller.services, cancel);
            let next = controller.clone();
            let published = controller.ui.on_ui(move |ui| {
                next.addon_busy.store(false, Ordering::Release);
                if !current_generation(&next, generation) {
                    if !next.closed.load(Ordering::Acquire) && nova_sync::read_settings().enabled {
                        next.reconcile_addons();
                    }
                    return;
                }
                match result {
                    Ok(status) => {
                        *next.addon_status.lock().unwrap_or_else(|e| e.into_inner()) = status;
                        (next.refresh)(&ui);
                    }
                    Err(error) => next.notice(&ui, "Could not sync addons", &error),
                }
                next.refresh_status(&ui);
            });
            if published.is_err() {
                controller.addon_busy.store(false, Ordering::Release);
            }
        });
    }

    fn pair_event(self: &Arc<Self>, ui: &AppWindow, event: nova_sync::PairEvent, generation: u64) {
        if !valid_start(&Arc::downgrade(self), generation) {
            return;
        }
        let global = ui.global::<ReaderSyncSettings>();
        match event {
            nova_sync::PairEvent::Incoming(pair) => {
                global.set_sync_pair_prompt_id(pair.id.into());
                global.set_sync_pair_prompt_name(pair.name.into());
                global.set_sync_pair_prompt_code(pair.code.into());
                global.set_sync_pair_prompt_visible(true);
            }
            nova_sync::PairEvent::Paired { name } => {
                global.set_sync_pair_prompt_visible(false);
                global.set_sync_join_input("".into());
                self.clear_invite(ui);
                self.notice(ui, "Paired with", &name);
                if let Some(engine) = nova_sync::engine() {
                    engine.sync_now();
                }
            }
        }
        self.refresh_status(ui);
    }

    fn join(&self, ui: &AppWindow, ticket: &str) {
        if let Some(engine) = nova_sync::engine() {
            match engine.join_invite(ticket.trim()) {
                Ok(()) => {
                    ui.global::<ReaderSyncSettings>()
                        .set_sync_join_input("".into());
                    self.notice(ui, "Connecting to the other device…", "");
                }
                Err(error) => self.notice(ui, "Invalid invite", &error.to_string()),
            }
        }
    }

    /// Redraw the Sync page. `peer_names` and `peer_last_seen` lock the
    /// sync store, which every save and sync exchange holds while it
    /// commits; with the page open the tick waited for that on the UI
    /// thread. Read on a worker, draw the newest read here.
    fn refresh_status(self: &Arc<Self>, ui: &AppWindow) {
        #[cfg(test)]
        self.apply_status(ui, read_status());
        #[cfg(not(test))]
        {
            let _ = ui;
            latest(&STATUS, self, read_status, |controller, ui, status| {
                controller.apply_status(ui, status)
            });
        }
    }

    fn apply_status(self: &Arc<Self>, ui: &AppWindow, status: Status) {
        let Status { settings, engine } = status;
        let global = ui.global::<ReaderSyncSettings>();
        global.set_sync_enabled(settings.enabled);
        // The field holds raw text while editing; overwriting it with the
        // stored (trimmed) value would eat a trailing space on every refresh.
        if global.get_sync_device_name().trim() != settings.device_name {
            global.set_sync_device_name(settings.device_name.clone().into());
        }
        global.set_sync_pair_confirm(settings.require_confirmation);
        global.set_sync_local_discovery(settings.enable_local_discovery);
        global.set_sync_interval_index(interval_index(settings.interval_secs));
        global.set_sync_background(settings.background_enabled);
        if let Some(EngineStatus {
            identity,
            status,
            peers,
            invites,
        }) = engine
        {
            global.set_sync_identity(identity.into());
            global.set_sync_peers(reuse_model(global.get_sync_peers(), peers));
            let shown = self
                .shown_invite
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            // Expired or cancelled elsewhere: the ticket would no longer pair.
            if shown.is_some_and(|id| !invites.contains(&id)) {
                self.clear_invite(ui);
                global.set_sync_link_notice("".into());
            }
            global.set_sync_invites(reuse_model(
                global.get_sync_invites(),
                invites
                    .into_iter()
                    .map(|id| SyncInvite { id: id.into() })
                    .collect(),
            ));
            let mut rendered = status_text(&status);
            let addons = self.addon_status.lock().unwrap_or_else(|e| e.into_inner());
            if self.addon_busy.load(Ordering::Acquire) || addons.pending > 0 {
                rendered.push_str(&format!(
                    "\n{}: {}",
                    text::tr("Addon transfers pending"),
                    addons.pending
                ));
            }
            if addons.failed > 0 {
                rendered.push_str(&format!(
                    "\n{}: {}",
                    text::tr("Addon transfers failed"),
                    addons.failed
                ));
            }
            if addons.confirmation_required > 0 {
                rendered.push_str(&format!(
                    "\n{}: {}",
                    text::tr("Addons awaiting permission approval in Browse"),
                    addons.confirmation_required
                ));
            }
            global.set_sync_status(rendered.into());
            if let Some(peer) = nova_sync::engine().and_then(|e| e.take_removed_notice()) {
                self.notice(ui, "A device removed this connection", &peer);
            }
        } else {
            global.set_sync_identity("".into());
            global.set_sync_peers(reuse_model(global.get_sync_peers(), Vec::new()));
            global.set_sync_invites(reuse_model(global.get_sync_invites(), Vec::new()));
            global.set_sync_status(if self.starting.load(Ordering::Acquire) {
                text::tr("Starting sync…").into()
            } else {
                "".into()
            });
        }
        crate::sync_settings::refresh_metadata_in_background(ui);
        if global.get_sync_inspector_active() {
            self.inspector(ui);
        }
    }

    /// The inspector reads the whole sync store under its lock: on a worker.
    fn inspector(self: &Arc<Self>, ui: &AppWindow) {
        let query = ui
            .global::<ReaderSyncSettings>()
            .get_sync_inspector_query()
            .to_lowercase();
        #[cfg(test)]
        if let Some(rows) = read_inspector(&query) {
            apply_inspector(ui, rows);
        }
        #[cfg(not(test))]
        {
            *INSPECTOR_QUERY.lock().unwrap_or_else(|e| e.into_inner()) = query;
            latest(
                &INSPECTOR,
                self,
                || {
                    let query = INSPECTOR_QUERY
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    read_inspector(&query)
                },
                |_, ui, rows| {
                    if let Some(rows) = rows {
                        apply_inspector(ui, rows);
                    }
                },
            );
        }
    }

    fn copy(self: &Arc<Self>, _ui: &AppWindow, value: &str) {
        if value.is_empty() {
            return;
        }
        let value = value.to_string();
        let weak = Arc::downgrade(self);
        copy_text(value, move |result| {
            if let Some(controller) = weak.upgrade() {
                let next = controller.clone();
                let _ = controller.ui.on_ui(move |ui| match result {
                    Ok(()) => next.notice(&ui, "Copied", ""),
                    Err(error) => next.notice(&ui, "Could not copy", &error),
                });
            }
        });
    }
}

/// Coalesces Sync page reads: one worker at a time, and a read is drawn
/// only if no newer request came while it ran (the next read draws then),
/// so an older read never puts back a value a newer one replaced.
#[cfg(not(test))]
struct Latest {
    request: AtomicU64,
    running: AtomicBool,
}

#[cfg(not(test))]
static STATUS: Latest = Latest {
    request: AtomicU64::new(0),
    running: AtomicBool::new(false),
};
#[cfg(not(test))]
static INSPECTOR: Latest = Latest {
    request: AtomicU64::new(0),
    running: AtomicBool::new(false),
};
#[cfg(not(test))]
static INSPECTOR_QUERY: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

#[cfg(not(test))]
fn latest<T: Send + 'static>(
    gate: &'static Latest,
    controller: &Arc<SyncController>,
    read: fn() -> T,
    draw: fn(&Arc<SyncController>, &AppWindow, T),
) {
    gate.request.fetch_add(1, Ordering::AcqRel);
    if gate.running.swap(true, Ordering::AcqRel) {
        return;
    }
    let controller = controller.clone();
    let spawned = std::thread::Builder::new()
        .name("reader-sync-status".into())
        .spawn(move || {
            loop {
                let seen = gate.request.load(Ordering::Acquire);
                let value = read();
                let next = controller.clone();
                let _ = controller.ui.on_ui(move |ui| {
                    if gate.request.load(Ordering::Acquire) == seen {
                        draw(&next, &ui, value);
                    }
                });
                gate.running.store(false, Ordering::Release);
                if gate.request.load(Ordering::Acquire) == seen
                    || gate.running.swap(true, Ordering::AcqRel)
                {
                    break;
                }
            }
        });
    if spawned.is_err() {
        gate.running.store(false, Ordering::Release);
    }
}

/// Whether remote settings records wait to be applied (worker only: this
/// locks the sync store). A failed read assumes they do.
fn settings_pending() -> bool {
    let Ok(owner) = nova_sync::local_store() else {
        return true;
    };
    let store = owner.lock().unwrap_or_else(|e| e.into_inner());
    store
        .pending_domains()
        .contains(&crate::sync_settings::domain())
}

/// What the Sync page shows; read off the UI thread.
struct Status {
    settings: nova_sync::SyncSettings,
    engine: Option<EngineStatus>,
}

struct EngineStatus {
    identity: String,
    status: nova_sync::SyncStatus,
    peers: Vec<SyncPeer>,
    invites: Vec<String>,
}

fn read_status() -> Status {
    let settings = nova_sync::read_settings();
    let engine = nova_sync::engine()
        .filter(|_| settings.enabled)
        .map(|engine| {
            let names = engine.peer_names();
            let status = engine.status();
            let peers = engine
                .peers()
                .into_iter()
                .map(|id| {
                    let mut last_seen = engine
                        .peer_last_seen(&id)
                        .map_or_else(|| text::tr("Never connected"), ago);
                    if let Some(attempt) = status.peer_attempts.get(&id) {
                        if attempt.in_flight {
                            last_seen = text::tr("Syncing…");
                        } else if attempt.last_error.is_some() {
                            last_seen = text::tr("Waiting to retry");
                        }
                    }
                    SyncPeer {
                        name: names.get(&id).cloned().unwrap_or_default().into(),
                        id: id.into(),
                        last_seen: last_seen.into(),
                    }
                })
                .collect::<Vec<_>>();
            EngineStatus {
                identity: engine.identity(),
                invites: engine.invites().into_iter().map(|i| i.id).collect(),
                status,
                peers,
            }
        });
    Status { settings, engine }
}

type InspectorRows = (Vec<SyncInspectorRow>, Vec<SyncInspectorRow>);

fn read_inspector(query: &str) -> Option<InspectorRows> {
    let owner = nova_sync::local_store().ok()?;
    let store = owner.lock().unwrap_or_else(|e| e.into_inner());
    let pending = store.pending_domains();
    let digest = store.digest();
    let rows = store
        .domains()
        .into_iter()
        .map(|domain| {
            let total = digest.get(&domain).map_or(0, |rows| rows.len());
            let live = store.records(&domain).len();
            SyncInspectorRow {
                title: domain.clone().into(),
                detail: format!(
                    "{live} {} · {} {}",
                    text::tr("records"),
                    total.saturating_sub(live),
                    text::tr("retained deletions")
                )
                .into(),
                status: text::tr(if pending.contains(&domain) {
                    "Pending local application"
                } else {
                    "Applied locally; peer delivery is unknown"
                })
                .into(),
            }
        })
        .collect::<Vec<_>>();
    let chapters = inspector_chapters(store.records(&crate::sync::domain("resume")), query);
    Some((rows, chapters))
}

fn apply_inspector(ui: &AppWindow, (rows, chapters): InspectorRows) {
    let global = ui.global::<ReaderSyncSettings>();
    global.set_sync_inspector_rows(reuse_model(global.get_sync_inspector_rows(), rows));
    global.set_sync_inspector_episodes(reuse_model(global.get_sync_inspector_episodes(), chapters));
}

/// Update `current` in place when it is already a `VecModel`, so a periodic
/// refresh with unchanged data keeps row delegates (and their focus) alive.
pub(crate) fn reuse_model<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    rows: Vec<T>,
) -> ModelRc<T> {
    use slint::Model;
    let Some(model) = current.as_any().downcast_ref::<VecModel<T>>() else {
        return ModelRc::new(VecModel::from(rows));
    };
    let shared = model.row_count().min(rows.len());
    let mut rows = rows.into_iter();
    for row in 0..shared {
        let next = rows.next().unwrap();
        if model.row_data(row).as_ref() != Some(&next) {
            model.set_row_data(row, next);
        }
    }
    while model.row_count() > shared {
        model.remove(model.row_count() - 1);
    }
    for row in rows {
        model.push(row);
    }
    current
}

/// Newest reading positions first. Records are parsed before the limit so a
/// large key cannot hide a recent read behind 80 older ones.
fn inspector_chapters(records: Vec<(String, String)>, query: &str) -> Vec<SyncInspectorRow> {
    let mut parsed = records
        .into_iter()
        .filter(|(key, value)| {
            key.to_lowercase().contains(query) || value.to_lowercase().contains(query)
        })
        .filter_map(|(key, raw)| {
            let progress: reader_domain::ReadingProgress = serde_json::from_str(&raw).ok()?;
            Some((key, progress))
        })
        .collect::<Vec<_>>();
    parsed.sort_by(|a, b| b.1.last_read_at.cmp(&a.1.last_read_at).then(a.0.cmp(&b.0)));
    parsed
        .into_iter()
        .take(80)
        .map(|(key, progress)| SyncInspectorRow {
            title: format!(
                "{} · {}",
                progress.chapter.series.source_id, progress.chapter.local_id
            )
            .into(),
            detail: format!(
                "{} {} · {} {:.0}%",
                text::tr("Page"),
                progress.anchor.page_index + 1,
                text::tr("offset"),
                progress.anchor.offset() * 100.
            )
            .into(),
            status: format!(
                "{} · {key}",
                text::tr(if progress.completed {
                    "Read"
                } else {
                    "Reading"
                })
            )
            .into(),
        })
        .collect()
}

fn valid_start(weak: &Weak<SyncController>, generation: u64) -> bool {
    weak.upgrade()
        .is_some_and(|c| current_generation(&c, generation) && nova_sync::read_settings().enabled)
}
fn current_generation(controller: &SyncController, generation: u64) -> bool {
    !controller.closed.load(Ordering::Acquire)
        && REQUEST_GENERATION.load(Ordering::Acquire) == generation
        && controller.generation.load(Ordering::Acquire) == generation
}
fn interval(index: i32) -> u64 {
    INTERVALS[index.clamp(0, INTERVALS.len() as i32 - 1) as usize]
}
fn interval_index(secs: u64) -> i32 {
    INTERVALS
        .iter()
        .enumerate()
        .min_by_key(|(_, value)| (value.abs_diff(secs), std::cmp::Reverse(**value)))
        .map_or(1, |(i, _)| i as i32)
}
fn ago(stamp: u64) -> String {
    let seconds = crate::services::now().max(0) as u64;
    ago_elapsed(seconds.saturating_sub(stamp))
}
pub(crate) fn ago_elapsed(elapsed: u64) -> String {
    if elapsed < 60 {
        text::tr("Just now")
    } else if elapsed < 3600 {
        text::minutes_ago(elapsed / 60)
    } else if elapsed < 86_400 {
        text::hours_ago(elapsed / 3600)
    } else {
        text::days_ago(elapsed / 86_400)
    }
}
fn status_text(status: &nova_sync::SyncStatus) -> String {
    if status.syncing {
        text::tr("Syncing…")
    } else if let Some(error) = &status.last_error {
        format!("{}: {error}", text::tr("Last sync failed"))
    } else if status.last_sync_secs > 0 {
        format!(
            "{}: {}",
            text::tr("Last synced"),
            ago(status.last_sync_secs)
        )
    } else {
        text::tr(if status.peer_count == 0 {
            "Add a peer to start syncing"
        } else {
            "Not synced yet"
        })
    }
}

fn invite_qr(ticket: &str) -> Option<slint::Image> {
    let code = qrcode::QrCode::new(ticket.as_bytes()).ok()?;
    let modules = code.width();
    let colors = code.to_colors();
    let side = (modules + 8) * 6;
    let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(side as u32, side as u32);
    let bytes = pixels.make_mut_bytes();
    bytes.fill(255);
    for y in 0..modules {
        for x in 0..modules {
            if colors[y * modules + x] == qrcode::types::Color::Dark {
                for dy in 0..6 {
                    for dx in 0..6 {
                        let offset = (((y + 4) * 6 + dy) * side + (x + 4) * 6 + dx) * 3;
                        bytes[offset..offset + 3].fill(0);
                    }
                }
            }
        }
    }
    Some(slint::Image::from_rgb8(pixels))
}

#[cfg(not(target_os = "android"))]
fn copy_text(value: String, callback: impl FnOnce(Result<(), String>) + Send + 'static) {
    type Job = (String, Box<dyn FnOnce(Result<(), String>) + Send>);
    static WORKER: std::sync::OnceLock<std::sync::mpsc::Sender<Job>> = std::sync::OnceLock::new();
    let sender = WORKER.get_or_init(|| {
        let (sender, jobs) = std::sync::mpsc::channel::<Job>();
        std::thread::spawn(move || {
            let mut clipboard = None;
            for (value, callback) in jobs {
                let result = (|| {
                    if clipboard.is_none() {
                        clipboard = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
                    }
                    clipboard
                        .as_mut()
                        .unwrap()
                        .set_text(value)
                        .map_err(|e| e.to_string())
                })();
                callback(result);
            }
        });
        sender
    });
    if let Err(error) = sender.send((value, Box::new(callback))) {
        (error.0.1)(Err(text::tr("Clipboard worker stopped")));
    }
}
#[cfg(target_os = "android")]
fn copy_text(value: String, callback: impl FnOnce(Result<(), String>) + Send + 'static) {
    std::thread::spawn(move || callback(crate::android_sync::copy_text(&value)));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopped_requests_ignore_pairing_and_unhandled_pending_domains() {
        const MODE: &str = "READER_SYNC_UI_GUARDS_CHILD";
        if let Ok(path) = std::env::var(MODE) {
            i_slint_backend_testing::init_no_event_loop();
            let services = Services::open(std::path::Path::new(&path)).unwrap();
            let ui = AppWindow::new().unwrap();
            let controller = SyncController::initialize(services, &ui, |_| {}).unwrap();
            let mut settings = nova_sync::read_settings();
            settings.enabled = true;
            nova_sync::write_settings(&settings);
            REQUEST_GENERATION.store(1, Ordering::Release);
            controller.generation.store(1, Ordering::Release);
            let incoming = || {
                nova_sync::PairEvent::Incoming(nova_sync::IncomingPair {
                    id: "request".into(),
                    name: "Peer".into(),
                    code: "123456".into(),
                })
            };
            controller.pair_event(&ui, incoming(), 1);
            assert!(
                ui.global::<ReaderSyncSettings>()
                    .get_sync_pair_prompt_visible()
            );
            controller.stop();
            controller.pair_event(&ui, incoming(), 1);
            assert!(
                !ui.global::<ReaderSyncSettings>()
                    .get_sync_pair_prompt_visible()
            );
            REQUEST_GENERATION.store(3, Ordering::Release);
            controller.stop();
            assert_eq!(
                REQUEST_GENERATION.load(Ordering::Acquire),
                3,
                "retiring activity must not invalidate a newer owner"
            );
            controller.generation.store(3, Ordering::Release);
            let owner = nova_sync::local_store().unwrap();
            {
                let mut store = owner.lock().unwrap();
                for domain in ["peers", "unknown_future", &crate::sync_addons::domain()] {
                    store.mark_pending(domain);
                }
            }
            ui.global::<ReaderSyncSettings>().set_sync_enabled(true);
            controller.tick(&ui);
            assert!(!controller.projecting.load(Ordering::Acquire));
            assert!(!owner.lock().unwrap().pending_domains().is_empty());
            assert!(
                nova_sync::engine().is_none(),
                "guard tests must not bind an endpoint"
            );
            controller.shutdown();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sync_ui::tests::stopped_requests_ignore_pairing_and_unhandled_pending_domains",
                "--nocapture",
            ])
            .env(MODE, dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    /// Storage allows one data dir per process, so UI-state tests run in a child.
    fn in_child(test: &str, body: fn(&AppWindow, &Arc<SyncController>)) {
        const MODE: &str = "READER_SYNC_UI_STATE_CHILD";
        if let Ok(path) = std::env::var(MODE) {
            i_slint_backend_testing::init_no_event_loop();
            let services = Services::open(std::path::Path::new(&path)).unwrap();
            let ui = AppWindow::new().unwrap();
            let controller = SyncController::initialize(services, &ui, |_| {}).unwrap();
            body(&ui, &controller);
            controller.shutdown();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("sync_ui::tests::{test}"), "--nocapture"])
            .env(MODE, dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[test]
    fn device_name_keeps_trailing_space_while_typing() {
        in_child(
            "device_name_keeps_trailing_space_while_typing",
            |ui, controller| {
                let global = ui.global::<ReaderSyncSettings>();
                global.invoke_sync_device_name_edited("Living ".into());
                assert_eq!(global.get_sync_device_name(), "Living ");
                assert_eq!(nova_sync::read_settings().device_name, "Living");
                controller.refresh_status(ui);
                assert_eq!(global.get_sync_device_name(), "Living ");
            },
        );
    }
    #[test]
    fn unrelated_cancel_keeps_displayed_invite() {
        in_child(
            "unrelated_cancel_keeps_displayed_invite",
            |ui, controller| {
                let global = ui.global::<ReaderSyncSettings>();
                *controller.shown_invite.lock().unwrap() = Some("mine".into());
                global.set_sync_invite_ticket("NR1-ticket".into());
                global.invoke_sync_cancel_invite("other".into());
                assert_eq!(global.get_sync_invite_ticket(), "NR1-ticket");
                global.invoke_sync_cancel_invite("mine".into());
                assert_eq!(global.get_sync_invite_ticket(), "");
            },
        );
    }
    #[test]
    fn elapsed_labels_are_plural_aware() {
        assert_eq!(ago_elapsed(30), "Just now");
        assert_eq!(ago_elapsed(60), "1 minute ago");
        assert_eq!(ago_elapsed(3600), "1 hour ago");
        assert_eq!(ago_elapsed(7200), "2 hours ago");
        assert_eq!(ago_elapsed(86_400 * 3), "3 days ago");
    }
    #[test]
    fn refresh_with_same_data_keeps_models() {
        use slint::Model;
        let first = reuse_model(
            ModelRc::default(),
            vec![SyncInvite { id: "a".into() }, SyncInvite { id: "b".into() }],
        );
        let same = reuse_model(
            first.clone(),
            vec![SyncInvite { id: "a".into() }, SyncInvite { id: "b".into() }],
        );
        assert!(std::ptr::eq(
            first
                .as_any()
                .downcast_ref::<VecModel<SyncInvite>>()
                .unwrap(),
            same.as_any()
                .downcast_ref::<VecModel<SyncInvite>>()
                .unwrap()
        ));
        let shrunk = reuse_model(same, vec![SyncInvite { id: "b".into() }]);
        assert_eq!(shrunk.row_count(), 1);
        assert_eq!(shrunk.row_data(0).unwrap().id, "b");
        assert_eq!(first.row_count(), 1, "updates happen in place");
    }
    #[test]
    fn inspector_lists_newest_record_beyond_first_eighty_keys() {
        let record = |at: i64| {
            serde_json::to_string(&reader_domain::ReadingProgress {
                chapter: reader_domain::ChapterId::new(
                    reader_domain::SeriesId::new("src", "s"),
                    format!("c{at}"),
                ),
                anchor: reader_domain::ResumeAnchor::default(),
                mode: reader_domain::ReadingMode::Webtoon,
                last_read_at: at,
                completed: false,
            })
            .unwrap()
        };
        let mut records = (0..80)
            .map(|i| (format!("a{i:03}"), record(i)))
            .collect::<Vec<_>>();
        records.push(("z999".into(), record(10_000)));
        let rows = inspector_chapters(records, "");
        assert_eq!(rows.len(), 80);
        assert!(rows[0].title.contains("c10000"), "{:?}", rows[0].title);
    }
    #[test]
    fn interval_presets_and_status_keep_real_engine_state() {
        for (i, value) in INTERVALS.iter().enumerate() {
            assert_eq!(interval(i as i32), *value);
            assert_eq!(interval_index(*value), i as i32);
        }
        assert_eq!(interval_index(180), 2);
        assert_eq!(interval(-1), 30);
        assert_eq!(interval(99), 900);
        let mut status = nova_sync::SyncStatus::default();
        assert_eq!(status_text(&status), "Add a peer to start syncing");
        status.peer_count = 1;
        assert_eq!(status_text(&status), "Not synced yet");
        status.syncing = true;
        assert_eq!(status_text(&status), "Syncing…");
    }
}
