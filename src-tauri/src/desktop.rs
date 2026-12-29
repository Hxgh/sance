use crate::core::history::{
    DEFAULT_MAX_BYTES, DEFAULT_MAX_ITEMS, DEFAULT_RETENTION_DAYS, HistoryStore, LibraryFilter,
    LibrarySnapshot, RetentionPolicy,
};
use crate::core::pin_state::PinRegistry;
use crate::core::translate::{CustomTranslateKind, TranslateConfig};
use crate::kit::hotkey::{ShortcutRuntime, ShortcutStatus};
#[cfg(target_os = "macos")]
use crate::kit::macos;
use crate::kit::shell::{DesktopConfig, ShellState, WindowSizeSnapshot};
use crate::kit::update::{self, ManagerState, UpdateConfig, UpdateState};
use crate::kit::{lifecycle, shortcuts, windows};
use crate::platform::platform_name;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::image::Image;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};

const UPDATE_PUBKEY: &str = include_str!("../update.key.pub");

const DEFAULT_CAPTURE_KEY: &str = "F1";
const CAPTURE_FALLBACKS: &[&str] = &["F1", "Ctrl+Alt+A", "Ctrl+Alt+S"];

const DEFAULT_PIN_KEY: &str = "F3";
const PIN_FALLBACKS: &[&str] = &["F3", "Ctrl+Alt+V", "Ctrl+Alt+P"];

const DEFAULT_RESTORE_KEY: &str = "Shift+F3";
const RESTORE_FALLBACKS: &[&str] = &["Shift+F3", "Ctrl+Alt+Shift+V", "Ctrl+Alt+R"];

#[cfg(target_os = "macos")]
const LAUNCH_AGENT_LABEL: &str = "io.hxgh.sance";
#[cfg(windows)]
const WINDOWS_RUN_NAME: &str = "Sance";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutAction {
    Capture,
    Pin,
    Restore,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct StoredPrefs {
    #[serde(default = "default_true")]
    pub tray: bool,
    #[serde(default = "default_true")]
    pub auto: bool,
    #[serde(default)]
    pub login: bool,
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default = "default_header")]
    pub header: String,
    #[serde(default = "default_capture_key")]
    pub capture_key: String,
    #[serde(default = "default_pin_key")]
    pub pin_key: String,
    #[serde(default = "default_restore_key")]
    pub restore_key: String,
    #[serde(default = "default_retention_days")]
    pub retention_days: Option<u32>,
    #[serde(default = "default_max_mb")]
    pub max_mb: u64,
    #[serde(default)]
    pub control_snap: bool,
    #[serde(default = "TranslateConfig::default_keyless")]
    pub translate: TranslateConfig,
}

impl Default for StoredPrefs {
    fn default() -> Self {
        Self {
            tray: true,
            auto: true,
            login: false,
            language: default_lang(),
            header: default_header(),
            capture_key: default_capture_key(),
            pin_key: default_pin_key(),
            restore_key: default_restore_key(),
            retention_days: default_retention_days(),
            max_mb: default_max_mb(),
            control_snap: false,
            translate: TranslateConfig::default_keyless(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_lang() -> String {
    "zh-CN".to_owned()
}

fn default_header() -> String {
    "compact".to_owned()
}

fn default_capture_key() -> String {
    DEFAULT_CAPTURE_KEY.to_owned()
}

fn default_pin_key() -> String {
    DEFAULT_PIN_KEY.to_owned()
}

fn default_restore_key() -> String {
    DEFAULT_RESTORE_KEY.to_owned()
}

fn default_retention_days() -> Option<u32> {
    Some(DEFAULT_RETENTION_DAYS)
}

fn default_max_mb() -> u64 {
    DEFAULT_MAX_BYTES / (1024 * 1024)
}

#[derive(Serialize, Clone)]
pub struct ShortcutSet {
    pub capture: ShortcutStatus,
    pub pin: ShortcutStatus,
    pub restore: ShortcutStatus,
}

#[derive(Serialize, Clone)]
pub struct RetentionSnapshot {
    pub days: Option<u32>,
    pub max_mb: u64,
}

#[derive(Serialize, Clone)]
pub struct AppSnapshot {
    pub tray: bool,
    pub auto: bool,
    pub login: bool,
    pub header: String,
    pub autostart_supported: bool,
    pub platform: &'static str,
    pub current_version: String,
    pub window_size: WindowSizeSnapshot,
    pub shortcuts: ShortcutSet,
    pub retention: RetentionSnapshot,
    pub control_snap: bool,
    pub translate: TranslateConfig,
    pub update: UpdateState,
}

#[derive(Serialize, Clone)]
struct ShortcutTriggerEvent {
    action: ShortcutAction,
}

pub struct DesktopCtx {
    prefs_path: PathBuf,
    prefs: Mutex<StoredPrefs>,
    tray_icon: Image<'static>,
    autostart_allowed: bool,
    shell: Arc<ShellState>,
    capture_hotkey: Arc<ShortcutRuntime>,
    pin_hotkey: Arc<ShortcutRuntime>,
    restore_hotkey: Arc<ShortcutRuntime>,
    history: Mutex<HistoryStore>,
    pins: Mutex<PinRegistry>,
    updater: ManagerState,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn retention_policy_from(prefs: &StoredPrefs) -> RetentionPolicy {
    RetentionPolicy {
        days: prefs.retention_days.filter(|d| *d > 0),
        max_bytes: prefs.max_mb.clamp(50, 10_240) * 1024 * 1024,
        max_items: DEFAULT_MAX_ITEMS,
    }
}

fn localized_tray_labels(lang: &str) -> (&'static str, &'static str, &'static str) {
    if lang.to_ascii_lowercase().starts_with("zh") {
        ("打开相存图库", "退出相存", "相存")
    } else {
        ("Open Sance Library", "Quit Sance", "Sance")
    }
}

fn save_prefs(path: &Path, prefs: &StoredPrefs) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(prefs) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &bytes).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        } else {
            let _ = std::fs::write(path, &bytes);
        }
    }
}

fn apply_login_os(enabled: bool) -> Result<bool, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if enabled && !lifecycle::is_valid_installed_exe(&exe) {
        return Err("invalid_install_location".to_owned());
    }
    #[cfg(target_os = "macos")]
    {
        macos::set_launch_agent(LAUNCH_AGENT_LABEL, &exe, &["--autostart"], enabled)
    }
    #[cfg(windows)]
    {
        windows::set_run_key(WINDOWS_RUN_NAME, &exe, &["--autostart"], enabled)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (exe, enabled);
        Err("unsupported".to_owned())
    }
}

fn reconcile_login_os(desired: bool, allowed: bool) -> bool {
    if !allowed {
        return desired;
    }
    let exe = std::env::current_exe().ok();
    #[cfg(target_os = "macos")]
    {
        macos::reconcile_launch_agent(
            LAUNCH_AGENT_LABEL,
            desired,
            exe.as_deref(),
            &["--autostart"],
        )
    }
    #[cfg(windows)]
    {
        windows::reconcile_run_key(WINDOWS_RUN_NAME, desired, exe.as_deref(), &["--autostart"])
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (desired, exe);
        false
    }
}

fn runtime_for(ctx: &DesktopCtx, action: ShortcutAction) -> &Arc<ShortcutRuntime> {
    match action {
        ShortcutAction::Capture => &ctx.capture_hotkey,
        ShortcutAction::Pin => &ctx.pin_hotkey,
        ShortcutAction::Restore => &ctx.restore_hotkey,
    }
}

fn update_pref_key(prefs: &mut StoredPrefs, action: ShortcutAction, key: String) {
    match action {
        ShortcutAction::Capture => prefs.capture_key = key,
        ShortcutAction::Pin => prefs.pin_key = key,
        ShortcutAction::Restore => prefs.restore_key = key,
    }
}

fn other_active_keys(ctx: &DesktopCtx, action: ShortcutAction) -> Vec<String> {
    let mut keys = Vec::new();
    for slot in [
        ShortcutAction::Capture,
        ShortcutAction::Pin,
        ShortcutAction::Restore,
    ] {
        if slot == action {
            continue;
        }
        let active = runtime_for(ctx, slot).status().active;
        if !active.is_empty() {
            keys.push(active);
        }
    }
    keys
}

fn emit_shortcut_trigger(app: &AppHandle, action: ShortcutAction) {
    let _ = app.emit("sance-shortcut", ShortcutTriggerEvent { action });
}

fn validate_endpoint(endpoint: &str) -> Result<String, String> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let lower = trimmed.to_ascii_lowercase();
    let allowed = lower.starts_with("https://")
        || lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost");
    if !allowed {
        return Err("invalid_endpoint".to_owned());
    }
    Ok(trimmed.to_owned())
}

pub fn setup(
    app: &AppHandle,
    instance: Option<lifecycle::SingleInstance>,
    autostart_launch: bool,
) -> tauri::Result<()> {
    let cfg_dir = app.path().app_config_dir()?;
    let data_dir = app.path().app_data_dir()?;
    let prefs_path = cfg_dir.join("settings.json");
    let bounds_path = cfg_dir.join("window.json");
    let history_path = data_dir.join("library").join("index.json");

    let mut prefs: StoredPrefs = std::fs::read(&prefs_path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();

    let current_exe = std::env::current_exe().ok();
    let autostart_allowed = current_exe
        .as_deref()
        .is_some_and(lifecycle::is_valid_installed_exe);
    prefs.login = reconcile_login_os(prefs.login, autostart_allowed);

    let (show_txt, quit_txt, tip_txt) = localized_tray_labels(&prefs.language);
    let shell = ShellState::new(
        DesktopConfig {
            window_label: "main",
            toolbar_id: "io.hxgh.sance.toolbar",
            tray_id: "main",
            default_size: (960, 680),
            min_size: (620, 480),
            max_size: (3840, 2400),
            tray_show_label: show_txt,
            tray_quit_label: quit_txt,
            tooltip: tip_txt,
            separate_core: false,
        },
        prefs.tray,
        bounds_path,
    );
    shell.with_compact_header(prefs.header == "compact");

    let tray_icon = Image::from_bytes(include_bytes!("../icons/tray-template.png"))?;
    shell.setup_tray(
        app,
        tray_icon.clone(),
        prefs.tray,
        Some(show_txt),
        Some(quit_txt),
    )?;

    if let Ok(dir) = update::updates_dir(app) {
        update::cleanup_updates_dir(&dir, &app.package_info().version.to_string());
    }
    let updater = ManagerState::new(UpdateConfig {
        repo: "Hxgh/sance",
        bundle_name: "Sance.app",
        bundle_id: Some("io.hxgh.sance"),
        expected_team_id: None,
        user_agent: "sance/0.1.0",
    })
    .with_minisign_pubkey(UPDATE_PUBKEY)
    .map_err(|e| tauri::Error::Io(std::io::Error::other(e)))?;

    let mut history = HistoryStore::load(history_path);
    let pins = PinRegistry::default();
    let policy = retention_policy_from(&prefs);
    if history.cleanup(now_epoch_secs(), &policy, &pins.active_ids()) > 0 {
        let _ = history.persist();
    }

    let capture_hotkey = ShortcutRuntime::new();
    let init_cap = capture_hotkey.init(
        app,
        &prefs.capture_key,
        prefs.auto,
        CAPTURE_FALLBACKS,
        Arc::new(|a| emit_shortcut_trigger(a, ShortcutAction::Capture)),
    );
    if !init_cap.active.is_empty() && init_cap.active != prefs.capture_key {
        prefs.capture_key = init_cap.active.clone();
    }

    let pin_hotkey = ShortcutRuntime::new();
    let init_pin = pin_hotkey.init(
        app,
        &prefs.pin_key,
        prefs.auto,
        PIN_FALLBACKS,
        Arc::new(|a| emit_shortcut_trigger(a, ShortcutAction::Pin)),
    );
    if !init_pin.active.is_empty() && init_pin.active != prefs.pin_key {
        prefs.pin_key = init_pin.active.clone();
    }

    let restore_hotkey = ShortcutRuntime::new();
    let init_restore = restore_hotkey.init(
        app,
        &prefs.restore_key,
        prefs.auto,
        RESTORE_FALLBACKS,
        Arc::new(|a| emit_shortcut_trigger(a, ShortcutAction::Restore)),
    );
    if !init_restore.active.is_empty() && init_restore.active != prefs.restore_key {
        prefs.restore_key = init_restore.active.clone();
    }

    save_prefs(&prefs_path, &prefs);

    let explicit_open = !autostart_launch;
    if lifecycle::show_on_launch(autostart_launch, prefs.tray, explicit_open) {
        shell.open_or_focus(app)?;
    } else {
        #[cfg(target_os = "macos")]
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }

    if let Some(instance) = instance {
        let app_for_focus = app.clone();
        let shell_for_focus = Arc::clone(&shell);
        instance.attach_focus(move || {
            let _ = shell_for_focus.open_or_focus(&app_for_focus);
        });
    }

    app.manage(DesktopCtx {
        prefs_path,
        prefs: Mutex::new(prefs),
        tray_icon,
        autostart_allowed,
        shell,
        capture_hotkey,
        pin_hotkey,
        restore_hotkey,
        history: Mutex::new(history),
        pins: Mutex::new(pins),
        updater,
    });
    Ok(())
}

pub fn handle_run_event(app: &AppHandle, event: &RunEvent) {
    if let Some(ctx) = app.try_state::<DesktopCtx>() {
        ctx.shell.handle_run_event(app, event);
    }
}

async fn make_snapshot(app: &AppHandle, ctx: &DesktopCtx) -> AppSnapshot {
    let prefs = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let update = ctx.updater.snapshot().await;
    AppSnapshot {
        tray: prefs.tray,
        auto: prefs.auto,
        login: prefs.login,
        header: prefs.header,
        autostart_supported: ctx.autostart_allowed,
        platform: platform_name(),
        current_version: match &update {
            UpdateState::UpToDate { current, .. } => current.clone(),
            _ => app.package_info().version.to_string(),
        },
        window_size: ctx.shell.current_size(),
        shortcuts: ShortcutSet {
            capture: ctx.capture_hotkey.status(),
            pin: ctx.pin_hotkey.status(),
            restore: ctx.restore_hotkey.status(),
        },
        retention: RetentionSnapshot {
            days: prefs.retention_days,
            max_mb: prefs.max_mb,
        },
        control_snap: prefs.control_snap,
        translate: prefs.translate,
        update,
    }
}

fn library_snapshot(ctx: &DesktopCtx, filter: LibraryFilter, search: &str) -> LibrarySnapshot {
    let policy = {
        let guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        retention_policy_from(&guard)
    };
    let (active_ids, click_through_ids) = {
        let pins = ctx.pins.lock().unwrap_or_else(|e| e.into_inner());
        (pins.active_ids(), pins.click_through_ids())
    };
    let history = ctx.history.lock().unwrap_or_else(|e| e.into_inner());
    history.query(filter, search, &active_ids, &click_through_ids, &policy)
}

#[tauri::command]
pub async fn get_state(app: AppHandle, ctx: State<'_, DesktopCtx>) -> Result<AppSnapshot, String> {
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub async fn set_tray(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    enabled: bool,
) -> Result<AppSnapshot, String> {
    let (show_txt, quit_txt, _) = {
        let guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        localized_tray_labels(&guard.language)
    };
    ctx.shell
        .setup_tray(
            &app,
            ctx.tray_icon.clone(),
            enabled,
            Some(show_txt),
            Some(quit_txt),
        )
        .map_err(|e| e.to_string())?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.tray = enabled;
        save_prefs(&ctx.prefs_path, &guard);
    }
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub async fn set_auto_fallback(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    enabled: bool,
) -> Result<AppSnapshot, String> {
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.auto = enabled;
        save_prefs(&ctx.prefs_path, &guard);
    }
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub async fn set_login(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    enabled: bool,
) -> Result<AppSnapshot, String> {
    let mut saved = { ctx.prefs.lock().unwrap_or_else(|e| e.into_inner()).login };
    let actual = lifecycle::set_login(&mut saved, enabled, apply_login_os)?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.login = actual;
        save_prefs(&ctx.prefs_path, &guard);
    }
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub async fn set_language(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    language: String,
) -> Result<(), String> {
    let (show_txt, quit_txt, tip_txt) = localized_tray_labels(&language);
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.language = language;
        save_prefs(&ctx.prefs_path, &guard);
    }
    ctx.shell
        .update_tray_labels(&app, show_txt, quit_txt, Some(tip_txt));
    Ok(())
}

#[tauri::command]
pub async fn set_header(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    style: String,
) -> Result<AppSnapshot, String> {
    let normalized = if style == "compact" {
        "compact"
    } else {
        "standard"
    };
    ctx.shell
        .set_compact_header(&app, normalized == "compact")
        .map_err(|e| e.to_string())?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.header = normalized.to_owned();
        save_prefs(&ctx.prefs_path, &guard);
    }
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub async fn shortcut_recording(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    active: bool,
) -> Result<(), String> {
    if active {
        ctx.capture_hotkey.begin_recording(&app);
        ctx.pin_hotkey.begin_recording(&app);
        ctx.restore_hotkey.begin_recording(&app);
    } else {
        ctx.capture_hotkey.end_recording(&app);
        ctx.pin_hotkey.end_recording(&app);
        ctx.restore_hotkey.end_recording(&app);
    }
    Ok(())
}

#[tauri::command]
pub async fn set_shortcut(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    action: ShortcutAction,
    value: String,
) -> Result<AppSnapshot, String> {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        let normalized = shortcuts::normalize(trimmed, cfg!(target_os = "macos"))
            .unwrap_or_else(|_| trimmed.to_owned());
        if other_active_keys(&ctx, action)
            .iter()
            .any(|k| k.eq_ignore_ascii_case(&normalized))
        {
            return Err("conflict:self".to_owned());
        }
    }
    let status = runtime_for(&ctx, action).apply(&app, trimmed)?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        update_pref_key(&mut guard, action, status.active.clone());
        save_prefs(&ctx.prefs_path, &guard);
    }
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub async fn restore_default_shortcut(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    action: ShortcutAction,
) -> Result<AppSnapshot, String> {
    let status = runtime_for(&ctx, action).restore_default(&app)?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        update_pref_key(&mut guard, action, status.active.clone());
        save_prefs(&ctx.prefs_path, &guard);
    }
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub async fn reset_window(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
) -> Result<WindowSizeSnapshot, String> {
    ctx.shell.reset_window_size(&app).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
pub struct SnapRectArg {
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[tauri::command]
pub fn sync_snap_button(app: AppHandle, rect: SnapRectArg) {
    if let Some(win) = app.get_webview_window("main") {
        windows::sync_snap_button(&win, rect.visible, rect.x, rect.y, rect.width, rect.height);
    }
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        macos::open_url(&url)
    }
    #[cfg(windows)]
    {
        windows::open_url(&url)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = url;
        Err("unsupported".to_owned())
    }
}

#[tauri::command]
pub fn list_library(
    ctx: State<'_, DesktopCtx>,
    filter: Option<LibraryFilter>,
    search: Option<String>,
) -> LibrarySnapshot {
    library_snapshot(
        &ctx,
        filter.unwrap_or_default(),
        search.as_deref().unwrap_or(""),
    )
}

#[tauri::command]
pub async fn set_retention(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    days: Option<u32>,
    max_mb: u64,
) -> Result<AppSnapshot, String> {
    let normalized_days = days.filter(|d| *d > 0);
    let normalized_mb = max_mb.clamp(50, 10_240);
    let policy = {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.retention_days = normalized_days;
        guard.max_mb = normalized_mb;
        save_prefs(&ctx.prefs_path, &guard);
        retention_policy_from(&guard)
    };
    let active_ids = ctx
        .pins
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_ids();
    {
        let mut history = ctx.history.lock().unwrap_or_else(|e| e.into_inner());
        if history.cleanup(now_epoch_secs(), &policy, &active_ids) > 0 {
            let _ = history.persist();
        }
    }
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub fn toggle_saved(ctx: State<'_, DesktopCtx>, id: String) -> LibrarySnapshot {
    let policy = {
        let guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        retention_policy_from(&guard)
    };
    {
        let mut history = ctx.history.lock().unwrap_or_else(|e| e.into_inner());
        if history
            .toggle_saved(&id, now_epoch_secs(), &policy)
            .is_some()
        {
            let _ = history.persist();
        }
    }
    library_snapshot(&ctx, LibraryFilter::All, "")
}

#[tauri::command]
pub fn delete_entry(ctx: State<'_, DesktopCtx>, id: String) -> LibrarySnapshot {
    {
        let mut pins = ctx.pins.lock().unwrap_or_else(|e| e.into_inner());
        pins.close(&id);
    }
    {
        let mut history = ctx.history.lock().unwrap_or_else(|e| e.into_inner());
        if history.delete(&id) {
            let _ = history.persist();
        }
    }
    library_snapshot(&ctx, LibraryFilter::All, "")
}

#[tauri::command]
pub fn clear_unpinned_unsaved(ctx: State<'_, DesktopCtx>) -> usize {
    let active_ids = ctx
        .pins
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_ids();
    let mut history = ctx.history.lock().unwrap_or_else(|e| e.into_inner());
    let removed = history.clear_unpinned_unsaved(&active_ids);
    if removed > 0 {
        let _ = history.persist();
    }
    removed
}

#[tauri::command]
pub fn restore_all_interactive(ctx: State<'_, DesktopCtx>) -> usize {
    ctx.pins
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .restore_all_interactive()
}

#[tauri::command]
pub async fn set_control_snap(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    enabled: bool,
) -> Result<AppSnapshot, String> {
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.control_snap = enabled;
        save_prefs(&ctx.prefs_path, &guard);
    }
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub async fn set_translate_config(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    free_chain_enabled: bool,
    custom_kind: CustomTranslateKind,
    custom_endpoint: String,
) -> Result<AppSnapshot, String> {
    let endpoint = validate_endpoint(&custom_endpoint)?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.translate.free_chain_enabled = free_chain_enabled;
        guard.translate.custom_kind = custom_kind;
        guard.translate.custom_endpoint = endpoint;
        save_prefs(&ctx.prefs_path, &guard);
    }
    Ok(make_snapshot(&app, &ctx).await)
}

#[tauri::command]
pub async fn update_state(ctx: State<'_, DesktopCtx>) -> Result<UpdateState, String> {
    Ok(ctx.updater.snapshot().await)
}

#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    silent: bool,
) -> Result<UpdateState, String> {
    Ok(update::check_for_updates(&app, &ctx.updater, silent).await)
}

#[tauri::command]
pub async fn download_update(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
) -> Result<UpdateState, String> {
    update::start_download(&app, &ctx.updater).await
}

#[tauri::command]
pub async fn pause_update(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
) -> Result<UpdateState, String> {
    Ok(update::pause_download(&app, &ctx.updater).await)
}

#[tauri::command]
pub async fn cancel_update(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
) -> Result<UpdateState, String> {
    Ok(update::cancel_download(&app, &ctx.updater).await)
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
) -> Result<UpdateState, String> {
    update::install_update(&app, &ctx.updater).await
}
