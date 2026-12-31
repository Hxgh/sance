import "./kit/theme.css";
import "./kit/layout.css";
import "./styles/index.css";

import {
  createAutoInstallTracker,
  hardenDesktop,
  isActionableUpdateState,
  setupWindowChrome,
  startUpdateLifecycle,
} from "./kit/panel";
import {
  applyHeaderStyle,
  applyTheme,
  defaults,
  preferences,
  resolveHeaderStyle,
  watchSystemTheme,
  type HeaderStyle,
  type ThemeMode,
} from "./kit/settings";
import { createTranslator, SUPPORTED_LOCALES } from "./app/i18n";
import {
  api,
  appWindow,
  onLibraryChanged,
  onOpenDetail,
  onRecordingError,
  onScreenCaptureAccess,
  onCaptureTools,
  onShortcutTrigger,
  onSnapState,
  onUpdateState,
  onWindowSizeChanged,
} from "./app/transport";
import { createDetailDialog } from "./dialogs/detail";
import { createSettingsDialog } from "./dialogs/settings";
import { createUpdateDialog } from "./dialogs/update";
import type { AppSnapshot, LibrarySnapshot, PermissionState, UpdateState } from "./model/types";
import { el, initFlatTooltips, isImageSource } from "./ui/dom";
import { createLibraryView } from "./views/library";
import { createTopbar } from "./views/topbar";

const PREFS_KEY = "sance.prefs.v1";

interface LocalPrefs extends Record<string, unknown> {
  theme: ThemeMode;
  language: string;
  header: HeaderStyle;
}

function loadPrefs(): LocalPrefs {
  try {
    const raw = JSON.parse(localStorage.getItem(PREFS_KEY) ?? "{}") as Partial<LocalPrefs>;
    const normalized = preferences(
      {
        theme: raw.theme ?? defaults.theme,
        language: raw.language ?? defaults.language,
      },
      SUPPORTED_LOCALES,
    );
    return {
      theme: normalized.theme as ThemeMode,
      language: normalized.language as string,
      header: resolveHeaderStyle(raw.header ?? "compact"),
    };
  } catch {
    return { theme: "system", language: "system", header: "compact" };
  }
}

function savePrefs(prefs: LocalPrefs) {
  localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
}

const prefs = loadPrefs();
let { locale, t } = createTranslator(prefs.language);
let backend: AppSnapshot | null = null;
let library: LibrarySnapshot | null = null;
let pendingUpdate: UpdateState | null = null;
let libraryQuerySeq = 0;
let libraryRefreshTimer: number | null = null;
let lastLibraryBackendKey = "";
let mainToastTimer: number | null = null;
let detailExternalContext = false;
const autoInstall = createAutoInstallTracker();

const formatRecordingError = (code: string): string => {
  switch (code) {
    case "recording_start_timeout":
      return t("recErrStartTimeout");
    case "recording_writer_failed":
      return t("recErrWriterFailed");
    case "gif_export_failed":
      return t("recErrGifExportFailed");
    case "recording_limit":
      return t("recErrLimit");
    case "recording_busy":
      return t("recErrBusy");
    case "media_foundation_unavailable":
      return t("recErrMediaFoundation");
    case "display_configuration_changed":
      return t("recErrDisplayChanged");
    default:
      return t("recErrGeneric", { msg: code });
  }
};

const showUpdateActionError = (err: unknown) => {
  const raw = String(err);
  const msg = raw.includes("recording_busy")
    ? t("recordingBusyUpdate")
    : t("actionFailed", { msg: raw });
  if (updateDialog.dialog.open) {
    updateDialog.showToast(msg);
  } else if (settingsDialog.dialog.open) {
    settingsDialog.showToast(msg);
  } else {
    showMainToast(msg);
  }
};

const stopTooltips = initFlatTooltips();
window.addEventListener("beforeunload", () => {
  stopTooltips();
});
const mainToast = el("div", "kit-toast sance-main-toast");
mainToast.hidden = true;
const showMainToast = (text: string) => {
  mainToast.textContent = text;
  mainToast.hidden = false;
  if (mainToastTimer !== null) window.clearTimeout(mainToastTimer);
  mainToastTimer = window.setTimeout(() => {
    mainToast.hidden = true;
  }, 2000);
};

const libraryBackendKey = (b: AppSnapshot | null): string => {
  if (!b) return "";
  return [
    b.platform,
    b.permissions?.screen_capture ?? "",
    b.shortcuts.capture.active,
    b.shortcuts.pin.active,
    b.shortcuts.restore.active,
  ].join("\u001f");
};

const syncDocumentMeta = (syncBackend: boolean) => {
  const next = createTranslator(prefs.language);
  locale = next.locale;
  t = next.t;
  document.documentElement.lang = locale;
  document.title = t("appName");
  void appWindow.setTitle(t("appName")).catch(() => {});
  topbar.setTranslator(t);
  libraryView.setTranslator(t);
  detailDialog.setTranslator(t);
  settingsDialog.setTranslator(t);
  updateDialog.setTranslator(t);
  if (backend) {
    topbar.renderUpdate(backend.update);
    lastLibraryBackendKey = libraryBackendKey(backend);
    libraryView.render(library, backend);
    settingsDialog.render(backend, prefs, library);
    updateDialog.render(backend.update, backend.current_version);
  }
  if (syncBackend) {
    void api.setLanguage(locale).catch(() => {});
  }
};

const syncDetailFromSnapshot = (snap: LibrarySnapshot) => {
  const openId = detailDialog.getCurrentId();
  if (!openId) {
    detailExternalContext = false;
    detailDialog.syncList(snap.entries);
    return;
  }
  const hasFilter =
    libraryView.getFilter() !== "all" ||
    Boolean(libraryView.getSearch().trim()) ||
    Boolean(libraryView.getSourceApp());
  if (!detailExternalContext || !hasFilter) {
    detailExternalContext = false;
    detailDialog.syncList(snap.entries);
  }
  const latest = snap.entries.find((entry) => entry.id === openId);
  if (latest) {
    detailDialog.update(latest);
  } else if (!hasFilter) {
    detailDialog.close();
  }
};

const refreshLibrary = () => {
  if (libraryRefreshTimer !== null) {
    window.clearTimeout(libraryRefreshTimer);
    libraryRefreshTimer = null;
  }
  const seq = ++libraryQuerySeq;
  const filter = libraryView.getFilter();
  const search = libraryView.getSearch();
  const sourceApp = libraryView.getSourceApp();
  void api
    .listLibrary(filter, search, sourceApp)
    .then((snap) => {
      if (seq !== libraryQuerySeq) return;
      library = snap;
      lastLibraryBackendKey = libraryBackendKey(backend);
      libraryView.render(library, backend);
      settingsDialog.render(backend, prefs, library);
      syncDetailFromSnapshot(snap);
    })
    .catch(() => {});
};

const scheduleLibraryRefresh = () => {
  if (libraryRefreshTimer !== null) return;
  libraryRefreshTimer = window.setTimeout(() => {
    libraryRefreshTimer = null;
    refreshLibrary();
  }, 80);
};

const renderBackend = () => {
  if (!backend) return;
  const nextHeader = resolveHeaderStyle(backend.header);
  if (prefs.header !== nextHeader) {
    prefs.header = nextHeader;
    savePrefs(prefs);
  }
  applyHeaderStyle(prefs.header);
  topbar.renderUpdate(backend.update);
  const nextLibKey = libraryBackendKey(backend);
  if (nextLibKey !== lastLibraryBackendKey) {
    lastLibraryBackendKey = nextLibKey;
    libraryView.render(library, backend);
  }
  settingsDialog.render(backend, prefs);
  updateDialog.render(backend.update, backend.current_version);
};

const applyBackendSnapshot = (next: AppSnapshot) => {
  // Settings commands can finish after a newer permission probe or capture.
  backend = { ...next, permissions: backend?.permissions ?? next.permissions };
  renderBackend();
};

let permissionCheck = 0;
const applyPermissions = (next: PermissionState | undefined) => {
  if (!backend || !next) return;
  const prevScreen = backend.permissions?.screen_capture;
  const prevAcc = backend.permissions?.accessibility;
  if (prevScreen === next.screen_capture && prevAcc === next.accessibility) return;
  backend.permissions = next;
  if (prevScreen !== next.screen_capture) {
    lastLibraryBackendKey = libraryBackendKey(backend);
    libraryView.render(library, backend);
  }
  settingsDialog.render(backend, prefs);
};

const checkPermissionsLive = async (silent: boolean) => {
  const check = ++permissionCheck;
  try {
    const next = await api.checkPermissions();
    if (check === permissionCheck) applyPermissions(next.permissions);
  } catch (err) {
    if (!silent) throw err;
  }
};

const authorizePermissionLive = async (permission: "screen_capture" | "accessibility") => {
  const check = ++permissionCheck;
  const next = await api.authorizePermission(permission);
  if (check === permissionCheck) applyPermissions(next.permissions);
};

const openSystemSettingsPane = (pane: "screen_capture" | "accessibility") => {
  void api.openSystemSettings(pane).catch(() => {});
};

const updateDialog = createUpdateDialog(t, {
  onAutoUpdate: () => {
    autoInstall.arm();
    void api.downloadUpdate().catch((err) => {
      autoInstall.disarm();
      showUpdateActionError(err);
    });
  },
  onDownload: () => void api.downloadUpdate().catch(showUpdateActionError),
  onPause: () => {
    autoInstall.disarm();
    void api.pauseUpdate().catch(() => {});
  },
  onCancel: () => {
    autoInstall.disarm();
    void api.cancelUpdate().catch(() => {});
  },
  onInstall: () => void api.installUpdate().catch(showUpdateActionError),
  onRetryCheck: () => void api.checkUpdate(false).catch(() => {}),
  onOpenUrl: (url) => void api.openUrl(url).catch(() => {}),
  getLocale: () => locale,
});

const detailDialog = createDetailDialog(t, {
  onPin: async (id) => {
    try {
      const snap = await api.pinEntry(id);
      library = snap;
      const latest = snap.entries.find((e) => e.id === id);
      if (latest) detailDialog.update(latest);
      refreshLibrary();
    } catch (err) {
      showMainToast(t("actionFailed", { msg: String(err) }));
    }
  },
  onRestoreInteractive: async () => {
    try {
      await api.restoreAllInteractive();
      showMainToast(t("restoredInteractive"));
      refreshLibrary();
    } catch (err) {
      showMainToast(t("actionFailed", { msg: String(err) }));
    }
  },
  onToggleSaved: async (id) => {
    try {
      const snap = await api.toggleSaved(id);
      library = snap;
      const latest = snap.entries.find((e) => e.id === id);
      if (latest) detailDialog.update(latest);
      refreshLibrary();
    } catch (err) {
      showMainToast(t("actionFailed", { msg: String(err) }));
    }
  },
  onCopyImage: (id) => api.copyEntryImage(id),
  onSaveAs: (id) => api.saveEntryAs(id),
  onRunOcr: async (id) => {
    const updated = await api.runEntryOcr(id);
    refreshLibrary();
    return updated;
  },
  onTranslate: async (id, excludeProvider) => {
    const updated = await api.translateEntry(id, excludeProvider);
    refreshLibrary();
    void api.getState().then(applyBackendSnapshot).catch(() => {});
    return updated;
  },
  onDelete: async (id) => {
    try {
      await api.deleteEntry(id);
      if (detailDialog.getCurrentId() === id) detailDialog.close();
      showMainToast(t("deletedEntry"));
      refreshLibrary();
    } catch (err) {
      showMainToast(t("actionFailed", { msg: String(err) }));
    }
  },
  onOpenUrl: (url) => void api.openUrl(url).catch(() => {}),
  getGifFps: () => {
    const rec = backend?.recording;
    if (rec && rec.format === "gif" && (rec.fps === 10 || rec.fps === 15 || rec.fps === 20)) {
      return rec.fps;
    }
    return 15;
  },
});

const settingsDialog = createSettingsDialog(t, {
  onThemeChange: (mode) => {
    prefs.theme = mode;
    savePrefs(prefs);
    applyTheme(mode);
    void appWindow.setTheme(mode === "system" ? null : mode).catch(() => {});
  },
  onLanguageChange: (lang) => {
    prefs.language = lang;
    savePrefs(prefs);
    syncDocumentMeta(true);
  },
  onHeaderChange: (style) => {
    prefs.header = style;
    savePrefs(prefs);
    applyHeaderStyle(style);
    void api
      .setHeader(style)
      .then(applyBackendSnapshot)
      .catch(() => {});
  },
  onResetWindow: () => {
    void api
      .resetWindow()
      .then((ws) => {
        if (backend) {
          backend.window_size = ws;
          settingsDialog.render(backend, prefs);
        }
      })
      .catch(() => {});
  },
  onTrayChange: (enabled) => {
    void api
      .setTray(enabled)
      .then(applyBackendSnapshot)
      .catch((e) => settingsDialog.showToast(t("actionFailed", { msg: String(e) })));
  },
  onLoginChange: (enabled) => {
    void api
      .setLogin(enabled)
      .then(applyBackendSnapshot)
      .catch((e) => {
        renderBackend();
        settingsDialog.showToast(t("actionFailed", { msg: String(e) }));
      });
  },
  onAutoFallbackChange: (enabled) => {
    void api
      .setAutoFallback(enabled)
      .then(applyBackendSnapshot)
      .catch(() => {});
  },
  onShortcutRecording: (active) => {
    void api.shortcutRecording(active).catch(() => {});
  },
  onSetShortcut: async (action, value) => {
    const next = await api.setShortcut(action, value);
    applyBackendSnapshot(next);
  },
  onRestoreShortcut: async (action) => {
    const next = await api.restoreDefaultShortcut(action);
    applyBackendSnapshot(next);
  },
  onRetentionPoolsChange: async (policy) => {
    const next = await api.setRetentionPools(policy);
    applyBackendSnapshot(next);
    refreshLibrary();
  },
  onRecordingPrefsChange: async (recPrefs) => {
    const next = await api.setRecordingPrefs(recPrefs);
    applyBackendSnapshot(next);
  },
  onOpenLibraryDir: () => {
    void api.openLibraryDir().catch((e) => settingsDialog.showToast(t("actionFailed", { msg: String(e) })));
  },
  onClearUnpinned: () => {
    void api
      .clearUnpinnedUnsaved()
      .then((count) => {
        settingsDialog.showToast(t("clearedCount", { count }));
        refreshLibrary();
      })
      .catch(() => {});
  },
  onControlSnapChange: (enabled) => {
    void api
      .setControlSnap(enabled)
      .then(applyBackendSnapshot)
      .catch(() => {});
  },
  onResetAll: async () => {
    const next = await api.resetAllSettings();
    Object.assign(prefs, defaults, { header: "compact" });
    savePrefs(prefs);
    applyTheme(prefs.theme);
    await appWindow.setTheme(null).catch(() => {});
    applyBackendSnapshot(next);
    syncDocumentMeta(true);
    refreshLibrary();
  },
  onCapturePrefsChange: async (tools) => {
    applyBackendSnapshot(await api.setCapturePrefs(tools));
  },
  onCaptureFrameColorChange: async (color) => {
    const next = await api.setCaptureFrameColor(color);
    applyBackendSnapshot(next);
  },
  onCheckPermissions: checkPermissionsLive,
  onAuthorizePermission: authorizePermissionLive,
  onOpenSystemSettings: openSystemSettingsPane,
  onRelaunch: () => {
    void api.relaunchApp().catch(() => {});
  },
  onSaveTranslate: async (
    freeChain,
    kind,
    endpoint,
    libreEndpoint,
    targetLang,
    priority,
    customModel,
  ) => {
    const next = await api.setTranslateConfig(
      freeChain,
      kind,
      endpoint,
      libreEndpoint,
      targetLang,
      priority,
      customModel,
    );
    applyBackendSnapshot(next);
  },
  onSaveApiKey: async (apiKey) => {
    const next = await api.setTranslateApiKey(apiKey);
    applyBackendSnapshot(next);
  },
  onRefreshState: () => {
    void api
      .getState()
      .then((next) => {
        if (!next) return;
        const prevUpdate = backend?.update;
        applyBackendSnapshot(prevUpdate ? { ...next, update: prevUpdate } : next);
      })
      .catch(() => {});
  },
  onCheckUpdate: async () => {
    try {
      const next = await api.checkUpdate(false);
      if (backend) {
        backend.update = next;
        topbar.renderUpdate(next);
        settingsDialog.render(backend, prefs);
        updateDialog.render(next, backend.current_version);
      }
      return next;
    } catch {
      return null;
    }
  },
  onOpenUpdateModal: () => updateDialog.open(),
  onOpenUrl: (url) => void api.openUrl(url).catch(() => {}),
});

const libraryView = createLibraryView(t, {
  onQueryChange: () => refreshLibrary(),
  onOpenDetail: (entry) => {
    detailExternalContext = false;
    detailDialog.open(entry, library?.entries ?? [entry]);
  },
  onPin: (id) => {
    void api
      .pinEntry(id)
      .then((snap) => {
        library = snap;
        showMainToast(t("pinnedEntry"));
        refreshLibrary();
      })
      .catch((err) => showMainToast(t("actionFailed", { msg: String(err) })));
  },
  onToggleSaved: (id) => {
    const prev = library?.entries.find((e) => e.id === id)?.is_saved ?? false;
    void api
      .toggleSaved(id)
      .then((snap) => {
        library = snap;
        showMainToast(prev ? t("unsavedEntry") : t("savedEntry"));
        refreshLibrary();
      })
      .catch((err) => showMainToast(t("actionFailed", { msg: String(err) })));
  },
  onCopy: async (entry) => {
    try {
      if (entry.media_kind === "mp4" || entry.media_kind === "gif") {
        await api.copyEntryFile(entry.id);
        showMainToast(t("detailFileCopied"));
        return true;
      } else if (isImageSource(entry.source)) {
        await api.copyEntryImage(entry.id);
        showMainToast(t("detailImageCopied"));
        return true;
      } else {
        const text = (entry.payload ?? entry.ocr_text ?? "").trim();
        if (text && navigator.clipboard?.writeText) {
          await navigator.clipboard.writeText(text);
          showMainToast(t("detailCopied"));
          return true;
        }
        return false;
      }
    } catch (err) {
      showMainToast(t("actionFailed", { msg: String(err) }));
      return false;
    }
  },
  onDelete: (id) => {
    void api
      .deleteEntry(id)
      .then((snap) => {
        library = snap;
        if (detailDialog.getCurrentId() === id) detailDialog.close();
        showMainToast(t("deletedEntry"));
        refreshLibrary();
      })
      .catch((err) => showMainToast(t("actionFailed", { msg: String(err) })));
  },
  onRestoreInteractive: () => {
    void api
      .restoreAllInteractive()
      .then(() => {
        showMainToast(t("restoredInteractive"));
        refreshLibrary();
      })
      .catch((err) => showMainToast(t("actionFailed", { msg: String(err) })));
  },
  onOpenPermissions: () => {
    settingsDialog.render(backend, prefs, library);
    settingsDialog.open("sec-permissions");
  },
});

const topbar = createTopbar(t, {
  onOpenSettings: () => {
    settingsDialog.render(backend, prefs, library);
    settingsDialog.open();
  },
  onOpenUpdate: () => {
    if (backend && isActionableUpdateState(backend.update)) {
      updateDialog.open();
    } else {
      settingsDialog.render(backend, prefs, library);
      settingsDialog.open("sec-updates");
    }
  },
});

const appRoot = document.getElementById("app");
if (!appRoot) throw new Error("Missing #app root element");
appRoot.replaceChildren(
  topbar.root,
  libraryView.root,
  mainToast,
  detailDialog.dialog,
  settingsDialog.dialog,
  updateDialog.dialog,
);

const stopChrome = setupWindowChrome(
  topbar.root,
  {
    minimize: () => appWindow.minimize(),
    toggleMaximize: () => appWindow.toggleMaximize(),
    isMaximized: () => appWindow.isMaximized(),
    isFullscreen: () => appWindow.isFullscreen(),
    close: () => appWindow.close(),
    onResized: (cb) => appWindow.onResized(cb),
    onFocusChanged: (cb) => appWindow.onFocusChanged(({ payload }) => cb(payload)),
    syncSnapButton: (rect) => api.syncSnapButton(rect),
    onSnapState: (cb) => onSnapState(cb),
  },
  topbar.winControls,
);

const stopHarden = hardenDesktop();

applyTheme(prefs.theme);
void appWindow.setTheme(prefs.theme === "system" ? null : prefs.theme).catch(() => {});
const stopSystemTheme = watchSystemTheme(() => {
  if (prefs.theme === "system") applyTheme("system");
});
applyHeaderStyle(prefs.header);
syncDocumentMeta(false);
refreshLibrary();

const unlistenSize = onWindowSizeChanged((size) => {
  if (backend) {
    backend.window_size = size;
    settingsDialog.render(backend, prefs);
  }
});

const unlistenShortcut = onShortcutTrigger(() => {
  scheduleLibraryRefresh();
});

const onWindowKeyDown = (e: KeyboardEvent) => {
  const anyDialogOpen =
    settingsDialog.dialog.open || detailDialog.dialog.open || updateDialog.dialog.open;
  if ((e.metaKey || e.ctrlKey) && e.key === ",") {
    e.preventDefault();
    if (!settingsDialog.dialog.open) {
      if (detailDialog.dialog.open) detailDialog.close();
      settingsDialog.render(backend, prefs, library);
      settingsDialog.open();
    }
    return;
  }
  if (anyDialogOpen) return;
  const tag = (e.target as HTMLElement | null)?.tagName;
  const inField = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f") {
    e.preventDefault();
    libraryView.focusSearch();
    return;
  }
  if (e.key === "/" && !inField && !e.metaKey && !e.ctrlKey && !e.altKey) {
    e.preventDefault();
    libraryView.focusSearch();
    return;
  }
  if (e.key === "Escape" && libraryView.getSearch().length > 0) {
    e.preventDefault();
    libraryView.clearSearch();
  }
};
window.addEventListener("keydown", onWindowKeyDown);

const onWindowFocus = () => {
  if (!settingsDialog.dialog.open && backend?.platform === "macos") {
    void checkPermissionsLive(true);
  }
};
window.addEventListener("focus", onWindowFocus);

const unlistenDetail = onOpenDetail((id) => {
  void api.listLibrary("all", "").then((allSnap) => {
    const entry = allSnap.entries.find((item) => item.id === id);
    if (!entry) return;
    const hasFilter =
      libraryView.getFilter() !== "all" ||
      Boolean(libraryView.getSearch().trim()) ||
      Boolean(libraryView.getSourceApp());
    if (!hasFilter) {
      if (libraryRefreshTimer !== null) {
        window.clearTimeout(libraryRefreshTimer);
        libraryRefreshTimer = null;
      }
      ++libraryQuerySeq;
      library = allSnap;
      lastLibraryBackendKey = libraryBackendKey(backend);
      libraryView.render(library, backend);
      settingsDialog.render(backend, prefs, library);
      detailExternalContext = false;
      detailDialog.open(entry, allSnap.entries);
      return;
    }
    if (library?.entries.some((item) => item.id === id)) {
      detailExternalContext = false;
      detailDialog.open(entry, library.entries);
    } else {
      detailExternalContext = true;
      detailDialog.open(entry, allSnap.entries);
    }
  });
});
const unlistenLibrary = onLibraryChanged(scheduleLibraryRefresh);
const unlistenRecordingError = onRecordingError((code) => {
  showMainToast(formatRecordingError(code));
});
const unlistenTools = onCaptureTools((tools) => {
  if (backend) applyBackendSnapshot({ ...backend, ...tools });
});
const unlistenCaptureAccess = onScreenCaptureAccess((screen_capture) => {
  if (backend?.platform !== "macos" || !backend.permissions) return;
  ++permissionCheck;
  applyPermissions({ ...backend.permissions, screen_capture });
});

const onLangChange = () => syncDocumentMeta(true);
window.addEventListener("languagechange", onLangChange);

const stopUpdateLifecycle = startUpdateLifecycle<UpdateState>({
  getState: () =>
    api.getState().then((next) => {
      if (!next) return null;
      const prevUpdate = backend ? backend.update : pendingUpdate;
      pendingUpdate = null;
      applyBackendSnapshot(prevUpdate ? { ...next, update: prevUpdate } : next);
      void api.setLanguage(locale).catch(() => {});
      return next.update;
    }),
  check: (silent) => api.checkUpdate(silent),
  subscribe: (cb) => onUpdateState(cb),
  onState: (payload) => {
    if (!backend) {
      pendingUpdate = payload;
      return;
    }
    backend.update = payload;
    if (payload.status === "up_to_date") {
      backend.current_version = payload.current;
    }
    topbar.renderUpdate(payload);
    settingsDialog.render(backend, prefs);
    updateDialog.render(payload, backend.current_version);
    if (autoInstall.shouldTriggerInstall(payload)) {
      void api.installUpdate().catch(showUpdateActionError);
    }
  },
});

window.addEventListener(
  "pagehide",
  () => {
    window.removeEventListener("keydown", onWindowKeyDown);
    window.removeEventListener("focus", onWindowFocus);
    window.removeEventListener("languagechange", onLangChange);
    if (libraryRefreshTimer !== null) window.clearTimeout(libraryRefreshTimer);
    if (mainToastTimer !== null) window.clearTimeout(mainToastTimer);
    stopChrome();
    stopHarden();
    stopSystemTheme();
    stopUpdateLifecycle();
    detailDialog.dispose();
    settingsDialog.dispose();
    updateDialog.dispose();
    void unlistenSize.then((fn) => fn());
    void unlistenShortcut.then((fn) => fn());
    void unlistenDetail.then((fn) => fn());
    void unlistenLibrary.then((fn) => fn());
    void unlistenRecordingError.then((fn) => fn());
    void unlistenTools.then((fn) => fn());
    void unlistenCaptureAccess.then((fn) => fn());
  },
  { once: true },
);
