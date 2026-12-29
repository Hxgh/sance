import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type {
  AppSnapshot,
  CustomTranslateKind,
  LibraryFilter,
  LibrarySnapshot,
  ShortcutAction,
  UpdateState,
  WindowSizeSnapshot,
} from "../model/types";

export const appWindow = getCurrentWindow();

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

  listLibrary: (filter: LibraryFilter, search: string) =>
    invoke<LibrarySnapshot>("list_library", { filter, search }),
  setRetention: (days: number | null, maxMb: number) =>
    invoke<AppSnapshot>("set_retention", { days, maxMb }),
  toggleSaved: (id: string) => invoke<LibrarySnapshot>("toggle_saved", { id }),
  deleteEntry: (id: string) => invoke<LibrarySnapshot>("delete_entry", { id }),
  clearUnpinnedUnsaved: () => invoke<number>("clear_unpinned_unsaved"),
  restoreAllInteractive: () => invoke<number>("restore_all_interactive"),
  setControlSnap: (enabled: boolean) => invoke<AppSnapshot>("set_control_snap", { enabled }),
  setTranslateConfig: (
    freeChainEnabled: boolean,
    customKind: CustomTranslateKind,
    customEndpoint: string,
  ) =>
    invoke<AppSnapshot>("set_translate_config", {
      freeChainEnabled,
      customKind,
      customEndpoint,
    }),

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
