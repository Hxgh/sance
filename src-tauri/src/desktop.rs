use crate::core::history::{
    DEFAULT_MAX_BYTES, DEFAULT_MAX_ITEMS, DEFAULT_RECORDING_MAX_BYTES, DEFAULT_RECORDING_MAX_ITEMS,
    DEFAULT_RECORDING_RETENTION_DAYS, DEFAULT_RETENTION_DAYS, LibraryFilter, LibrarySnapshot,
    MediaKind, PoolRetentionPolicy, RetentionPolicy,
};
use crate::core::overlay_translate::{
    OverlayBlock, merge_paragraphs, sample_block_colors, should_translate_block,
};
use crate::core::pin_state::PinRegistry;
use crate::core::recording::*;
use crate::core::translate::{
    CustomTranslateKind, TranslateConfig, TranslatePriority, TranslateProviderStatus,
};
use crate::core::{
    frame::*,
    history::{HistoryEntry, ItemSource, LibraryEntryView},
    pin_state::PinRecord,
    snap::LogicalRect,
    storage::Translation,
    translate::{
        TranslateEngine, TranslateRequest, config_profile_hash, detect_source_and_target,
        translation_input_hash,
    },
};
use crate::core::{media, storage::LibraryDb, translate::validate_endpoint};
use crate::kit::hotkey::{ShortcutRuntime, ShortcutStatus};
#[cfg(target_os = "macos")]
use crate::kit::macos;
use crate::kit::shell::TrayEntry;
use crate::kit::shell::{DesktopConfig, ShellState, WindowSizeSnapshot};
use crate::kit::update::{self, ManagerState, UpdateConfig, UpdateState};
use crate::kit::{lifecycle, shortcuts, windows};
#[cfg(windows)]
use crate::platform::InspectorPayload;
use crate::platform::{
    CaptureBackend, CaptureOptions, ClipboardPayload, ClipboardProvider, EventSink, NativePlatform,
    OcrProvider, PermissionService, PermissionState, PinWindowBackend, SecretStore, platform_name,
};
use crate::platform::{RecordingBackend, RecordingCompleted, RecordingEvent, RecordingRequest};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
const SECRET_KEY_ACCOUNT: &str = "translate_custom_api_key";
type Job = Box<dyn FnOnce(&AppHandle, &DesktopCtx) + Send>;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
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

const CURRENT_SETTINGS_VERSION: u32 = 2;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct StoredPrefs {
    #[serde(default)]
    pub settings_version: u32,
    pub image_max_items: Option<usize>,
    pub recording_retention_days: Option<u32>,
    pub recording_max_items: Option<usize>,
    pub recording_max_mb: u64,
    pub recording: RecordingPrefs,
    #[cfg(windows)]
    pub library_dir: Option<PathBuf>,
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
    #[serde(default = "default_capture_frame_color")]
    pub capture_frame_color: String,
    #[serde(flatten)]
    pub tools: CaptureTools,
    #[serde(default = "TranslateConfig::default_keyless")]
    pub translate: TranslateConfig,
}

impl Default for StoredPrefs {
    fn default() -> Self {
        Self {
            settings_version: CURRENT_SETTINGS_VERSION,
            image_max_items: Some(DEFAULT_MAX_ITEMS),
            recording_retention_days: Some(DEFAULT_RECORDING_RETENTION_DAYS),
            recording_max_items: Some(DEFAULT_RECORDING_MAX_ITEMS),
            recording_max_mb: DEFAULT_RECORDING_MAX_BYTES / (1024 * 1024),
            recording: RecordingPrefs::default(),
            #[cfg(windows)]
            library_dir: None,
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
            capture_frame_color: default_capture_frame_color(),
            tools: CaptureTools::default(),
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

const DEFAULT_CAPTURE_FRAME_COLOR: &str = "#C7A96B";

fn default_capture_frame_color() -> String {
    DEFAULT_CAPTURE_FRAME_COLOR.to_owned()
}

fn normalize_frame_color(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_CAPTURE_FRAME_COLOR.to_owned());
    }
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() == 3 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            let expanded: String = hex.chars().flat_map(|c| [c, c]).collect();
            return Ok(format!("#{}", expanded.to_ascii_uppercase()));
        }
        if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(format!("#{}", hex.to_ascii_uppercase()));
        }
        return Err("invalid_color".into());
    }
    if let Some(inner) = trimmed
        .strip_prefix("rgb(")
        .or_else(|| trimmed.strip_prefix("RGB("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() == 3
            && let (Ok(r), Ok(g), Ok(b)) = (
                parts[0].parse::<u8>(),
                parts[1].parse::<u8>(),
                parts[2].parse::<u8>(),
            )
        {
            return Ok(format!("#{r:02X}{g:02X}{b:02X}"));
        }
    }
    Err("invalid_color".into())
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
    pub recording: RecordingPrefs,
    pub recording_state: RecordingState,
    pub supports_60fps: bool,
    pub retention_policy: RetentionPolicy,
    pub translate_chain: Vec<TranslateProviderStatus>,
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
    pub capture_frame_color: String,
    #[serde(flatten)]
    pub tools: CaptureTools,
    pub translate: TranslateConfig,
    pub update: UpdateState,
    pub permissions: PermissionState,
}

struct PinOverlayState {
    request: u64,
    transform_key: String,
    active: bool,
    loading: bool,
    blocks: Vec<OverlayBlock>,
}

pub struct DesktopCtx {
    prefs_path: PathBuf,
    prefs: Mutex<StoredPrefs>,
    autostart_allowed: bool,
    shell: Arc<ShellState>,
    capture_hotkey: Arc<ShortcutRuntime>,
    pin_hotkey: Arc<ShortcutRuntime>,
    restore_hotkey: Arc<ShortcutRuntime>,
    history: Mutex<LibraryDb>,
    recording: Mutex<RecordingManager>,
    protected: Mutex<HashSet<String>>,
    exports: Mutex<HashMap<String, usize>>,
    pending_detail: Mutex<Option<String>>,
    pins: Mutex<PinRegistry>,
    updater: ManagerState,
    platform: Arc<NativePlatform>,
    translator: Arc<TranslateEngine>,
    active_capture_session: Mutex<Option<u64>>,
    next_session: AtomicU64,
    pin_generations: Mutex<HashMap<String, u64>>,
    pin_overlays: Mutex<HashMap<String, PinOverlayState>>,
    library_revision: AtomicU64,
    pending: Mutex<HashSet<String>>,
    tray_signature: Mutex<Option<String>>,
    capture_access: Mutex<Option<bool>>,
    #[cfg(windows)]
    inspector: Mutex<Option<(String, u64)>>,
    jobs: mpsc::Sender<(AppHandle, Job)>,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn migrate_prefs(p: &mut StoredPrefs) -> bool {
    if p.settings_version >= CURRENT_SETTINGS_VERSION {
        return false;
    }
    // v1 -> v2: clear legacy persisted annotation color and tighten untouched v1 pool defaults.
    p.tools.default_annotation_color = 0;
    if p.image_max_items == Some(500) && p.max_mb == 500 {
        p.image_max_items = Some(DEFAULT_MAX_ITEMS);
        p.max_mb = DEFAULT_MAX_BYTES >> 20;
    }
    if p.recording_max_items == Some(50) && p.recording_max_mb == 1024 {
        p.recording_max_items = Some(DEFAULT_RECORDING_MAX_ITEMS);
        p.recording_max_mb = DEFAULT_RECORDING_MAX_BYTES >> 20;
    }
    p.settings_version = CURRENT_SETTINGS_VERSION;
    true
}

fn normalize_storage(p: &mut StoredPrefs) {
    p.recording.normalize(NativePlatform.supports_60fps());
    let policy = retention_policy_from(p);
    p.retention_days = policy.images.days;
    p.image_max_items = policy.images.max_items;
    p.max_mb = policy.images.max_bytes >> 20;
    p.recording_retention_days = policy.recordings.days;
    p.recording_max_items = policy.recordings.max_items;
    p.recording_max_mb = policy.recordings.max_bytes >> 20;
}
fn retention_policy_from(prefs: &StoredPrefs) -> RetentionPolicy {
    let pool = |days: Option<u32>, items: Option<usize>, mb: u64| PoolRetentionPolicy {
        days: days.filter(|d| *d > 0),
        max_items: items.filter(|n| *n > 0),
        max_bytes: mb.clamp(50, 10240) * 1024 * 1024,
    };
    RetentionPolicy {
        images: pool(prefs.retention_days, prefs.image_max_items, prefs.max_mb),
        recordings: pool(
            prefs.recording_retention_days,
            prefs.recording_max_items,
            prefs.recording_max_mb,
        ),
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

// Serialize pin lifecycle changes off the UI thread. Native callbacks only enqueue work.
fn enqueue(app: &AppHandle, job: impl FnOnce(&AppHandle, &DesktopCtx) + Send + 'static) {
    let _ = app
        .state::<DesktopCtx>()
        .jobs
        .send((app.clone(), Box::new(job)));
}
async fn submit<T: Send + 'static>(
    app: &AppHandle,
    job: impl FnOnce(&AppHandle, &DesktopCtx) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    enqueue(app, move |a, c| {
        let _ = tx.send(job(a, c));
    });
    rx.await.map_err(|_| "host_stopped")?
}
fn sink(app: &AppHandle) -> EventSink {
    let app = app.clone();
    Arc::new(move |event| {
        enqueue(&app, move |a, c| {
            let _ = handle_native_event(a, c, event);
        })
    })
}

pub fn media_request(
    app: &AppHandle,
    request: tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let Some(ctx) = app.try_state::<DesktopCtx>() else {
        return tauri::http::Response::builder()
            .status(503)
            .body(Vec::new())
            .unwrap();
    };
    media::handle(&request, |d, i, x| {
        media::path(&ctx.history.lock().unwrap(), d, i, x)
    })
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

    let raw_prefs = std::fs::read(&prefs_path).ok();
    let had_prefs_file = raw_prefs.is_some();
    let mut prefs: StoredPrefs = raw_prefs
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();

    let migrated = had_prefs_file && migrate_prefs(&mut prefs);
    prefs.tools.normalize();
    normalize_storage(&mut prefs);
    if migrated {
        save_prefs(&prefs_path, &prefs);
    }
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

    let tray_icon = crate::tray_icon::render()?;
    shell.setup_tray(app, tray_icon, prefs.tray, Some(show_txt), Some(quit_txt))?;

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
    .with_before_install(Arc::new(|app| {
        if app
            .state::<DesktopCtx>()
            .recording
            .lock()
            .unwrap()
            .session()
            .is_some()
        {
            return Err("recording_busy".into());
        }
        Ok(())
    }))
    .with_minisign_pubkey(UPDATE_PUBKEY)
    .map_err(|e| tauri::Error::Io(std::io::Error::other(e)))?;

    let pins = PinRegistry::default();
    let policy = retention_policy_from(&prefs);
    let now = now_epoch_secs();
    #[cfg(windows)]
    let root = crate::platform::windows::resolve_library_root(
        &data_dir,
        &app.path().app_local_data_dir()?,
        prefs.library_dir.as_deref(),
    )
    .map_err(std::io::Error::other)?;
    #[cfg(not(windows))]
    let root = data_dir.join("library");
    #[cfg(windows)]
    {
        prefs.library_dir = Some(root.clone());
    }
    let history = LibraryDb::open_root(root, now, &policy).map_err(std::io::Error::other)?;
    history
        .cleanup(now, &policy, &pins.active_ids())
        .map_err(std::io::Error::other)?;

    let platform = Arc::new(NativePlatform);
    platform.cleanup_temp_drag_files();
    #[cfg(windows)]
    {
        platform.set_language(&prefs.language);
        platform.set_pin_theme(&prefs.capture_frame_color);
        let app_for_tray = app.clone();
        crate::platform::windows::set_tray_refresh(Arc::new(move || {
            let handle = app_for_tray.clone();
            let _ = app_for_tray.run_on_main_thread(move || {
                if let Some(tray) = handle.tray_by_id("main")
                    && let Ok(icon) = crate::tray_icon::render()
                {
                    let _ = tray.set_icon_with_as_template(Some(icon), false);
                }
            });
        }));
        crate::platform::windows::ensure_listener_started();
    }
    prefs.translate.has_custom_key = platform
        .read_secret(SECRET_KEY_ACCOUNT)
        .ok()
        .flatten()
        .is_some_and(|s| !s.is_empty());
    let (jobs, rx) = mpsc::channel::<(AppHandle, Job)>();
    app.manage(DesktopCtx {
        prefs_path,
        prefs: Mutex::new(prefs.clone()),
        autostart_allowed,
        shell: shell.clone(),
        capture_hotkey: ShortcutRuntime::new(),
        pin_hotkey: ShortcutRuntime::new(),
        restore_hotkey: ShortcutRuntime::new(),
        history: Mutex::new(history),
        pins: Mutex::new(pins),
        updater,
        platform,
        translator: Arc::new(TranslateEngine::new().map_err(std::io::Error::other)?),
        active_capture_session: Mutex::default(),
        recording: Mutex::default(),
        protected: Mutex::default(),
        exports: Mutex::default(),
        pending_detail: Mutex::default(),
        next_session: AtomicU64::new(1),
        pin_generations: Mutex::default(),
        pin_overlays: Mutex::default(),
        library_revision: AtomicU64::new(0),
        pending: Mutex::default(),
        tray_signature: Mutex::default(),
        capture_access: Mutex::default(),
        #[cfg(windows)]
        inspector: Mutex::default(),
        jobs,
    });
    std::thread::Builder::new()
        .name("sance-host".into())
        .spawn(move || {
            for (app, job) in rx {
                job(&app, &app.state::<DesktopCtx>());
            }
        })?;
    let ctx = app.state::<DesktopCtx>();
    for (action, key, fallbacks) in [
        (
            ShortcutAction::Capture,
            &prefs.capture_key,
            CAPTURE_FALLBACKS,
        ),
        (ShortcutAction::Pin, &prefs.pin_key, PIN_FALLBACKS),
        (
            ShortcutAction::Restore,
            &prefs.restore_key,
            RESTORE_FALLBACKS,
        ),
    ] {
        let _status = runtime_for(&ctx, action).init(
            app,
            key,
            prefs.auto,
            fallbacks,
            Arc::new(move |a| {
                enqueue(a, move |a, c| {
                    if matches!(action, ShortcutAction::Capture)
                        && c.recording.lock().unwrap().session().is_some()
                    {
                        let _ = end_recording(a, c, false);
                    } else {
                        let _ = shortcut(a, c, action);
                    }
                })
            }),
        );
        // 启动时的备用键仅为运行期回退，保留用户请求的 prefs 键。
    }
    save_prefs(&ctx.prefs_path, &ctx.prefs.lock().unwrap());
    app.on_menu_event(|app, event| {
        let menu = event.id().as_ref();
        if let Some(id) = menu.strip_prefix("sance:recent:") {
            let id = id.to_owned();
            enqueue(app, move |a, c| {
                if entry(c, &id).is_ok_and(|e| e.media_kind.recording()) {
                    open_detail(a, c, &id);
                } else {
                    let _ = pin_existing(a, c, &id);
                }
            });
        } else if menu == "sance:stop-recording" {
            enqueue(app, |a, c| {
                let _ = end_recording(a, c, false);
            });
        } else if menu == "sance:restore-interactive" {
            enqueue(app, |a, c| {
                restore_interactive(a, c);
            });
        }
    });
    refresh_tray(app, &ctx);
    let timer = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(3600));
        interval.tick().await;
        loop {
            interval.tick().await;
            enqueue(&timer, |a, c| {
                if cleanup(c, false).is_ok_and(|n| n > 0) {
                    changed(a, c);
                }
            });
        }
    });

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

    Ok(())
}

pub fn handle_run_event(app: &AppHandle, event: &RunEvent) {
    if let Some(ctx) = app.try_state::<DesktopCtx>() {
        if matches!(event,RunEvent::WindowEvent{label,event:tauri::WindowEvent::Destroyed,..} if label=="main")
        {
            ctx.protected.lock().unwrap().clear();
            ctx.pending_detail.lock().unwrap().take();
        }
        ctx.shell.handle_run_event(app, event);
    }
}

async fn make_snapshot(app: &AppHandle, ctx: &DesktopCtx) -> Result<AppSnapshot, String> {
    let platform = ctx.platform.clone();
    let permissions = tauri::async_runtime::spawn_blocking(move || platform.permissions())
        .await
        .map_err(|_| "permission_check_failed")?;
    let prefs = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let update = ctx.updater.snapshot().await;
    Ok(AppSnapshot {
        recording: prefs.recording,
        recording_state: ctx.recording.lock().unwrap().state(),
        supports_60fps: ctx.platform.supports_60fps(),
        retention_policy: retention_policy_from(&prefs),
        translate_chain: ctx.translator.chain_status(&prefs.translate),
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
        capture_frame_color: normalize_frame_color(&prefs.capture_frame_color)
            .unwrap_or_else(|_| default_capture_frame_color()),
        permissions,
        tools: prefs.tools,
        translate: prefs.translate,
        update,
    })
}

fn library_snapshot(
    ctx: &DesktopCtx,
    filter: LibraryFilter,
    search: &str,
    source_app: Option<&str>,
) -> Result<LibrarySnapshot, String> {
    let policy = {
        let guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        retention_policy_from(&guard)
    };
    let (active_ids, click_through_ids) = {
        let pins = ctx.pins.lock().unwrap_or_else(|e| e.into_inner());
        (pins.active_ids(), pins.click_through_ids())
    };
    let history = ctx.history.lock().unwrap_or_else(|e| e.into_inner());
    history.query(
        filter,
        search,
        source_app,
        &active_ids,
        &click_through_ids,
        &policy,
    )
}

#[tauri::command]
pub async fn get_state(app: AppHandle, ctx: State<'_, DesktopCtx>) -> Result<AppSnapshot, String> {
    make_snapshot(&app, &ctx).await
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
    let tray_icon = crate::tray_icon::render().map_err(|e| e.to_string())?;
    ctx.shell
        .setup_tray(&app, tray_icon, enabled, Some(show_txt), Some(quit_txt))
        .map_err(|e| e.to_string())?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.tray = enabled;
        save_prefs(&ctx.prefs_path, &guard);
    }
    refresh_tray(&app, &ctx);
    make_snapshot(&app, &ctx).await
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
    make_snapshot(&app, &ctx).await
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
    make_snapshot(&app, &ctx).await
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
        guard.language = language.clone();
        save_prefs(&ctx.prefs_path, &guard);
    }
    #[cfg(windows)]
    ctx.platform.set_language(&language);
    ctx.shell
        .update_tray_labels(&app, show_txt, quit_txt, Some(tip_txt));
    refresh_tray(&app, &ctx);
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
    make_snapshot(&app, &ctx).await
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

fn resume_shortcut_slots(app: &AppHandle, ctx: &DesktopCtx, skip: Option<ShortcutAction>) {
    for slot in [
        ShortcutAction::Capture,
        ShortcutAction::Pin,
        ShortcutAction::Restore,
    ] {
        if skip != Some(slot) {
            runtime_for(ctx, slot).end_recording(app);
        }
    }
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
            resume_shortcut_slots(&app, &ctx, None);
            return Err("conflict:self".to_owned());
        }
    }
    let applied = runtime_for(&ctx, action).apply(&app, trimmed);
    resume_shortcut_slots(&app, &ctx, Some(action));
    let status = applied?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        update_pref_key(&mut guard, action, status.active.clone());
        save_prefs(&ctx.prefs_path, &guard);
    }
    make_snapshot(&app, &ctx).await
}

#[tauri::command]
pub async fn restore_default_shortcut(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    action: ShortcutAction,
) -> Result<AppSnapshot, String> {
    resume_shortcut_slots(&app, &ctx, Some(action));
    let status = runtime_for(&ctx, action).restore_default(&app)?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        update_pref_key(&mut guard, action, status.active.clone());
        save_prefs(&ctx.prefs_path, &guard);
    }
    make_snapshot(&app, &ctx).await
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
    source_app: Option<String>,
) -> Result<LibrarySnapshot, String> {
    library_snapshot(
        &ctx,
        filter.unwrap_or_default(),
        search.as_deref().unwrap_or(""),
        source_app.as_deref(),
    )
}

fn tray_entries(lang: &str, recent: &[HistoryEntry], through: usize) -> Vec<TrayEntry> {
    let zh = lang.starts_with("zh");
    let mut extras = Vec::new();
    if !recent.is_empty() {
        let items = recent
            .iter()
            .take(8)
            .map(|e| {
                let label = match e.source {
                    ItemSource::ClipboardText => if zh { "纯文本" } else { "Plain text" }.into(),
                    ItemSource::ClipboardColor => e
                        .payload
                        .as_deref()
                        .and_then(parse_clipboard_color)
                        .map(format_hex)
                        .unwrap_or_default(),
                    _ => {
                        let size = format!("{}×{}", e.width, e.height);
                        let format = match e.media_kind {
                            MediaKind::Mp4 => Some("MP4"),
                            MediaKind::Gif => Some("GIF"),
                            _ => None,
                        };
                        if let Some(format) = format {
                            format!("{format} · {size}")
                        } else if let Some(app) = &e.source_app {
                            format!("{} · {size}", app.chars().take(30).collect::<String>())
                        } else {
                            size
                        }
                    }
                };
                TrayEntry::Item {
                    id: format!("sance:recent:{}", e.id),
                    label,
                    enabled: true,
                }
            })
            .collect();
        extras.push(TrayEntry::Submenu {
            id: "sance:recent".into(),
            label: if zh { "最近项目" } else { "Recent" }.into(),
            items,
        });
    }
    if through > 0 {
        extras.push(TrayEntry::Item {
            id: "sance:restore-interactive".into(),
            label: if zh {
                "恢复所有贴图交互"
            } else {
                "Restore pin interaction"
            }
            .into(),
            enabled: true,
        });
    }
    extras
}
fn refresh_tray(app: &AppHandle, c: &DesktopCtx) {
    let lang = {
        let p = c.prefs.lock().unwrap();
        if !p.tray {
            return;
        }
        p.language.clone()
    };
    let recent = c
        .history
        .lock()
        .unwrap()
        .recent_entries(8)
        .unwrap_or_default();
    let count = c.pins.lock().unwrap().click_through_count();
    let extras = tray_entries(&lang, &recent, count);
    let signature = format!(
        "{lang}|{}|{count}|{:?}",
        c.recording.lock().unwrap().session().is_some(),
        extras
    );
    if c.tray_signature.lock().unwrap().as_ref() == Some(&signature) {
        return;
    }
    *c.tray_signature.lock().unwrap() = Some(signature);
    if c.recording.lock().unwrap().session().is_some() {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let _ = recording_menu(&handle, &lang, &extras);
        });
    } else {
        let _ = c.shell.update_tray_extras(app, &extras);
    }
}
// The kit reserves the first row for Show. During recording Stop must precede it.
fn recording_menu(app: &AppHandle, lang: &str, extras: &[TrayEntry]) -> tauri::Result<()> {
    use tauri::menu::{MenuBuilder, SubmenuBuilder};
    let Some(tray) = app.tray_by_id("main") else {
        return Ok(());
    };
    let (show, quit, _) = localized_tray_labels(lang);
    let stop = if lang.starts_with("zh") {
        "停止录制"
    } else {
        "Stop recording"
    };
    let mut menu = MenuBuilder::new(app)
        .text("sance:stop-recording", stop)
        .text("show", show);
    for extra in extras {
        match extra {
            TrayEntry::Item { id, label, .. } => menu = menu.text(id.as_str(), label),
            TrayEntry::Submenu { id, label, items } => {
                let mut sub = SubmenuBuilder::with_id(app, id.as_str(), label);
                for item in items {
                    if let TrayEntry::Item { id, label, .. } = item {
                        sub = sub.text(id.as_str(), label);
                    }
                }
                menu = menu.item(&sub.build()?);
            }
            TrayEntry::Separator => menu = menu.separator(),
        }
    }
    tray.set_menu(Some(menu.separator().text("quit", quit).build()?))
}
fn emit_library_changed(app: &AppHandle, c: &DesktopCtx) {
    let rev = c.library_revision.fetch_add(1, Ordering::Relaxed) + 1;
    if app.get_webview_window("main").is_some() {
        let _ = app.emit_to("main", "sance-library-changed", rev);
    }
}
fn changed(app: &AppHandle, c: &DesktopCtx) {
    refresh_tray(app, c);
    emit_library_changed(app, c);
}
fn policy(c: &DesktopCtx) -> RetentionPolicy {
    retention_policy_from(&c.prefs.lock().unwrap())
}
fn cleanup(c: &DesktopCtx, clear: bool) -> Result<usize, String> {
    let mut active = c.pins.lock().unwrap().active_ids();
    active.extend(c.protected.lock().unwrap().iter().cloned());
    active.extend(c.exports.lock().unwrap().keys().cloned());
    active.extend(c.pending_detail.lock().unwrap().iter().cloned());
    let policy = policy(c);
    let removed = {
        let db = c.history.lock().unwrap();
        if clear {
            db.clear_unpinned_unsaved(&active)?
        } else {
            db.cleanup(now_epoch_secs(), &policy, &active)?
        }
    };
    for id in &removed {
        c.pins.lock().unwrap().remove_closed_id(id);
        #[cfg(windows)]
        dismiss(c, id);
    }
    Ok(removed.len())
}
fn entry(c: &DesktopCtx, id: &str) -> Result<HistoryEntry, String> {
    c.history
        .lock()
        .unwrap()
        .get_entry(id)?
        .ok_or_else(|| "entry_not_found".into())
}
fn view(c: &DesktopCtx, id: &str) -> Result<LibraryEntryView, String> {
    let mut entry = entry(c, id)?;
    let pins = c.pins.lock().unwrap();
    let pin = pins.get(id);
    entry.click_through = pin.is_some_and(|p| p.click_through);
    Ok(LibraryEntryView {
        entry,
        is_pinned: pin.is_some(),
    })
}
fn original(c: &DesktopCtx, id: &str) -> Result<Raster, String> {
    // Use the same ID and symlink checks as the gallery protocol.
    let req = tauri::http::Request::builder()
        .uri(format!("sance-media://localhost/original-{id}.png"))
        .body(vec![])
        .map_err(|_| "invalid_id")?;
    let res = media::handle(&req, |d, i, x| {
        media::path(&c.history.lock().unwrap(), d, i, x)
    });
    if !res.status().is_success() {
        return Err("image_not_found".into());
    }
    Raster::from_png_bytes(res.body())
}
fn content(c: &DesktopCtx, e: &HistoryEntry) -> Result<PinContent, String> {
    Ok(match e.source {
        ItemSource::ClipboardText => PinContent::Text(e.payload.clone().ok_or("missing_text")?),
        ItemSource::ClipboardColor => PinContent::Color(
            e.payload
                .as_deref()
                .and_then(parse_clipboard_color)
                .ok_or("invalid_color")?,
        ),
        _ => PinContent::Image(original(c, &e.id)?),
    })
}
fn copy(c: &DesktopCtx, id: &str) -> Result<(), String> {
    let e = entry(c, id)?;
    c.platform.write_clipboard(&match content(c, &e)? {
        PinContent::Image(r) => ClipboardPayload::Image(r.apply_transform(e.transform)),
        PinContent::Color(v) => ClipboardPayload::Color(v),
        PinContent::Text(v) => ClipboardPayload::Text(v),
    })
}
fn save_as(c: &DesktopCtx, id: &str) -> Result<bool, String> {
    let e = entry(c, id)?;
    match e.media_kind {
        MediaKind::Mp4 => {
            let path = entry_path(c, id)?;
            c.platform.save_file_dialog("Sance.mp4", "mp4", &path)
        }
        MediaKind::Gif => {
            let path = entry_path(c, id)?;
            c.platform.save_file_dialog("Sance.gif", "gif", &path)
        }
        _ => {
            let png = original(c, id)?
                .apply_transform(e.transform)
                .to_png_bytes()?;
            c.platform.save_png_dialog("Sance.png", &png)
        }
    }
}
fn create(
    c: &DesktopCtx,
    data: ClipboardPayload,
    rect: Option<LogicalRect>,
    source_app: Option<String>,
) -> Result<(HistoryEntry, PinContent), String> {
    let mut png = None;
    let mut thumb = None;
    let (source, payload, content, width, height) = match data {
        ClipboardPayload::Image(r) => {
            png = Some(r.to_png_bytes()?);
            thumb = Some(r.make_thumbnail_png(320)?);
            (
                if rect.is_some() {
                    ItemSource::Capture
                } else {
                    ItemSource::ClipboardImage
                },
                None,
                PinContent::Image(r.clone()),
                r.width,
                r.height,
            )
        }
        ClipboardPayload::Text(t) => (
            ItemSource::ClipboardText,
            Some(t.clone()),
            PinContent::Text(t),
            320,
            180,
        ),
        ClipboardPayload::Color(v) => (
            ItemSource::ClipboardColor,
            Some(format_hex(v)),
            PinContent::Color(v),
            180,
            120,
        ),
    };
    let e = HistoryEntry {
        media_kind: MediaKind::from_source(source),
        duration_ms: None,
        fps: None,
        has_audio: false,
        id: new_entry_id(),
        created_at: now_epoch_secs(),
        closed_at: None,
        expires_at: None,
        is_saved: false,
        source,
        source_app,
        file_size: (png.as_ref().map_or(0, Vec::len)
            + thumb.as_ref().map_or(0, Vec::len)
            + payload.as_ref().map_or(0, String::len)) as u64,
        width,
        height,
        payload,
        qr_payloads: vec![],
        ocr_transform_key: None,
        display_key: None,
        base_width: Some(rect.map_or(width as f64, |r| r.width)),
        base_height: Some(rect.map_or(height as f64, |r| r.height)),
        click_through: false,
        translate_target_lang: None,
        opacity: 1.,
        ocr_text: None,
        translated_text: None,
        translate_provider: None,
        transform: Default::default(),
        last_x: rect.map(|r| r.x),
        last_y: rect.map(|r| r.y),
        last_scale: Some(1.),
        thumb_path: None,
    };
    c.history
        .lock()
        .unwrap()
        .insert_entry(&e, png.as_deref(), thumb.as_deref())?;
    Ok((e, content))
}
fn base(e: &HistoryEntry) -> (f64, f64) {
    let w = e.base_width.unwrap_or(e.width as f64);
    let h = e.base_height.unwrap_or(e.height as f64);
    if e.transform.rotation % 180 == 90 {
        (h, w)
    } else {
        (w, h)
    }
}
fn record(pins: &PinRegistry, e: &HistoryEntry) -> PinRecord {
    let (x, y) = pins.next_staggered_origin(e.last_x.unwrap_or(96.), e.last_y.unwrap_or(96.));
    PinRecord {
        history_id: e.id.clone(),
        x,
        y,
        scale: e.last_scale.unwrap_or(1.),
        opacity: e.opacity,
        click_through: false,
        transform: e.transform,
    }
}
fn persist(db: &LibraryDb, p: &PinRecord, e: &HistoryEntry) -> Result<(), String> {
    db.update_pin_geometry(
        &e.id,
        (p.x, p.y),
        p.scale,
        p.opacity,
        e.display_key.as_deref(),
        (
            e.base_width.unwrap_or(e.width as f64),
            e.base_height.unwrap_or(e.height as f64),
        ),
    )?;
    db.update_transform(&e.id, p.transform)?;
    db.update_click_through(&e.id, p.click_through)?;
    Ok(())
}
fn generation(c: &DesktopCtx, id: &str) -> Option<u64> {
    c.pin_generations.lock().unwrap().get(id).copied()
}
fn open(
    app: &AppHandle,
    c: &DesktopCtx,
    e: &HistoryEntry,
    p: PinRecord,
    content: PinContent,
) -> Result<(), String> {
    let generation = c.next_session.fetch_add(1, Ordering::Relaxed);
    let (language, frame_color) = {
        let prefs = c.prefs.lock().unwrap();
        (prefs.language.clone(), prefs.capture_frame_color.clone())
    };
    c.platform.open_pin(
        PinSpec {
            frame_color,
            record: p.clone(),
            content,
            base_size: base(e),
            saved: e.is_saved,
            language,
            generation,
        },
        sink(app),
    )?;
    let result = {
        let db = c.history.lock().unwrap();
        persist(&db, &p, e).and_then(|_| db.mark_open(&e.id))
    };
    if !matches!(result, Ok(true)) {
        let _ = c.platform.close_pin(&e.id, generation);
        return Err(result.err().unwrap_or_else(|| "entry_not_found".into()));
    }
    c.pins.lock().unwrap().insert(p);
    c.pin_generations
        .lock()
        .unwrap()
        .insert(e.id.clone(), generation);
    Ok(())
}
fn through(c: &DesktopCtx, id: &str, g: u64, enabled: bool) -> Result<(), String> {
    c.platform.patch_pin(
        id,
        g,
        PinPatch {
            click_through: Some(enabled),
            ..Default::default()
        },
    )?;
    c.pins.lock().unwrap().set_click_through(id, enabled);
    c.history
        .lock()
        .unwrap()
        .update_click_through(id, enabled)?;
    Ok(())
}
fn restore_interactive(app: &AppHandle, c: &DesktopCtx) -> usize {
    let ids = c.pins.lock().unwrap().click_through_ids();
    let n = ids
        .iter()
        .filter(|id| generation(c, id).is_some_and(|g| through(c, id, g, false).is_ok()))
        .count();
    if n > 0 {
        changed(app, c);
    }
    n
}
fn pin_existing(app: &AppHandle, c: &DesktopCtx, id: &str) -> Result<(), String> {
    if let Some(g) = generation(c, id) {
        if c.pins
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|p| p.click_through)
        {
            through(c, id, g, false)?;
        }
        c.platform.bring_pin_to_front(id, g)?;
    } else {
        let e = entry(c, id)?;
        let p = record(&c.pins.lock().unwrap(), &e);
        open(app, c, &e, p, content(c, &e)?)?;
    }
    changed(app, c);
    Ok(())
}
fn take_closed(pins: &mut PinRegistry) -> Option<PinRecord> {
    // pop_recently_closed optimistically activates; commit only after native open succeeds.
    let mut p = pins.pop_recently_closed()?;
    pins.forget(&p.history_id);
    p.click_through = false;
    Some(p)
}
fn finish_capture(c: &DesktopCtx, session: u64) -> bool {
    let mut current = c.active_capture_session.lock().unwrap();
    current.take_if(|s| *s == session).is_some()
}
fn capture_access_changed(app: &AppHandle, c: &DesktopCtx, granted: bool) {
    let changed = {
        let mut access = c.capture_access.lock().unwrap();
        let changed = *access != Some(granted);
        *access = Some(granted);
        changed
    };
    if !granted {
        let _ = c.shell.open_or_focus(app);
    }
    if changed && let Some(window) = app.get_webview_window("main") {
        let _ = window.emit("sance-screen-capture-access", granted);
    }
}
fn format_overlay_shortcut(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = trimmed
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if cfg!(target_os = "macos") {
        let mut out = String::new();
        for part in parts {
            match part {
                "CommandOrControl" | "Super" | "Cmd" | "Command" | "Meta" => out.push('⌘'),
                "Control" | "Ctrl" => out.push('⌃'),
                "Alt" | "Option" => out.push('⌥'),
                "Shift" => out.push('⇧'),
                other => out.push_str(other),
            }
        }
        out
    } else {
        parts
            .into_iter()
            .map(|p| match p {
                "CommandOrControl" | "Control" => "Ctrl",
                "Super" | "Meta" => "Win",
                other => other,
            })
            .collect::<Vec<_>>()
            .join("+")
    }
}

fn shortcut(app: &AppHandle, c: &DesktopCtx, action: ShortcutAction) -> Result<(), String> {
    match action {
        ShortcutAction::Capture => {
            if c.recording.lock().unwrap().session().is_some() {
                return Err("recording_busy".into());
            }
            let session = c.next_session.fetch_add(1, Ordering::Relaxed);
            {
                let mut active = c.active_capture_session.lock().unwrap();
                if active.is_some() {
                    return Ok(());
                }
                *active = Some(session);
            }
            let options = {
                let prefs = c.prefs.lock().unwrap();
                let pin_active = c.pin_hotkey.status().active;
                CaptureOptions {
                    tools: prefs.tools.clone(),
                    control_snap: prefs.control_snap,
                    language: prefs.language.clone(),
                    pin_shortcut: format_overlay_shortcut(&pin_active),
                    frame_color: normalize_frame_color(&prefs.capture_frame_color)
                        .unwrap_or_else(|_| default_capture_frame_color()),
                }
            };
            if let Err(code) = c.platform.start_capture(session, options, sink(app)) {
                finish_capture(c, session);
                if code == "permission_denied:screen_capture" {
                    capture_access_changed(app, c, false);
                }
                return Err(code);
            }
        }
        ShortcutAction::Pin => {
            let session = *c.active_capture_session.lock().unwrap();
            if session.is_some_and(|s| c.platform.commit_active_capture_as_pin(s)) {
                return Ok(());
            }
            if let Some(data) = c.platform.read_clipboard()? {
                let (e, content) = create(c, data, None, None)?;
                let p = record(&c.pins.lock().unwrap(), &e);
                let result = open(app, c, &e, p, content);
                if result.is_err() {
                    mark_closed(c, &e.id)?;
                }
                cleanup(c, false)?;
                changed(app, c);
                result?;
            }
        }
        ShortcutAction::Restore => loop {
            let Some(p) = take_closed(&mut c.pins.lock().unwrap()) else {
                break;
            };
            let Some(e) = c.history.lock().unwrap().get_entry(&p.history_id)? else {
                continue;
            };
            open(app, c, &e, p, content(c, &e)?)?;
            changed(app, c);
            break;
        },
    }
    Ok(())
}
fn mark_closed(c: &DesktopCtx, id: &str) -> Result<(), String> {
    let policy = policy(c);
    c.history
        .lock()
        .unwrap()
        .mark_closed(id, now_epoch_secs(), &policy)?;
    Ok(())
}
fn archive_copy(
    app: &AppHandle,
    c: &DesktopCtx,
    data: ClipboardPayload,
    source: Option<String>,
) -> Result<(), String> {
    let (e, _) = create(c, data, None, source)?;
    mark_closed(c, &e.id)?;
    cleanup(c, false)?;
    changed(app, c);
    Ok(())
}
fn open_detail(app: &AppHandle, c: &DesktopCtx, id: &str) {
    *c.pending_detail.lock().unwrap() = Some(id.to_owned());
    if c.shell.open_or_focus(app).is_ok() {
        let _ = app.emit_to("main", "sance-open-detail", id);
    }
}
fn begin_recording(
    app: &AppHandle,
    c: &DesktopCtx,
    session: u64,
    rect: LogicalRect,
    display_id: Option<String>,
    source_app: Option<String>,
    format_override: Option<RecordingFormat>,
) -> Result<(), String> {
    let mut prefs = c.prefs.lock().unwrap().recording;
    if let Some(fmt) = format_override {
        prefs.format = fmt;
    }
    prefs.normalize(c.platform.supports_60fps());
    let id = new_entry_id();
    let ext = match prefs.format {
        RecordingFormat::Mp4 => "mp4",
        RecordingFormat::Gif => "gif",
    };
    let staged_path = c.history.lock().unwrap().staging_path(&id, ext)?;
    let request = RecordingRequest {
        session,
        rect,
        display_id,
        source_app,
        prefs,
        staged_path,
        id,
    };
    c.recording.lock().unwrap().start(session)?;
    let handle = app.clone();
    let callback = request.clone();
    let result = c.platform.start_recording(
        request.clone(),
        Arc::new(move |event| {
            let req = callback.clone();
            enqueue(&handle, move |a, c| recording_event(a, c, req, event))
        }),
    );
    if let Err(ref code) = result {
        recording_event(app, c, request, RecordingEvent::Failed(code.clone()))
    } else {
        refresh_tray(app, c)
    }
    result
}
fn recording_event(app: &AppHandle, c: &DesktopCtx, r: RecordingRequest, event: RecordingEvent) {
    use RecordingState::*;
    let mut manager = c.recording.lock().unwrap();
    if manager.session() != Some(r.session) {
        return;
    }
    match event {
        RecordingEvent::Started | RecordingEvent::Resumed => {
            manager.transition(r.session, Recording);
            return;
        }
        RecordingEvent::Paused => {
            manager.transition(r.session, Paused);
            return;
        }
        _ => {}
    }
    let discard = manager.state() == Discarding;
    manager.transition(r.session, Finalizing);
    drop(manager);
    let result = match event {
        RecordingEvent::Completed(done) if !discard => commit_completed(app, c, &r, done),
        RecordingEvent::Failed(code) => Err(code),
        _ => Ok(()),
    };
    if c.history
        .lock()
        .unwrap()
        .staging_path(
            &r.id,
            r.staged_path
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or_default(),
        )
        .is_ok_and(|p| p == r.staged_path)
    {
        let _ = std::fs::remove_file(&r.staged_path);
    }
    c.recording.lock().unwrap().transition(r.session, Idle);
    if let Err(code) = result {
        let zh = c.prefs.lock().unwrap().language.starts_with("zh");
        let notice = localized_recording_error(zh, &code);
        let _ = app.emit_to("main", "sance-recording-error", &code);
        c.platform.show_record_notice(notice);
    }
    changed(app, c);
}
fn localized_recording_error(zh: bool, code: &str) -> &'static str {
    match (zh, code) {
        (true, "recording_start_timeout") => "录制启动超时",
        (false, "recording_start_timeout") => "Recording start timed out",
        (true, "recording_writer_failed") => "录制写入失败",
        (false, "recording_writer_failed") => "Recording writer failed",
        (true, "gif_export_failed") => "GIF 导出失败",
        (false, "gif_export_failed") => "GIF export failed",
        (true, "recording_limit") => "录制超出限制",
        (false, "recording_limit") => "Recording limit exceeded",
        (true, "recording_busy") => "已有录制正在进行",
        (false, "recording_busy") => "A recording is already in progress",
        (true, "media_foundation_unavailable") => "系统媒体组件不可用",
        (false, "media_foundation_unavailable") => "System media components unavailable",
        (true, "display_configuration_changed") => "显示器配置已改变，录制失败",
        (false, "display_configuration_changed") => {
            "Recording failed: display configuration changed"
        }
        (true, _) => "录制失败",
        (false, _) => "Recording failed",
    }
}
fn commit_completed(
    app: &AppHandle,
    c: &DesktopCtx,
    r: &RecordingRequest,
    done: RecordingCompleted,
) -> Result<(), String> {
    let (seconds, bytes, side) = r.prefs.limits();
    if done.width.max(done.height) > side
        || done.width.min(done.height) == 0
        || done.duration_ms > seconds * 1000
        || std::fs::metadata(&r.staged_path)
            .map_err(|e| e.to_string())?
            .len()
            > bytes
    {
        return Err("recording_limit".into());
    }
    let now = now_epoch_secs();
    let kind = match r.prefs.format {
        RecordingFormat::Mp4 => MediaKind::Mp4,
        RecordingFormat::Gif => MediaKind::Gif,
    };
    let e = HistoryEntry {
        id: r.id.clone(),
        media_kind: kind,
        source: ItemSource::Capture,
        source_app: r.source_app.clone(),
        created_at: now,
        closed_at: Some(now),
        expires_at: policy(c).recordings.expires_at_from(now),
        width: done.width,
        height: done.height,
        duration_ms: Some(done.duration_ms),
        fps: Some(r.prefs.fps),
        has_audio: done.has_audio,
        opacity: 1.,
        ..Default::default()
    };
    c.history
        .lock()
        .unwrap()
        .commit_recording(&e, &r.staged_path, &done.thumb_png)?;
    let zh = c.prefs.lock().unwrap().language.starts_with("zh");
    match r.prefs.post_action {
        RecordingPostAction::CopyAndOpen => {
            let _ = c.platform.copy_file_to_clipboard(&entry_path(c, &r.id)?);
            open_detail(app, c, &r.id);
        }
        RecordingPostAction::OpenLibrary => open_detail(app, c, &r.id),
        RecordingPostAction::CopyFile => {
            c.platform.copy_file_to_clipboard(&entry_path(c, &r.id)?)?;
            c.platform.show_record_notice(if zh {
                "✓ 录制已保存并复制文件"
            } else {
                "✓ Recording saved & copied"
            });
        }
        RecordingPostAction::LibraryOnly => {
            c.platform.show_record_notice(if zh {
                "✓ 录制已保存到图库"
            } else {
                "✓ Recording saved to library"
            });
        }
    }
    cleanup(c, false)?;
    Ok(())
}
fn end_recording(app: &AppHandle, c: &DesktopCtx, cancel: bool) -> Result<(), String> {
    let mut manager = c.recording.lock().unwrap();
    let Some(id) = manager.session() else {
        return Ok(());
    };
    let previous = *manager;
    if !manager.transition(
        id,
        if cancel {
            RecordingState::Discarding
        } else {
            RecordingState::Finalizing
        },
    ) {
        return Ok(());
    }
    drop(manager);
    let result = if cancel {
        c.platform.cancel_recording(id)
    } else {
        c.platform.stop_recording(id)
    };
    if result.is_err() {
        *c.recording.lock().unwrap() = previous
    }
    refresh_tray(app, c);
    result
}
fn handle_native_event(app: &AppHandle, c: &DesktopCtx, event: NativeEvent) -> Result<(), String> {
    match event {
        NativeEvent::CapturePreview {
            desktop,
            rect,
            token,
            translate,
        } => preview_capture(app.clone(), desktop, rect, token, translate),
        NativeEvent::CaptureTools(mut tools) => {
            let mut p = c.prefs.lock().unwrap();
            if p.tools.remember_capture_tools && tools.remember_capture_tools {
                tools.normalize();
                p.tools = tools;
                save_prefs(&c.prefs_path, &p);
                let _ = app.emit_to("main", "sance-capture-tools", &p.tools);
            }
        }
        NativeEvent::Frozen(_) => {
            capture_access_changed(app, c, true);
        }
        NativeEvent::CaptureCommitted {
            session,
            rect,
            action,
            source_app,
            raster,
        } => {
            if !finish_capture(c, session) {
                return Ok(());
            }
            let data = ClipboardPayload::Image(raster);
            let (e, content) = create(c, data.clone(), Some(rect), source_app)?;
            if matches!(action, CaptureAction::Copy | CaptureAction::PinAndCopy) {
                let _ = c.platform.write_clipboard(&data);
            }
            if matches!(action, CaptureAction::PinAndCopy) {
                let p = PinRecord::new(e.id.clone(), rect.x, rect.y);
                if open(app, c, &e, p, content).is_err() {
                    mark_closed(c, &e.id)?;
                }
            } else {
                mark_closed(c, &e.id)?;
                match action {
                    #[cfg(windows)]
                    CaptureAction::Ocr => inspect(app, c, &e, rect, PinEvent::Ocr)?,
                    CaptureAction::Save => {
                        let platform = c.platform.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            if let PinContent::Image(r) = content
                                && let Ok(bytes) = r.to_png_bytes()
                            {
                                let _ = platform.save_png_dialog("Sance.png", &bytes);
                            }
                        });
                    }
                    _ => {}
                }
            }
            cleanup(c, false)?;
            changed(app, c);
        }
        NativeEvent::RecordingRequested {
            session,
            rect,
            display_id,
            source_app,
            format,
        } => {
            if finish_capture(c, session) {
                begin_recording(app, c, session, rect, display_id, source_app, format)?
            }
        }
        NativeEvent::TextCopied {
            session,
            text,
            source_app,
        } => {
            if *c.active_capture_session.lock().unwrap() == Some(session) {
                archive_copy(app, c, ClipboardPayload::Text(text), source_app)?
            }
        }
        NativeEvent::CaptureColorCopied { session, hex, .. } => {
            if finish_capture(c, session) {
                archive_copy(
                    app,
                    c,
                    ClipboardPayload::Color(parse_clipboard_color(&hex).ok_or("invalid_color")?),
                    None,
                )?
            }
        }
        NativeEvent::CaptureCancelled { session } => {
            finish_capture(c, session);
        }
        NativeEvent::Failed { session, code, .. } => {
            if session.is_some_and(|s| finish_capture(c, s))
                && code == "permission_denied:screen_capture"
            {
                capture_access_changed(app, c, false);
            }
        }
        NativeEvent::Pin {
            id,
            generation,
            event,
        } => pin_event(app, c, &id, generation, event)?,
        NativeEvent::PinClosed { id, generation } if generation != 0 => {
            pin_event(app, c, &id, generation, PinEvent::Close)?
        }
        _ => {}
    }
    Ok(())
}
fn save_flag(
    app: &AppHandle,
    c: &DesktopCtx,
    id: &str,
    wanted: Option<bool>,
) -> Result<(), String> {
    let policy = policy(c);
    let saved = {
        let db = c.history.lock().unwrap();
        let current = db.get_entry(id)?.ok_or("entry_not_found")?.is_saved;
        if wanted == Some(current) {
            current
        } else {
            db.toggle_saved(id, now_epoch_secs(), &policy)?
                .ok_or("entry_not_found")?
        }
    };
    if let Some(g) = generation(c, id) {
        let _ = c.platform.patch_pin(
            id,
            g,
            PinPatch {
                saved: Some(saved),
                ..Default::default()
            },
        );
    }
    changed(app, c);
    Ok(())
}
fn schedule_flush(app: &AppHandle, c: &DesktopCtx, id: &str) {
    if !c.pending.lock().unwrap().insert(id.into()) {
        return;
    }
    let app = app.clone();
    let id = id.to_owned();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        enqueue(&app, move |_, c| {
            c.pending.lock().unwrap().remove(&id);
            let p = c.pins.lock().unwrap().get(&id).cloned();
            if let Some(p) = p
                && let Ok(e) = entry(c, &id)
            {
                let _ = persist(&c.history.lock().unwrap(), &p, &e);
            }
        });
    });
}
fn pin_event(
    app: &AppHandle,
    c: &DesktopCtx,
    id: &str,
    g: u64,
    event: PinEvent,
) -> Result<(), String> {
    if g == 0 {
        if !matches!(event, PinEvent::Translate | PinEvent::RetryTranslation) {
            return Ok(());
        }
    } else if generation(c, id) != Some(g) {
        return Ok(());
    }
    if matches!(
        event,
        PinEvent::Move { .. } | PinEvent::Resize { .. } | PinEvent::Opacity(_)
    ) {
        {
            let mut pins = c.pins.lock().unwrap();
            let p = pins.get_mut(id).ok_or("pin_not_found")?;
            match event {
                PinEvent::Move { x, y } => (p.x, p.y) = (x, y),
                PinEvent::Resize { scale } => p.scale = scale,
                PinEvent::Opacity(v) => p.opacity = v,
                _ => unreachable!(),
            }
        }
        schedule_flush(app, c, id);
        return Ok(());
    }
    let mut e = entry(c, id)?;
    let pin = c.pins.lock().unwrap().get(id).cloned();
    match event {
        PinEvent::Keep(saved) => save_flag(app, c, id, Some(saved))?,
        PinEvent::ClickThrough(enabled) => {
            through(c, id, g, enabled)?;
            changed(app, c);
        }
        PinEvent::Translate
            if g > 0 && matches!(e.source, ItemSource::Capture | ItemSource::ClipboardImage) =>
        {
            let p = pin.unwrap_or_else(|| record(&PinRegistry::default(), &e));
            let (w, h) = base(&e);
            let anchor = LogicalRect {
                x: p.x,
                y: p.y,
                width: w * p.scale,
                height: h * p.scale,
            };
            toggle_pin_overlay_translation(app, c, &e, g, anchor)?;
        }
        #[cfg(windows)]
        PinEvent::Ocr
            if g > 0 && matches!(e.source, ItemSource::Capture | ItemSource::ClipboardImage) =>
        {
            let app = app.clone();
            let id = id.to_owned();
            let transform = e.transform;
            tauri::async_runtime::spawn(async move {
                let worker = app.clone();
                let id_for_ocr = id.clone();
                let result = tauri::async_runtime::spawn_blocking(move || {
                    let c = worker.state::<DesktopCtx>();
                    let image = original(&c, &id_for_ocr)?.apply_transform(transform);
                    c.platform.recognize(&image, &[])
                })
                .await
                .map_err(|_| "ocr_failed".to_owned())
                .and_then(|r| r);
                let c = app.state::<DesktopCtx>();
                if generation(&c, &id) != Some(g) {
                    return;
                }
                match result {
                    Ok(res) => {
                        if let Ok(key) = serde_json::to_string(&transform) {
                            let db = c.history.lock().unwrap();
                            if db
                                .get_entry(&id)
                                .ok()
                                .flatten()
                                .is_some_and(|cur| cur.transform == transform)
                            {
                                let _ = db.update_ocr(&id, &res.text, &res.qr_payloads, &key);
                            }
                        }
                        emit_library_changed(&app, &c);
                        let _ = c.platform.set_pin_reader(&id, g, Some(res));
                    }
                    Err(_) => {
                        let _ = c.platform.set_pin_reader(&id, g, None);
                        let zh = c.prefs.lock().unwrap().language.starts_with("zh");
                        c.platform.show_record_notice(if zh {
                            "识别失败"
                        } else {
                            "Recognition failed"
                        });
                    }
                }
            });
        }
        #[cfg(windows)]
        PinEvent::Ocr | PinEvent::Translate | PinEvent::RetryTranslation => {
            let p = pin.unwrap_or_else(|| record(&PinRegistry::default(), &e));
            let (w, h) = base(&e);
            inspect(
                app,
                c,
                &e,
                LogicalRect {
                    x: p.x,
                    y: p.y,
                    width: w * p.scale,
                    height: h * p.scale,
                },
                event,
            )?;
        }
        PinEvent::Copy => copy(c, id)?,
        PinEvent::SaveAs => {
            let app = app.clone();
            let id = id.to_owned();
            tauri::async_runtime::spawn(save_entry_as(app, id));
        }
        PinEvent::Transform(t) => {
            e.transform = t;
            let r = original(c, id)?.apply_transform(t);
            c.pin_overlays.lock().unwrap().remove(id);
            c.platform.update_pin_image(id, g, &r, base(&e))?;
            c.pins.lock().unwrap().update_transform(id, t);
            c.history.lock().unwrap().update_transform(id, t)?;
            #[cfg(windows)]
            dismiss(c, id);
            changed(app, c);
        }
        PinEvent::Close => {
            let p = pin.ok_or("pin_not_found")?;
            persist(&c.history.lock().unwrap(), &p, &e)?;
            mark_closed(c, id)?;
            c.pins.lock().unwrap().close(id);
            c.pin_generations.lock().unwrap().remove(id);
            c.pin_overlays.lock().unwrap().remove(id);
            let _ = c.platform.close_pin(id, g);
            #[cfg(windows)]
            dismiss(c, id);
            cleanup(c, false)?;
            changed(app, c);
        }
        _ => {}
    }
    Ok(())
}
async fn translate_blocks(
    c: &DesktopCtx,
    image: &Raster,
    ocr_res: &crate::platform::OcrResult,
) -> Result<Option<(Vec<OverlayBlock>, Translation)>, String> {
    if ocr_res.blocks.is_empty() || ocr_res.text.trim().is_empty() {
        return Ok(None);
    }
    let (cfg, lang) = {
        let p = c.prefs.lock().unwrap();
        (p.translate.clone(), p.language.clone())
    };
    let (source_lang, target_lang) =
        detect_source_and_target(&ocr_res.text, &cfg.target_lang, &lang);
    let merged = merge_paragraphs(&ocr_res.blocks);
    let translatable: Vec<_> = merged
        .into_iter()
        .filter(|b| should_translate_block(&b.text, &target_lang))
        .collect();
    if translatable.is_empty() {
        return Ok(None);
    }
    let key = if cfg.has_custom_key && cfg.custom_kind != CustomTranslateKind::None {
        c.platform.read_secret(SECRET_KEY_ACCOUNT)?
    } else {
        None
    };

    let single_lines: Vec<String> = translatable
        .iter()
        .map(|b| b.text.replace(['\r', '\n'], " "))
        .collect();
    let batch_req = TranslateRequest {
        text: single_lines.join("\n"),
        source_lang: Some(source_lang.clone()),
        target_lang: target_lang.clone(),
    };
    let batch_res = c
        .translator
        .translate(&cfg, &batch_req, key.as_deref(), &[])
        .await?;
    let provider = batch_res.provider.clone();
    let split: Vec<String> = batch_res
        .text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();

    let translated_lines = if split.len() == translatable.len() {
        split
    } else {
        let mut per_block = Vec::with_capacity(translatable.len());
        for line in &single_lines {
            let req = TranslateRequest {
                text: line.clone(),
                source_lang: Some(source_lang.clone()),
                target_lang: target_lang.clone(),
            };
            let res = c
                .translator
                .translate(&cfg, &req, key.as_deref(), &[])
                .await?;
            per_block.push(res.text.trim().to_owned());
        }
        per_block
    };

    let overlay_blocks: Vec<OverlayBlock> = translatable
        .into_iter()
        .zip(translated_lines)
        .map(|(block, translated_text)| {
            let (bg, fg) = sample_block_colors(image, &block);
            OverlayBlock {
                x: block.x,
                y: block.y,
                width: block.width,
                height: block.height,
                line_height: block.line_height,
                bg,
                fg,
                original_text: block.text,
                translated_text,
            }
        })
        .collect();

    let combined_translated = overlay_blocks
        .iter()
        .map(|b| b.translated_text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let translation = Translation {
        input_hash: translation_input_hash(&ocr_res.text),
        target_lang,
        profile: config_profile_hash(&cfg),
        provider,
        translated_text: combined_translated,
        created_at: now_epoch_secs(),
    };

    Ok(Some((overlay_blocks, translation)))
}

fn preview_capture(
    app: AppHandle,
    desktop: Arc<FrozenDesktop>,
    rect: LogicalRect,
    token: u64,
    translate: bool,
) {
    let session = desktop.session;
    tauri::async_runtime::spawn(async move {
        let worker = app.clone();
        let c = app.state::<DesktopCtx>();
        let result = tauri::async_runtime::spawn_blocking(move || {
            let image = desktop.crop_logical_rect(rect)?;
            let ocr = worker
                .state::<DesktopCtx>()
                .platform
                .recognize(&image, &[])
                .ok()?;
            Some((image, ocr))
        })
        .await
        .ok()
        .flatten();
        if *c.active_capture_session.lock().unwrap() != Some(session) {
            return;
        }
        let payload = match result {
            Some((image, ocr)) if translate => translate_blocks(&c, &image, &ocr)
                .await
                .ok()
                .flatten()
                .map(|(blocks, _)| serde_json::json!({"translations":blocks})),
            Some((_, ocr)) => Some(serde_json::json!(ocr)),
            None => None,
        };
        c.platform.capture_overlay(
            session,
            token,
            payload.unwrap_or_else(|| serde_json::json!({})),
        );
    });
}

fn toggle_pin_overlay_translation(
    app: &AppHandle,
    c: &DesktopCtx,
    e: &HistoryEntry,
    g: u64,
    _anchor: LogicalRect,
) -> Result<(), String> {
    let id = e.id.clone();
    let request = c.next_session.fetch_add(1, Ordering::Relaxed);
    let transform = e.transform;
    let transform_key = serde_json::to_string(&transform).map_err(|err| err.to_string())?;
    {
        let mut overlays = c.pin_overlays.lock().unwrap();
        if let Some(state) = overlays.get_mut(&id)
            && state.transform_key == transform_key
        {
            if state.loading {
                overlays.remove(&id);
                drop(overlays);
                let _ = c.platform.set_pin_overlay(&id, g, false, false, None);
                return Ok(());
            }
            if !state.blocks.is_empty() {
                state.active = !state.active;
                let active = state.active;
                drop(overlays);
                let _ = c.platform.set_pin_overlay(&id, g, active, false, None);
                return Ok(());
            }
        }
        overlays.insert(
            id.clone(),
            PinOverlayState {
                request,
                transform_key: transform_key.clone(),
                active: false,
                loading: true,
                blocks: Vec::new(),
            },
        );
    }
    let _ = c.platform.set_pin_overlay(&id, g, false, true, None);

    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let outcome: Result<Option<Vec<OverlayBlock>>, String> = async {
            let worker = app_handle.clone();
            let id_for_ocr = id.clone();
            let (image, ocr_res) = tauri::async_runtime::spawn_blocking(move || {
                let c = worker.state::<DesktopCtx>();
                let image = original(&c, &id_for_ocr)?.apply_transform(transform);
                let res = c.platform.recognize(&image, &[])?;
                Ok::<_, String>((image, res))
            })
            .await
            .map_err(|_| "ocr_failed")??;

            let c = app_handle.state::<DesktopCtx>();
            {
                let db = c.history.lock().unwrap();
                if db
                    .get_entry(&id)?
                    .is_some_and(|cur| cur.transform == transform)
                {
                    let _ = db.update_ocr(&id, &ocr_res.text, &ocr_res.qr_payloads, &transform_key);
                }
            }
            emit_library_changed(&app_handle, &c);

            let Some((overlay_blocks, translation)) =
                translate_blocks(&c, &image, &ocr_res).await?
            else {
                return Ok(None);
            };
            {
                let db = c.history.lock().unwrap();
                if db
                    .get_entry(&id)?
                    .is_some_and(|cur| cur.transform == transform)
                {
                    let _ = db.save_translation(&id, &translation);
                }
            }
            emit_library_changed(&app_handle, &c);
            Ok(Some(overlay_blocks))
        }
        .await;

        let c = app_handle.state::<DesktopCtx>();
        if generation(&c, &id) != Some(g) {
            return;
        }
        let mut overlays = c.pin_overlays.lock().unwrap();
        let Some(state) = overlays
            .get_mut(&id)
            .filter(|state| state.request == request)
        else {
            return;
        };
        match outcome {
            Ok(Some(blocks)) => {
                state.active = true;
                state.loading = false;
                state.blocks = blocks.clone();
                drop(overlays);
                let _ = c
                    .platform
                    .set_pin_overlay(&id, g, true, false, Some(&blocks));
            }
            Ok(None) | Err(_) => {
                overlays.remove(&id);
                drop(overlays);
                let _ = c.platform.set_pin_overlay(&id, g, false, false, Some(&[]));
                #[cfg(target_os = "windows")]
                if let Ok(latest) = entry(&c, &id) {
                    let _ = inspect(&app_handle, &c, &latest, _anchor, PinEvent::Translate);
                }
            }
        }
    });
    Ok(())
}

#[cfg(windows)]
fn dismiss(c: &DesktopCtx, id: &str) {
    let closed = c.inspector.lock().unwrap().take_if(|(key, _)| key == id);
    if closed.is_some() {
        let _ = c.platform.close_inspector();
    }
}
fn text_for(e: &HistoryEntry) -> Option<String> {
    if e.source == ItemSource::ClipboardText {
        e.payload.clone()
    } else {
        e.ocr_text.clone()
    }
}
async fn ocr(app: &AppHandle, id: &str) -> Result<HistoryEntry, String> {
    let c = app.state::<DesktopCtx>();
    let e = entry(&c, id)?;
    let key = serde_json::to_string(&e.transform).map_err(|e| e.to_string())?;
    if e.source == ItemSource::ClipboardText
        || (e.ocr_transform_key.as_ref() == Some(&key) && e.ocr_text.is_some())
    {
        return Ok(e);
    }
    let worker = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let c = worker.state::<DesktopCtx>();
        let image = original(&c, &e.id)?.apply_transform(e.transform);
        c.platform.recognize(&image, &[])
    })
    .await
    .map_err(|_| "ocr_failed")??;
    {
        let db = c.history.lock().unwrap();
        if db
            .get_entry(id)?
            .is_none_or(|current| current.transform != e.transform)
        {
            return Err("stale_entry".into());
        }
        db.update_ocr(id, &result.text, &result.qr_payloads, &key)?;
    }
    emit_library_changed(app, &c);
    entry(&c, id)
}
async fn translate(app: &AppHandle, id: &str, exclude: Option<String>) -> Result<(), String> {
    let e = ocr(app, id).await?;
    let text = text_for(&e)
        .filter(|s| !s.trim().is_empty())
        .ok_or("no_text")?;
    let c = app.state::<DesktopCtx>();
    let (cfg, lang) = {
        let p = c.prefs.lock().unwrap();
        (p.translate.clone(), p.language.clone())
    };
    let (source, target_lang) = detect_source_and_target(&text, &cfg.target_lang, &lang);
    let input_hash = translation_input_hash(&text);
    let profile = config_profile_hash(&cfg);
    let cached = if exclude.is_none() {
        c.history
            .lock()
            .unwrap()
            .get_cached_translation(id, &input_hash, &target_lang, &profile)?
    } else {
        None
    };
    let mut translation = if let Some(t) = cached {
        t
    } else {
        let key = if cfg.has_custom_key && cfg.custom_kind != CustomTranslateKind::None {
            c.platform.read_secret(SECRET_KEY_ACCOUNT)?
        } else {
            None
        };
        let req = TranslateRequest {
            text: text.clone(),
            source_lang: Some(source),
            target_lang: target_lang.clone(),
        };
        let result = c
            .translator
            .translate(&cfg, &req, key.as_deref(), exclude.as_slice())
            .await?;
        Translation {
            input_hash,
            target_lang,
            profile,
            provider: result.provider,
            translated_text: result.text,
            created_at: 0,
        }
    };
    translation.created_at = now_epoch_secs();
    {
        let db = c.history.lock().unwrap();
        let current = db.get_entry(id)?.ok_or("entry_not_found")?;
        if current.transform != e.transform || text_for(&current).as_ref() != Some(&text) {
            return Err("stale_entry".into());
        }
        db.save_translation(id, &translation)?;
    }
    emit_library_changed(app, &c);
    Ok(())
}
#[cfg(windows)]
fn inspect(
    app: &AppHandle,
    c: &DesktopCtx,
    e: &HistoryEntry,
    anchor: LogicalRect,
    event: PinEvent,
) -> Result<(), String> {
    let token = c.next_session.fetch_add(1, Ordering::Relaxed);
    let id = e.id.clone();
    *c.inspector.lock().unwrap() = Some((id.clone(), token));
    let translate_requested = !matches!(event, PinEvent::Ocr);
    let exclude = if matches!(event, PinEvent::RetryTranslation) {
        e.translate_provider.clone()
    } else {
        None
    };
    let dispatcher = app.clone();
    let callback: EventSink = Arc::new(move |event| {
        if let NativeEvent::Pin {
            id,
            generation: 0,
            event,
        } = event
        {
            enqueue(&dispatcher, move |app, c| {
                if c.inspector.lock().unwrap().as_ref() != Some(&(id.clone(), token)) {
                    return;
                }
                if matches!(event, PinEvent::Close) {
                    *c.inspector.lock().unwrap() = None;
                } else {
                    let _ = pin_event(app, c, &id, 0, event);
                }
            });
        }
    });
    let mut payload = InspectorPayload {
        entry_id: id.clone(),
        anchor,
        ocr_text: text_for(e),
        qr_payloads: e.qr_payloads.clone(),
        translated_text: e.translated_text.clone(),
        translate_provider: e.translate_provider.clone(),
        translate_error: None,
        loading_ocr: !translate_requested || text_for(e).is_none(),
        loading_translate: translate_requested,
        language: c.prefs.lock().unwrap().language.clone(),
    };
    c.platform
        .show_inspector(payload.clone(), callback.clone())?;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = if translate_requested {
            translate(&app, &id, exclude).await
        } else {
            ocr(&app, &id).await.map(drop)
        };
        enqueue(&app, move |_, c| {
            if c.inspector.lock().unwrap().as_ref() != Some(&(id.clone(), token)) {
                return;
            }
            let Ok(e) = entry(c, &id) else { return };
            payload.loading_ocr = false;
            payload.loading_translate = false;
            payload.ocr_text = text_for(&e);
            payload.qr_payloads = e.qr_payloads;
            payload.translated_text = e.translated_text;
            payload.translate_provider = e.translate_provider;
            if result.is_err() {
                payload.translate_error = Some(
                    match (payload.language.starts_with("zh"), translate_requested) {
                        (true, true) => "翻译暂不可用",
                        (false, true) => "Translation unavailable",
                        (true, false) => "识别失败",
                        (false, false) => "Recognition failed",
                    }
                    .into(),
                );
            }
            let _ = c.platform.show_inspector(payload, callback);
        });
    });
    Ok(())
}

#[tauri::command]
pub async fn set_retention_pools(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    policy: RetentionPolicy,
) -> Result<AppSnapshot, String> {
    {
        let mut p = ctx.prefs.lock().unwrap();
        p.retention_days = policy.images.days;
        p.image_max_items = policy.images.max_items;
        p.max_mb = policy.images.max_bytes.div_ceil(1024 * 1024);
        p.recording_retention_days = policy.recordings.days;
        p.recording_max_items = policy.recordings.max_items;
        p.recording_max_mb = policy.recordings.max_bytes.div_ceil(1024 * 1024);
        normalize_storage(&mut p);
        save_prefs(&ctx.prefs_path, &p);
    }
    submit(&app, |a, c| {
        cleanup(c, false)?;
        changed(a, c);
        Ok(())
    })
    .await?;
    make_snapshot(&app, &ctx).await
}
#[tauri::command]
pub async fn set_recording_prefs(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    prefs: RecordingPrefs,
) -> Result<AppSnapshot, String> {
    {
        let mut p = ctx.prefs.lock().unwrap();
        p.recording = prefs;
        normalize_storage(&mut p);
        save_prefs(&ctx.prefs_path, &p);
    }
    make_snapshot(&app, &ctx).await
}
#[tauri::command]
pub async fn stop_recording(app: AppHandle) -> Result<(), String> {
    submit(&app, |a, c| end_recording(a, c, false)).await
}
#[tauri::command]
pub async fn cancel_recording(app: AppHandle) -> Result<(), String> {
    submit(&app, |a, c| end_recording(a, c, true)).await
}
fn entry_path(c: &DesktopCtx, id: &str) -> Result<PathBuf, String> {
    let db = c.history.lock().unwrap();
    let ext = db.media_extension(id)?.ok_or("entry_not_found")?;
    media::path(&db, "originals", id, &ext).ok_or_else(|| "file_not_found".into())
}
#[tauri::command]
pub async fn open_library_dir(app: AppHandle) -> Result<(), String> {
    submit(&app, |_, c| {
        let root = c
            .history
            .lock()
            .unwrap()
            .root()
            .ok_or("missing_library")?
            .to_owned();
        c.platform.reveal_in_file_manager(&root)
    })
    .await
}
#[tauri::command]
pub async fn copy_entry_file(app: AppHandle, id: String) -> Result<(), String> {
    submit(&app, move |_, c| {
        c.platform.copy_file_to_clipboard(&entry_path(c, &id)?)
    })
    .await
}
#[tauri::command]
pub async fn reveal_entry_file(app: AppHandle, id: String) -> Result<(), String> {
    submit(&app, move |_, c| {
        c.platform.reveal_in_file_manager(&entry_path(c, &id)?)
    })
    .await
}

#[tauri::command]
pub async fn convert_entry_to_gif(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    id: String,
) -> Result<LibraryEntryView, String> {
    let mp4_path = entry_path(&ctx, &id)?;
    let (source_app, new_id, staged_path) = {
        let db = ctx.history.lock().unwrap_or_else(|e| e.into_inner());
        let entry = db.get_entry(&id)?.ok_or("entry_not_found")?;
        if entry.media_kind != MediaKind::Mp4 {
            return Err("not_mp4".into());
        }
        let new_id = new_entry_id();
        let staged = db.staging_path(&new_id, "gif")?;
        (entry.source_app, new_id, staged)
    };
    struct ExportGuard<'a> {
        exports: &'a Mutex<HashMap<String, usize>>,
        id: String,
    }
    impl Drop for ExportGuard<'_> {
        fn drop(&mut self) {
            let mut exports = self.exports.lock().unwrap();
            if let Some(count) = exports.get_mut(&self.id) {
                *count -= 1;
                if *count == 0 {
                    exports.remove(&self.id);
                }
            }
        }
    }
    *ctx.exports.lock().unwrap().entry(id.clone()).or_default() += 1;
    let _export_guard = ExportGuard {
        exports: &ctx.exports,
        id: id.clone(),
    };
    let platform = ctx.platform.clone();
    let rec_prefs = ctx
        .prefs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .recording;
    let (max_secs, max_bytes, _) = RecordingFormat::Gif.limits();
    let max_side = rec_prefs.quality.max_side(RecordingFormat::Gif);
    let fps = rec_prefs.gif_fps();
    let dst = staged_path.clone();
    let converted = tauri::async_runtime::spawn_blocking(move || {
        platform.convert_mp4_to_gif(&mp4_path, &dst, max_side, fps, max_secs, max_bytes)
    })
    .await
    .map_err(|_| "gif_convert_failed".to_owned())
    .and_then(|res| res);
    let completed = match converted {
        Ok(ok) => ok,
        Err(err) => {
            let _ = std::fs::remove_file(&staged_path);
            return Err(err);
        }
    };

    let now = now_epoch_secs();
    let file_size = std::fs::metadata(&staged_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let policy = policy(&ctx);
    let entry = HistoryEntry {
        media_kind: MediaKind::Gif,
        duration_ms: Some(completed.duration_ms),
        fps: Some(fps),
        has_audio: false,
        id: new_id.clone(),
        created_at: now,
        closed_at: Some(now),
        expires_at: policy.recordings.expires_at_from(now),
        is_saved: false,
        source: ItemSource::Capture,
        source_app,
        file_size,
        width: completed.width,
        height: completed.height,
        opacity: 1.,
        ..Default::default()
    };
    let commit = {
        let db = ctx.history.lock().unwrap_or_else(|e| e.into_inner());
        db.commit_recording(&entry, &staged_path, &completed.thumb_png)
    };
    if let Err(err) = commit {
        let _ = std::fs::remove_file(&staged_path);
        return Err(err);
    }
    let _ = cleanup(&ctx, false);
    changed(&app, &ctx);
    let entry = ctx
        .history
        .lock()
        .unwrap()
        .get_entry(&new_id)?
        .ok_or("entry_not_found")?;
    Ok(LibraryEntryView {
        entry,
        is_pinned: false,
    })
}
#[tauri::command]
pub fn take_pending_detail(ctx: State<'_, DesktopCtx>) -> Option<String> {
    ctx.pending_detail.lock().unwrap().take()
}
#[tauri::command]
pub async fn set_protected_entry(
    app: AppHandle,
    id: String,
    protected: bool,
) -> Result<(), String> {
    submit(&app, move |_, c| {
        if protected {
            entry(c, &id)?;
            c.protected.lock().unwrap().insert(id);
        } else {
            c.protected.lock().unwrap().remove(&id);
        }
        Ok(())
    })
    .await
}
#[tauri::command]
pub async fn trigger_capture(app: AppHandle) -> Result<(), String> {
    submit(&app, |a, c| shortcut(a, c, ShortcutAction::Capture)).await
}
#[tauri::command]
pub async fn pin_entry(app: AppHandle, id: String) -> Result<LibrarySnapshot, String> {
    submit(&app, move |a, c| {
        pin_existing(a, c, &id)?;
        library_snapshot(c, LibraryFilter::All, "", None)
    })
    .await
}
#[tauri::command]
pub async fn toggle_saved(app: AppHandle, id: String) -> Result<LibrarySnapshot, String> {
    submit(&app, move |a, c| {
        save_flag(a, c, &id, None)?;
        library_snapshot(c, LibraryFilter::All, "", None)
    })
    .await
}
#[tauri::command]
pub async fn delete_entry(app: AppHandle, id: String) -> Result<LibrarySnapshot, String> {
    submit(&app, move |a, c| {
        if let Some(g) = generation(c, &id) {
            c.platform.close_pin(&id, g)?;
        }
        c.history.lock().unwrap().delete_entry(&id)?;
        c.pin_generations.lock().unwrap().remove(&id);
        c.pins.lock().unwrap().forget(&id);
        #[cfg(windows)]
        dismiss(c, &id);
        changed(a, c);
        library_snapshot(c, LibraryFilter::All, "", None)
    })
    .await
}
#[tauri::command]
pub async fn clear_unpinned_unsaved(app: AppHandle) -> Result<usize, String> {
    submit(&app, |a, c| {
        let n = cleanup(c, true)?;
        changed(a, c);
        Ok(n)
    })
    .await
}
#[tauri::command]
pub async fn restore_all_interactive(app: AppHandle) -> Result<usize, String> {
    submit(&app, |a, c| Ok(restore_interactive(a, c))).await
}
#[tauri::command]
pub async fn copy_entry_image(app: AppHandle, id: String) -> Result<(), String> {
    submit(&app, move |_, c| copy(c, &id)).await
}
#[tauri::command]
pub async fn save_entry_as(app: AppHandle, id: String) -> Result<bool, String> {
    submit(&app, move |a, c| {
        entry(c, &id)?;
        *c.exports.lock().unwrap().entry(id.clone()).or_default() += 1;
        let handle = a.clone();
        Ok(tauri::async_runtime::spawn_blocking(move || {
            let ctx = handle.state::<DesktopCtx>();
            let result = save_as(&ctx, &id);
            let mut exports = ctx.exports.lock().unwrap();
            if let Some(count) = exports.get_mut(&id) {
                *count -= 1;
                if *count == 0 {
                    exports.remove(&id);
                }
            }
            result
        }))
    })
    .await?
    .await
    .map_err(|_| "save_failed")?
}
#[tauri::command]
pub async fn run_entry_ocr(app: AppHandle, id: String) -> Result<LibraryEntryView, String> {
    ocr(&app, &id).await?;
    view(&app.state::<DesktopCtx>(), &id)
}
#[tauri::command]
pub async fn translate_entry(
    app: AppHandle,
    id: String,
    exclude_provider: Option<String>,
) -> Result<LibraryEntryView, String> {
    translate(&app, &id, exclude_provider).await?;
    view(&app.state::<DesktopCtx>(), &id)
}
#[tauri::command]
pub async fn check_permissions(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
) -> Result<AppSnapshot, String> {
    make_snapshot(&app, &ctx).await
}

#[tauri::command]
pub async fn authorize_permission(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    permission: String,
) -> Result<AppSnapshot, String> {
    let platform = ctx.platform.clone();
    let request = match permission.as_str() {
        "screen_capture" => NativePlatform::request_screen_capture,
        "accessibility" => NativePlatform::request_accessibility,
        _ => return Err("invalid_permission".into()),
    };
    tauri::async_runtime::spawn_blocking(move || request(&platform))
        .await
        .map_err(|_| "permission_request_failed")??;
    check_permissions(app, ctx).await
}

#[tauri::command]
pub fn relaunch_app(app: AppHandle, ctx: State<'_, DesktopCtx>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let pid = std::process::id();
    #[cfg(target_os = "macos")]
    {
        let bundle = exe
            .parent()
            .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("MacOS"))
            .and_then(|p| p.parent())
            .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("Contents"))
            .and_then(|p| p.parent())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app"));
        if let Some(app_path) = bundle {
            std::process::Command::new("/bin/sh")
                .args([
                    "-c",
                    "while kill -0 \"$1\" 2>/dev/null; do sleep 0.1; done; open -n \"$2\"",
                    "_",
                    &pid.to_string(),
                ])
                .arg(app_path)
                .spawn()
                .map_err(|e| e.to_string())?;
        } else {
            std::process::Command::new("/bin/sh")
                .args([
                    "-c",
                    "while kill -0 \"$1\" 2>/dev/null; do sleep 0.1; done; \"$2\" &",
                    "_",
                    &pid.to_string(),
                ])
                .arg(&exe)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        ctx.shell.request_quit(&app);
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = (ctx, exe, pid);
        app.restart();
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (app, ctx, exe, pid);
        Err("unsupported".to_owned())
    }
}
#[tauri::command]
pub async fn open_system_settings(ctx: State<'_, DesktopCtx>, pane: String) -> Result<(), String> {
    if !matches!(pane.as_str(), "screen_capture" | "accessibility") {
        return Err("invalid_pane".into());
    }
    ctx.platform.open_system_settings(&pane)
}
#[tauri::command]
pub async fn set_translate_api_key(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    api_key: String,
) -> Result<AppSnapshot, String> {
    let key = api_key.trim();
    ctx.platform
        .write_secret(SECRET_KEY_ACCOUNT, (!key.is_empty()).then_some(key))?;
    {
        let mut prefs = ctx.prefs.lock().unwrap();
        prefs.translate.has_custom_key = !key.is_empty();
        save_prefs(&ctx.prefs_path, &prefs);
    }
    make_snapshot(&app, &ctx).await
}
fn endpoint(raw: &str) -> Result<String, String> {
    if raw.trim().is_empty() {
        Ok(String::new())
    } else {
        validate_endpoint(raw)
    }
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
    make_snapshot(&app, &ctx).await
}

#[tauri::command]
pub async fn set_capture_prefs(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    remember_tools: bool,
    redact_style: u8,
    redact_brush: bool,
    redact_strength: f64,
    annotation_size: u8,
) -> Result<AppSnapshot, String> {
    {
        let mut p = ctx.prefs.lock().unwrap();
        p.tools = CaptureTools {
            remember_capture_tools: remember_tools,
            default_redact_style: redact_style,
            default_redact_brush: redact_brush,
            default_redact_strength: redact_strength,
            default_annotation_size: annotation_size,
            default_annotation_color: p.tools.default_annotation_color,
        };
        p.tools.normalize();
        save_prefs(&ctx.prefs_path, &p);
    }
    make_snapshot(&app, &ctx).await
}

#[tauri::command]
pub async fn reset_all_settings(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
) -> Result<AppSnapshot, String> {
    let mut p = StoredPrefs::default();
    #[cfg(windows)]
    {
        p.library_dir = ctx.prefs.lock().unwrap().library_dir.clone();
    }
    if ctx.autostart_allowed {
        apply_login_os(false)?;
    } else {
        p.login = ctx.prefs.lock().unwrap().login;
    }
    if ctx.prefs.lock().unwrap().translate.has_custom_key {
        ctx.platform.write_secret(SECRET_KEY_ACCOUNT, None)?;
    }
    let (show, quit, tip) = localized_tray_labels(&p.language);
    let tray_icon = crate::tray_icon::render().map_err(|e| e.to_string())?;
    ctx.shell
        .setup_tray(&app, tray_icon, p.tray, Some(show), Some(quit))
        .map_err(|e| e.to_string())?;
    ctx.shell.update_tray_labels(&app, show, quit, Some(tip));
    ctx.shell
        .set_compact_header(&app, true)
        .map_err(|e| e.to_string())?;
    ctx.shell
        .reset_window_size(&app)
        .map_err(|e| e.to_string())?;
    let actions = [
        ShortcutAction::Capture,
        ShortcutAction::Pin,
        ShortcutAction::Restore,
    ];
    for action in actions {
        runtime_for(&ctx, action).begin_recording(&app);
    }
    for action in actions {
        let runtime = runtime_for(&ctx, action);
        let status = runtime
            .restore_default(&app)
            .unwrap_or_else(|_| runtime.status());
        update_pref_key(&mut p, action, status.active);
    }
    {
        let mut guard = ctx.prefs.lock().unwrap();
        *guard = p;
        save_prefs(&ctx.prefs_path, &guard);
    }
    #[cfg(windows)]
    ctx.platform
        .set_language(&ctx.prefs.lock().unwrap().language);
    ctx.platform.set_pin_theme(&default_capture_frame_color());
    refresh_tray(&app, &ctx);
    make_snapshot(&app, &ctx).await
}

#[tauri::command]
pub async fn set_capture_frame_color(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    color: String,
) -> Result<AppSnapshot, String> {
    let normalized = normalize_frame_color(&color)?;
    {
        let mut guard = ctx.prefs.lock().unwrap_or_else(|e| e.into_inner());
        guard.capture_frame_color = normalized.clone();
        guard.tools.default_annotation_color = 0;
        guard.tools.normalize();
        save_prefs(&ctx.prefs_path, &guard);
    }
    ctx.platform.set_pin_theme(&normalized);
    make_snapshot(&app, &ctx).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn set_translate_config(
    app: AppHandle,
    ctx: State<'_, DesktopCtx>,
    free_chain_enabled: bool,
    custom_kind: CustomTranslateKind,
    custom_endpoint: String,
    libre_endpoint: String,
    target_lang: String,
    priority: Option<TranslatePriority>,
    custom_model: Option<String>,
) -> Result<AppSnapshot, String> {
    let custom = endpoint(&custom_endpoint)?;
    let libre = endpoint(&libre_endpoint)?;
    {
        let mut guard = ctx.prefs.lock().unwrap();
        guard.translate.free_chain_enabled = free_chain_enabled;
        guard.translate.custom_kind = custom_kind;
        guard.translate.custom_endpoint = custom;
        guard.translate.libre_endpoint = libre;
        guard.translate.target_lang = target_lang.trim().into();
        if let Some(p) = priority {
            guard.translate.priority = p;
        }
        if let Some(model) = custom_model {
            guard.translate.custom_model = model.trim().into();
        }
        save_prefs(&ctx.prefs_path, &guard);
    }
    make_snapshot(&app, &ctx).await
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::history::tests::sample;

    #[test]
    fn legacy_storage_defaults_and_normalization() {
        let mut p: StoredPrefs =
            serde_json::from_str(r#"{"retention_days":null,"max_mb":600}"#).unwrap();
        assert_eq!(p.image_max_items, Some(DEFAULT_MAX_ITEMS));
        assert_eq!(p.recording, RecordingPrefs::default());
        assert_eq!(
            retention_policy_from(&p).recordings,
            RetentionPolicy::default().recordings
        );
        p.recording.format = RecordingFormat::Gif;
        p.recording.fps = 60;
        p.recording_max_items = Some(0);
        normalize_storage(&mut p);
        assert_eq!(p.retention_days, None);
        assert_eq!(p.max_mb, 600);
        assert_eq!(p.recording.fps, GIF_FPS);
        assert_eq!(p.recording_max_items, None);
    }
    #[test]
    fn migrate_v1_defaults_and_clear_stuck_color() {
        let mut old: StoredPrefs = serde_json::from_str(
            r#"{"image_max_items":500,"max_mb":500,"recording_max_items":50,"recording_max_mb":1024,"default_annotation_color":5}"#,
        )
        .unwrap();
        old.settings_version = 0;
        assert!(migrate_prefs(&mut old));
        assert_eq!(old.settings_version, CURRENT_SETTINGS_VERSION);
        assert_eq!(old.tools.default_annotation_color, 0);
        assert_eq!(old.image_max_items, Some(200));
        assert_eq!(old.max_mb, 200);
        assert_eq!(old.recording_max_items, Some(20));
        assert_eq!(old.recording_max_mb, 500);
        assert!(!migrate_prefs(&mut old));

        // Explicit custom values in v1 are preserved, while stuck dark annotation color is cleared.
        let mut custom: StoredPrefs = serde_json::from_str(
            r#"{"image_max_items":1000,"max_mb":1024,"recording_max_items":50,"recording_max_mb":2048,"default_annotation_color":5}"#,
        )
        .unwrap();
        custom.settings_version = 0;
        assert!(migrate_prefs(&mut custom));
        assert_eq!(custom.tools.default_annotation_color, 0);
        assert_eq!(custom.image_max_items, Some(1000));
        assert_eq!(custom.max_mb, 1024);
        assert_eq!(custom.recording_max_items, Some(50));
        assert_eq!(custom.recording_max_mb, 2048);
    }
    #[test]
    fn capture_defaults_round_trip_without_changing_legacy_settings() {
        let mut prefs: StoredPrefs =
            serde_json::from_str(r##"{"tray":false,"capture_frame_color":"#123456"}"##).unwrap();
        assert!(
            !prefs.tray && prefs.tools.remember_capture_tools && !prefs.tools.default_redact_brush
        );
        assert_eq!(prefs.tools.default_redact_strength, 0.32);
        assert_eq!(prefs.tools.default_annotation_size, 1);
        prefs.tools.default_redact_strength = 0.03;
        prefs.tools.default_annotation_color = 9;
        prefs.tools.normalize();
        let saved = serde_json::to_value(prefs).unwrap();
        assert_eq!(saved["capture_frame_color"], "#123456");
        assert_eq!(saved["default_redact_strength"], 0.05);
        assert_eq!(saved["default_annotation_color"], 0);
        assert!(saved.get("tools").is_none());
    }
    #[test]
    fn tray_template_is_centered_and_legible_at_18pt() {
        let icon = image::load_from_memory(include_bytes!("../icons/tray-template.png"))
            .unwrap()
            .into_rgba8();
        assert_eq!(icon.dimensions(), (36, 36));
        let mut bounds = (36, 36, 0, 0);
        for (x, y, pixel) in icon.enumerate_pixels() {
            if pixel[3] >= 128 {
                bounds.0 = bounds.0.min(x);
                bounds.1 = bounds.1.min(y);
                bounds.2 = bounds.2.max(x);
                bounds.3 = bounds.3.max(y);
            }
        }
        assert_eq!(bounds, (4, 5, 31, 30));
        assert!(icon.get_pixel(7, 8)[3] >= 170);
        assert_eq!(icon.get_pixel(18, 18)[3], 0);
        assert_eq!(icon.get_pixel(28, 27)[3], 255);
    }

    #[test]
    fn tray_is_localized_and_never_previews_text() {
        assert!(tray_entries("en", &[], 0).is_empty());
        let mut image = sample("image", 1, 10);
        image.ocr_text = Some("sensitive OCR".into());
        let mut text = sample("text", 1, 10);
        text.source = ItemSource::ClipboardText;
        text.payload = Some("private clipboard".into());
        let mut color = sample("color", 1, 10);
        color.source = ItemSource::ClipboardColor;
        color.payload = Some("#1F2937".into());
        let mut recent = vec![image.clone(), text, color];
        recent.extend(vec![image; 8]);
        for (lang, title, plain) in [
            ("zh-CN", "最近项目", "纯文本"),
            ("en", "Recent", "Plain text"),
        ] {
            let extras = tray_entries(lang, &recent, 0);
            let [TrayEntry::Submenu { id, label, items }] = extras.as_slice() else {
                panic!()
            };
            assert_eq!(id, "sance:recent");
            assert_eq!(label, title);
            assert_eq!(items.len(), 8);
            for (item, expected) in items.iter().zip(["Safari · 800×600", plain, "#1F2937"]) {
                assert!(matches!(item,TrayEntry::Item{label,enabled:true,..} if label==expected));
            }
            let debug = format!("{extras:?}");
            assert!(!debug.contains("sensitive") && !debug.contains("private"));
            assert!(
                matches!(tray_entries(lang,&recent,1).last(),Some(TrayEntry::Item{id,..}) if id=="sance:restore-interactive")
            );
        }
    }

    #[test]
    fn tray_recent_recordings_include_format_labels() {
        let mut mp4 = sample("mp4", 1, 10);
        mp4.media_kind = MediaKind::Mp4;
        mp4.width = 1280;
        mp4.height = 720;
        let mut gif = sample("gif", 1, 10);
        gif.media_kind = MediaKind::Gif;
        gif.width = 960;
        gif.height = 540;
        let items = tray_entries("en", &[mp4, gif], 0);
        let TrayEntry::Submenu { items, .. } = &items[0] else {
            panic!()
        };
        assert!(matches!(&items[0], TrayEntry::Item { label, .. } if label == "MP4 · 1280×720"));
        assert!(matches!(&items[1], TrayEntry::Item { label, .. } if label == "GIF · 960×540"));
    }

    #[test]
    fn pin_restore_and_delete_are_consistent_with_sqlite() {
        let db = LibraryDb::in_memory().unwrap();
        let mut pins = PinRegistry::default();
        let id = new_entry_id();
        let mut e = sample(&id, 1, 20);
        e.transform.rotate_cw();
        e.last_scale = Some(1.5);
        e.opacity = 0.7;
        db.insert_entry(&e, None, None).unwrap();
        let p = record(&pins, &e);
        assert_eq!(base(&e), (600., 800.));
        pins.insert(p.clone());
        assert_ne!(record(&pins, &e).x, p.x);
        pins.set_click_through(&id, true);
        persist(&db, pins.get(&id).unwrap(), &e).unwrap();
        assert!(db.get_entry(&id).unwrap().unwrap().click_through);
        pins.close(&id);
        db.mark_closed(&id, 10, &RetentionPolicy::default())
            .unwrap();
        assert!(db.get_entry(&id).unwrap().unwrap().expires_at.is_some());
        let restored = take_closed(&mut pins).unwrap();
        assert!(pins.get(&id).is_none());
        assert_eq!(restored, p);
        db.mark_open(&id).unwrap();
        pins.insert(restored);
        let opened = db.get_entry(&id).unwrap().unwrap();
        assert!(!opened.click_through && opened.closed_at.is_none() && opened.expires_at.is_none());
        assert_eq!(record(&PinRegistry::default(), &opened), p);
        pins.close(&id);
        pins.forget(&id);
        db.delete_entry(&id).unwrap();
        assert!(take_closed(&mut pins).is_none() && !db.entry_exists(&id).unwrap());
    }

    #[test]
    fn optional_translation_endpoints() {
        assert_eq!(endpoint("  ").unwrap(), "");
        assert_eq!(
            endpoint(" https://example.org ").unwrap(),
            "https://example.org/"
        );
        assert_eq!(
            endpoint("http://localhost:5000").unwrap(),
            "http://localhost:5000/"
        );
        for invalid in [
            "http://example.org",
            "https://example.org/#fragment",
            "relative",
        ] {
            assert!(endpoint(invalid).is_err());
        }
    }
}
