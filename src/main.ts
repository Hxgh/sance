import "./kit/theme.css";
import "./kit/layout.css";
import "./styles/index.css";

import {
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
  onScreenCaptureAccess,
  onShortcutTrigger,
  onSnapState,
  onUpdateState,
  onWindowSizeChanged,
} from "./app/transport";
import { createDetailDialog } from "./dialogs/detail";
import { createSettingsDialog } from "./dialogs/settings";
import { createUpdateDialog } from "./dialogs/update";
import type { AppSnapshot, LibrarySnapshot, PermissionState, UpdateState } from "./model/types";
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
let refreshInFlight = false;
let refreshQueued = false;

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
    libraryView.render(library, backend);
    settingsDialog.render(backend, prefs);
    updateDialog.render(backend.update, backend.current_version);
  }
  if (syncBackend) {
    void api.setLanguage(locale).catch(() => {});
  }
};

const syncDetailFromSnapshot = (snap: LibrarySnapshot) => {
  const openId = detailDialog.getCurrentId();
  if (!openId) return;
  const latest = snap.entries.find((entry) => entry.id === openId);
  if (latest) {
    detailDialog.update(latest);
  } else if (libraryView.getFilter() === "all" && !libraryView.getSearch().trim()) {
    detailDialog.close();
  }
};

const refreshLibrary = () => {
  if (refreshInFlight) {
    refreshQueued = true;
    return;
  }
  refreshInFlight = true;
  refreshQueued = false;
  void api
    .listLibrary(libraryView.getFilter(), libraryView.getSearch())
    .then((snap) => {
      library = snap;
      libraryView.render(library, backend);
      syncDetailFromSnapshot(snap);
    })
    .catch(() => {})
    .finally(() => {
      refreshInFlight = false;
      if (refreshQueued) {
        refreshLibrary();
      }
    });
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
  libraryView.render(library, backend);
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
  if (
    backend.permissions?.screen_capture === next.screen_capture &&
    backend.permissions.accessibility === next.accessibility
  ) return;
  backend.permissions = next;
  libraryView.render(library, backend);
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
  onDownload: () => void api.downloadUpdate().catch((e) => settingsDialog.showToast(String(e))),
  onPause: () => void api.pauseUpdate().catch(() => {}),
  onCancel: () => void api.cancelUpdate().catch(() => {}),
  onInstall: () => void api.installUpdate().catch((e) => settingsDialog.showToast(String(e))),
  onRetryCheck: () => void api.checkUpdate(false).catch(() => {}),
  onOpenUrl: (url) => void api.openUrl(url).catch(() => {}),
});

const detailDialog = createDetailDialog(t, {
  onPin: async (id) => {
    try {
      const snap = await api.pinEntry(id);
      library = snap;
      const latest = snap.entries.find((e) => e.id === id);
      if (latest) detailDialog.update(latest);
      refreshLibrary();
    } catch {
      // handled silently if window cannot focus
    }
  },
  onRestoreInteractive: async () => {
    try {
      await api.restoreAllInteractive();
      refreshLibrary();
    } catch {
      // ignore
    }
  },
  onToggleSaved: async (id) => {
    try {
      const snap = await api.toggleSaved(id);
      library = snap;
      const latest = snap.entries.find((e) => e.id === id);
      if (latest) detailDialog.update(latest);
      refreshLibrary();
    } catch {
      // ignore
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
    return updated;
  },
  onDelete: async (id) => {
    try {
      await api.deleteEntry(id);
      if (detailDialog.getCurrentId() === id) detailDialog.close();
      refreshLibrary();
    } catch {
      // ignore
    }
  },
  onOpenUrl: (url) => void api.openUrl(url).catch(() => {}),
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
          renderBackend();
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
  onRetentionChange: (days, maxMb) => {
    void api
      .setRetention(days, maxMb)
      .then((next) => {
        applyBackendSnapshot(next);
        refreshLibrary();
      })
      .catch(() => {});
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
  onCheckPermissions: checkPermissionsLive,
  onAuthorizePermission: authorizePermissionLive,
  onOpenSystemSettings: openSystemSettingsPane,
  onRelaunch: () => {
    void api.relaunchApp().catch(() => {});
  },
  onSaveTranslate: async (freeChain, kind, endpoint, libreEndpoint, targetLang) => {
    const next = await api.setTranslateConfig(
      freeChain,
      kind,
      endpoint,
      libreEndpoint,
      targetLang,
    );
    applyBackendSnapshot(next);
  },
  onSaveApiKey: async (apiKey) => {
    const next = await api.setTranslateApiKey(apiKey);
    applyBackendSnapshot(next);
  },
  onCheckUpdate: async () => {
    try {
      const next = await api.checkUpdate(false);
      if (backend) {
        backend.update = next;
        renderBackend();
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
  onOpenDetail: (entry) => detailDialog.open(entry),
  onPin: (id) => {
    void api
      .pinEntry(id)
      .then((snap) => {
        library = snap;
        refreshLibrary();
      })
      .catch(() => {});
  },
  onToggleSaved: (id) => {
    void api
      .toggleSaved(id)
      .then((snap) => {
        library = snap;
        refreshLibrary();
      })
      .catch(() => {});
  },
  onDelete: (id) => {
    void api
      .deleteEntry(id)
      .then((snap) => {
        library = snap;
        if (detailDialog.getCurrentId() === id) detailDialog.close();
        refreshLibrary();
      })
      .catch(() => {});
  },
  onRestoreInteractive: () => {
    void api
      .restoreAllInteractive()
      .then(() => refreshLibrary())
      .catch(() => {});
  },
  onOpenPermissions: () => {
    settingsDialog.render(backend, prefs);
    settingsDialog.open("sec-permissions");
  },
});

const topbar = createTopbar(t, {
  onOpenSettings: () => {
    settingsDialog.render(backend, prefs);
    settingsDialog.open();
  },
  onOpenUpdate: () => {
    if (backend && isActionableUpdateState(backend.update)) {
      updateDialog.open();
    } else {
      settingsDialog.render(backend, prefs);
      settingsDialog.open("sec-updates");
    }
  },
});

const appRoot = document.getElementById("app");
if (!appRoot) throw new Error("Missing #app root element");
appRoot.replaceChildren(
  topbar.root,
  libraryView.root,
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
    renderBackend();
  }
});

const unlistenShortcut = onShortcutTrigger(() => {
  refreshLibrary();
});

const onWindowFocus = () => {
  if (!settingsDialog.dialog.open && backend?.platform === "macos") {
    void checkPermissionsLive(true);
  }
};
window.addEventListener("focus", onWindowFocus);

const unlistenLibrary = onLibraryChanged(refreshLibrary);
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
    renderBackend();
  },
});

window.addEventListener(
  "pagehide",
  () => {
    window.removeEventListener("focus", onWindowFocus);
    window.removeEventListener("languagechange", onLangChange);
    stopChrome();
    stopHarden();
    stopSystemTheme();
    stopUpdateLifecycle();
    detailDialog.dispose();
    settingsDialog.dispose();
    updateDialog.dispose();
    void unlistenSize.then((fn) => fn());
    void unlistenShortcut.then((fn) => fn());
    void unlistenLibrary.then((fn) => fn());
    void unlistenCaptureAccess.then((fn) => fn());
  },
  { once: true },
);
