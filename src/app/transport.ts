import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type {
  AppSnapshot,
  RecordingPrefs,
  RetentionPolicy,
  MediaKind,
  CaptureTools,
  CustomTranslateKind,
  LibraryEntryView,
  LibraryFilter,
  LibrarySnapshot,
  ShortcutAction,
  TranslatePriority,
  UpdateState,
  WindowSizeSnapshot,
} from "../model/types";

export const appWindow = getCurrentWindow();

export function mediaUrl(kind: "thumb" | "original", id: string, media?: MediaKind): string {
  const ext = kind === "original" && (media === "mp4" || media === "gif") ? media : "png";
  return convertFileSrc(`${kind}-${id}.${ext}`, "sance-media");
}

export const api = {
  getState: () => invoke<AppSnapshot>("get_state"),
  setTray: (enabled: boolean) => invoke<AppSnapshot>("set_tray", { enabled }),
  setAutoFallback: (enabled: boolean) => invoke<AppSnapshot>("set_auto_fallback", { enabled }),
  setLogin: (enabled: boolean) => invoke<AppSnapshot>("set_login", { enabled }),
  setLanguage: (language: string) => invoke<void>("set_language", { language }),
  setHeader: (style: "standard" | "compact") => invoke<AppSnapshot>("set_header", { style }),
  shortcutRecording: (active: boolean) => invoke<void>("shortcut_recording", { active }),
  setShortcut: (action: ShortcutAction, value: string) =>
    invoke<AppSnapshot>("set_shortcut", { action, value }),
  restoreDefaultShortcut: (action: ShortcutAction) =>
    invoke<AppSnapshot>("restore_default_shortcut", { action }),
  resetWindow: () => invoke<WindowSizeSnapshot>("reset_window"),
  syncSnapButton: (rect: {
    visible: boolean;
    x: number;
    y: number;
    width: number;
    height: number;
  }) => invoke<void>("sync_snap_button", { rect }),
  openUrl: (url: string) => invoke<void>("open_url", { url }),

  setRetentionPools: (policy: RetentionPolicy) => invoke<AppSnapshot>("set_retention_pools", { policy }),
  setRecordingPrefs: (prefs: RecordingPrefs) => invoke<AppSnapshot>("set_recording_prefs", { prefs }),
  stopRecording: () => invoke<void>("stop_recording"),
  cancelRecording: () => invoke<void>("cancel_recording"),
  openLibraryDir: () => invoke<void>("open_library_dir"),
  copyEntryFile: (id: string) => invoke<void>("copy_entry_file", { id }),
  revealEntryFile: (id: string) => invoke<void>("reveal_entry_file", { id }),
  convertEntryToGif: (id: string) => invoke<LibraryEntryView>("convert_entry_to_gif", { id }),
  setProtectedEntry: (id: string, protectedEntry: boolean) =>
    invoke<void>("set_protected_entry", { id, protected: protectedEntry }),
  triggerCapture: () => invoke<void>("trigger_capture"),
  listLibrary: (filter: LibraryFilter, search: string, sourceApp?: string | null) =>
    invoke<LibrarySnapshot>("list_library", { filter, search, sourceApp: sourceApp ?? null }),
  pinEntry: (id: string) => invoke<LibrarySnapshot>("pin_entry", { id }),
  copyEntryImage: (id: string) => invoke<void>("copy_entry_image", { id }),
  saveEntryAs: (id: string) => invoke<boolean>("save_entry_as", { id }),
  runEntryOcr: (id: string) => invoke<LibraryEntryView>("run_entry_ocr", { id }),
  translateEntry: (id: string, excludeProvider?: string | null) =>
    invoke<LibraryEntryView>("translate_entry", {
      id,
      excludeProvider: excludeProvider ?? null,
    }),
  toggleSaved: (id: string) => invoke<LibrarySnapshot>("toggle_saved", { id }),
  deleteEntry: (id: string) => invoke<LibrarySnapshot>("delete_entry", { id }),
  clearUnpinnedUnsaved: () => invoke<number>("clear_unpinned_unsaved"),
  restoreAllInteractive: () => invoke<number>("restore_all_interactive"),
  setControlSnap: (enabled: boolean) => invoke<AppSnapshot>("set_control_snap", { enabled }),
  resetAllSettings: () => invoke<AppSnapshot>("reset_all_settings"),
  setCapturePrefs: (tools: CaptureTools) =>
    invoke<AppSnapshot>("set_capture_prefs", {
      rememberTools: tools.remember_capture_tools,
      redactStyle: tools.default_redact_style,
      redactBrush: tools.default_redact_brush,
      redactStrength: tools.default_redact_strength,
      annotationSize: tools.default_annotation_size,
    }),
  setCaptureFrameColor: (color: string) =>
    invoke<AppSnapshot>("set_capture_frame_color", { color }),
  setTranslateConfig: (
    freeChainEnabled: boolean,
    customKind: CustomTranslateKind,
    customEndpoint: string,
    libreEndpoint: string,
    targetLang: string,
    priority?: TranslatePriority,
    customModel?: string,
  ) =>
    invoke<AppSnapshot>("set_translate_config", {
      freeChainEnabled,
      customKind,
      customEndpoint,
      libreEndpoint,
      targetLang,
      priority: priority ?? null,
      customModel: customModel ?? null,
    }),
  setTranslateApiKey: (apiKey: string) =>
    invoke<AppSnapshot>("set_translate_api_key", { apiKey }),
  checkPermissions: () => invoke<AppSnapshot>("check_permissions"),
  authorizePermission: (permission: "screen_capture" | "accessibility") =>
    invoke<AppSnapshot>("authorize_permission", { permission }),
  openSystemSettings: (pane: "screen_capture" | "accessibility") =>
    invoke<void>("open_system_settings", { pane }),
  relaunchApp: () => invoke<void>("relaunch_app"),

  updateState: () => invoke<UpdateState>("update_state"),
  checkUpdate: (silent: boolean) => invoke<UpdateState>("check_update", { silent }),
  downloadUpdate: () => invoke<UpdateState>("download_update"),
  pauseUpdate: () => invoke<UpdateState>("pause_update"),
  cancelUpdate: () => invoke<UpdateState>("cancel_update"),
  installUpdate: () => invoke<UpdateState>("install_update"),
};

export function onUpdateState(cb: (state: UpdateState) => void): Promise<UnlistenFn> {
  return listen<UpdateState>("kit-update-state", ({ payload }) => {
    if (payload) cb(payload);
  });
}

export function onWindowSizeChanged(cb: (size: WindowSizeSnapshot) => void): Promise<UnlistenFn> {
  return listen<WindowSizeSnapshot>("window-size-changed", ({ payload }) => {
    if (payload) cb(payload);
  });
}

export function onSnapState(
  cb: (state: { hover: boolean; active: boolean }) => void,
): Promise<UnlistenFn> {
  return listen<{ hover: boolean; active: boolean }>("win-max-state", ({ payload }) => {
    if (payload) cb(payload);
  });
}

export function onShortcutTrigger(cb: (action: ShortcutAction) => void): Promise<UnlistenFn> {
  return listen<{ action: ShortcutAction }>("sance-shortcut", ({ payload }) => {
    if (payload) cb(payload.action);
  });
}

export function onCaptureTools(cb: (tools: CaptureTools) => void): Promise<UnlistenFn> {
  return listen<CaptureTools>("sance-capture-tools", ({ payload }) => cb(payload));
}

export function onScreenCaptureAccess(cb: (granted: boolean) => void): Promise<UnlistenFn> {
  return listen<boolean>("sance-screen-capture-access", ({ payload }) => cb(payload));
}

export function onLibraryChanged(cb: (revision: number) => void): Promise<UnlistenFn> {
  return listen<number>("sance-library-changed", ({ payload }) => {
    cb(typeof payload === "number" ? payload : 0);
  });
}

export function onRecordingError(cb: (code: string) => void): Promise<UnlistenFn> {
  return listen<string>("sance-recording-error", ({ payload }) => {
    if (typeof payload === "string" && payload) cb(payload);
  });
}

export async function onOpenDetail(cb: (id: string) => void): Promise<UnlistenFn> {
  // A cold WebView may miss the event before its listeners are installed.
  const consume = async () => {
    const id = await invoke<string | null>("take_pending_detail");
    if (id) cb(id);
  };
  const stop = await listen("sance-open-detail", consume);
  await consume();
  return stop;
}
