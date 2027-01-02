import {
  bindDialogBackdropClose,
  formatBytes,
  formatShortcutReadable,
  isActionableUpdateState,
  isMacPlatform,
  keyboardEventToShortcut,
  sections,
} from "../kit/panel";
import type { HeaderStyle, ThemeMode } from "../kit/settings";
import type { Translator } from "../app/i18n";
import type {
  AppSnapshot,
  CaptureTools,
  CustomTranslateKind,
  LibrarySnapshot,
  RecordingPrefs,
  RetentionPolicy,
  ShortcutAction,
  ShortcutStatus,
  TranslatePriority,
  UpdateState,
} from "../model/types";
import {
  closeActiveKitMenu,
  el,
  ICONS,
  kitMoreMenu,
  kitSelectWrap,
  renderKeycaps,
  svgIcon,
  syncKitSelects,
} from "../ui/dom";
import { RELEASES_URL } from "./update";

const MIB = 1024 * 1024;

function providerLabel(t: Translator, id: string): string {
  switch (id) {
    case "google":
      return t("providerGoogle");
    case "mymemory":
      return t("providerMyMemory");
    case "libretranslate":
      return t("providerLibreTranslate");
    case "openai_compatible":
      return t("providerOpenAi");
    case "deepl":
      return t("providerDeepl");
    default:
      return id;
  }
}

function setSelectNumeric(select: HTMLSelectElement, val: number, fallback: string) {
  const str = String(val);
  const exists = Array.from(select.options).some((opt) => opt.value === str);
  select.value = exists ? str : fallback;
}

export interface SettingsPrefsView {
  theme: ThemeMode;
  language: string;
  header: HeaderStyle;
}

export interface SettingsDialogView {
  dialog: HTMLDialogElement;
  open: (sectionId?: string) => void;
  close: () => void;
  render: (
    backend: AppSnapshot | null,
    prefs: SettingsPrefsView,
    library?: LibrarySnapshot | null,
  ) => void;
  showToast: (text: string) => void;
  setTranslator: (t: Translator) => void;
  dispose: () => void;
}

function selectWrap(selectEl: HTMLSelectElement) {
  return kitSelectWrap(selectEl);
}

function switchInput(label: string) {
  const input = el("input");
  input.type = "checkbox";
  input.setAttribute("role", "switch");
  input.setAttribute("aria-label", label);
  return input;
}

export function createSettingsDialog(
  initialT: Translator,
  handlers: {
    onThemeChange: (mode: ThemeMode) => void;
    onLanguageChange: (lang: string) => void;
    onHeaderChange: (style: HeaderStyle) => void;
    onResetWindow: () => void;
    onTrayChange: (enabled: boolean) => void;
    onLoginChange: (enabled: boolean) => void;
    onAutoFallbackChange: (enabled: boolean) => void;
    onShortcutRecording: (active: boolean) => void;
    onSetShortcut: (action: ShortcutAction, value: string) => Promise<void>;
    onRestoreShortcut: (action: ShortcutAction) => Promise<void>;
    onRetentionPoolsChange: (policy: RetentionPolicy) => Promise<void>;
    onRecordingPrefsChange: (prefs: RecordingPrefs) => Promise<void>;
    onOpenLibraryDir: () => void;
    onClearUnpinned: () => void;
    onControlSnapChange: (enabled: boolean) => void;
    onCapturePrefsChange: (tools: CaptureTools) => Promise<void>;
    onResetAll: () => Promise<void>;
    onCaptureFrameColorChange: (color: string) => Promise<void>;
    onCheckPermissions: (silent: boolean) => Promise<void>;
    onAuthorizePermission: (permission: "screen_capture" | "accessibility") => Promise<void>;
    onOpenSystemSettings: (pane: "screen_capture" | "accessibility") => void;
    onRelaunch: () => void;
    onSaveTranslate: (
      freeChain: boolean,
      kind: CustomTranslateKind,
      endpoint: string,
      libreEndpoint: string,
      targetLang: string,
      priority: TranslatePriority,
      customModel?: string,
    ) => Promise<void>;
    onSaveApiKey: (apiKey: string) => Promise<void>;
    onRefreshState?: () => void;
    onCheckUpdate: () => Promise<UpdateState | null>;
    onOpenUpdateModal: () => void;
    onOpenUrl: (url: string) => void;
  },
): SettingsDialogView {
  let t = initialT;
  let lastBackend: AppSnapshot | null = null;
  let lastPrefs: SettingsPrefsView | null = null;
  let lastLibrary: LibrarySnapshot | null = null;
  let labelsDirty = false;
  let renderDirty = false;
  let recordingAction: ShortcutAction | null = null;
  let recordingPreview: string | null = null;
  let recordingController: AbortController | null = null;
  let toastTimer: number | null = null;
  let delayedPermChecks: number[] = [];
  let permissionsRemoved = false;
  const attemptedPermissions = new Set<"screen_capture" | "accessibility">();
  const shortcutFeedback = new Map<ShortcutAction, { tone: string; text: string }>();

  const titleEl = el("strong", "", t("settings"));
  titleEl.id = "panelTitle";
  const doneBtn = el("button", "", t("done"));
  doneBtn.type = "button";
  doneBtn.onclick = () => dialog.close();

  const header = el("header", "", titleEl, doneBtn);
  const toastEl = el("div", "kit-toast");
  toastEl.hidden = true;

  const showToast = (text: string) => {
    toastEl.textContent = text;
    toastEl.hidden = false;
    if (toastTimer !== null) window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      toastEl.hidden = true;
    }, 2400);
  };

  // Nav buttons
  const makeNavBtn = (sectionId: string, iconPaths: string[], extra?: SVGElement) => {
    const icon = svgIcon(iconPaths);
    if (extra) icon.append(extra);
    const label = el("span", "");
    const btn = el("button", "", icon, label);
    btn.type = "button";
    btn.dataset.section = sectionId;
    return { btn, label };
  };

  const navGeneral = makeNavBtn("sec-general", [
    "M10 5H3", "M12 19H3", "M14 3v4", "M16 17v4", "M21 12h-9", "M21 19h-5", "M21 5h-7", "M8 10v4", "M8 12H3",
  ]);
  const navWindow = makeNavBtn("sec-window", ["M2 6a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2z", "M14 4v4", "M18 4v4", "M2 8h20"]);
  const navShortcuts = makeNavBtn("sec-shortcuts", ["M2 6a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2z", "M7 16h10", "M7 10h2", "M11 10h2", "M15 10h2"]);
  const navCapture = makeNavBtn("sec-capture", [...ICONS.capture]);
  const navLibrary = makeNavBtn("sec-library", ["M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", "m3 16 5-5 4 4 3-3 6 6"]);
  const navTranslate = makeNavBtn("sec-translate", ["m5 8 6 6", "m4 14 6-6 2-3", "M2 5h12", "M7 2h1", "m22 22-5-10-5 10", "M14 18h6"]);
  const navPermissions = makeNavBtn("sec-permissions", [
    "M12 2 4 5v6q0 7 8 11 8-4 8-11V5Z",
    "m8.5 11.5 2.5 2.5 4.5-5",
  ]);
  const infoCircle = document.createElementNS("http://www.w3.org/2000/svg", "circle");
  infoCircle.setAttribute("cx", "12");
  infoCircle.setAttribute("cy", "12");
  infoCircle.setAttribute("r", "10");
  const navUpdates = makeNavBtn("sec-updates", ["M12 16v-4", "M12 8h.01"], infoCircle);

  const nav = el(
    "nav",
    "",
    navGeneral.btn,
    navWindow.btn,
    navShortcuts.btn,
    navCapture.btn,
    navLibrary.btn,
    navTranslate.btn,
    navPermissions.btn,
    navUpdates.btn,
  );
  nav.setAttribute("aria-label", "Settings sections");

  // --- Section 1: General ---
  const themeSelect = el("select");
  const optThemeSys = el("option"); optThemeSys.value = "system";
  const optThemeLight = el("option"); optThemeLight.value = "light";
  const optThemeDark = el("option"); optThemeDark.value = "dark";
  themeSelect.append(optThemeSys, optThemeLight, optThemeDark);
  themeSelect.onchange = () => handlers.onThemeChange(themeSelect.value as ThemeMode);

  const langSelect = el("select");
  const optLangSys = el("option"); optLangSys.value = "system";
  const optLangZh = el("option", "", "简体中文"); optLangZh.value = "zh-CN";
  const optLangEn = el("option", "", "English"); optLangEn.value = "en";
  langSelect.append(optLangSys, optLangZh, optLangEn);
  langSelect.onchange = () => handlers.onLanguageChange(langSelect.value);

  const secGeneralTitle = el("h2", "");
  const themeLabel = el("div", "");
  const themeDesc = el("p", "");
  const langLabel = el("div", "");
  const langDesc = el("p", "");
  const resetLabel = el("div", "");
  const resetDesc = el("p", "");
  const resetAllBtn = el("button", "kit-btn");
  resetAllBtn.type = "button";
  let confirmTimer: number | undefined;
  const disarmReset = () => {
    window.clearTimeout(confirmTimer);
    confirmTimer = undefined;
    resetAllBtn.classList.remove("danger");
    resetAllBtn.textContent = t("resetAllBtn");
  };
  resetAllBtn.onblur = disarmReset;
  resetAllBtn.onclick = async () => {
    if (confirmTimer === undefined) {
      resetAllBtn.classList.add("danger");
      resetAllBtn.textContent = t("resetConfirm");
      confirmTimer = window.setTimeout(disarmReset, 4000);
      return;
    }
    disarmReset();
    resetAllBtn.disabled = true;
    try {
      stopRecording(true);
      await handlers.onResetAll();
      apiKeyInput.value = "";
      showToast(t("saved"));
    } catch (err) {
      showToast(t("actionFailed", { msg: String(err) }));
    } finally {
      resetAllBtn.disabled = false;
    }
  };
  const secGeneral = el(
    "section",
    "",
    secGeneralTitle,
    el(
      "div",
      "kit-group",
      el("div", "kit-row", el("div", "", themeLabel, themeDesc), selectWrap(themeSelect)),
      el("div", "kit-row", el("div", "", langLabel, langDesc), selectWrap(langSelect)),
      el("div", "kit-row", el("div", "", resetLabel, resetDesc), resetAllBtn),
    ),
  );
  secGeneral.id = "sec-general";

  // --- Section 2: Window & Launch ---
  const headerSelect = el("select");
  const optHeaderStd = el("option"); optHeaderStd.value = "standard";
  const optHeaderCmp = el("option"); optHeaderCmp.value = "compact";
  headerSelect.append(optHeaderStd, optHeaderCmp);
  headerSelect.onchange = () => handlers.onHeaderChange(headerSelect.value as HeaderStyle);

  const sizeVal = el("p", "mono kit-value", "960 × 680");
  const resetWinBtn = el("button", "kit-btn", "");
  resetWinBtn.type = "button";
  resetWinBtn.onclick = handlers.onResetWindow;

  const traySelect = el("select");
  const optTray = el("option"); optTray.value = "tray";
  const optQuit = el("option"); optQuit.value = "quit";
  traySelect.append(optTray, optQuit);
  traySelect.onchange = () => handlers.onTrayChange(traySelect.value === "tray");

  const loginToggle = switchInput("Launch at login");
  loginToggle.onchange = () => handlers.onLoginChange(loginToggle.checked);

  const secWindowTitle = el("h2", "");
  const headerLabel = el("div", "");
  const headerDesc = el("p", "");
  const sizeLabel = el("div", "");
  const closeLabel = el("div", "");
  const closeDesc = el("p", "");
  const loginLabel = el("div", "");
  const loginDesc = el("p", "");

  const secWindow = el(
    "section",
    "",
    secWindowTitle,
    el(
      "div",
      "kit-group",
      el("div", "kit-row", el("div", "", headerLabel, headerDesc), selectWrap(headerSelect)),
      el("div", "kit-row", el("div", "", sizeLabel, sizeVal), resetWinBtn),
      el("div", "kit-row", el("div", "", closeLabel, closeDesc), selectWrap(traySelect)),
      el("div", "kit-row", el("div", "", loginLabel, loginDesc), loginToggle),
    ),
  );
  secWindow.id = "sec-window";

  // --- Section 3: Shortcuts ---
  const formatModifierPreview = (e: Pick<KeyboardEvent, "ctrlKey" | "altKey" | "shiftKey" | "metaKey">) => {
    const parts = isMacPlatform()
      ? [e.ctrlKey && "⌃", e.altKey && "⌥", e.shiftKey && "⇧", e.metaKey && "⌘"]
      : [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Win"];
    const active = parts.filter(Boolean);
    return active.length ? `${active.join(" ")} …` : null;
  };

  const stopRecording = (resume: boolean) => {
    if (!recordingAction) return;
    recordingAction = null;
    recordingPreview = null;
    recordingController?.abort();
    recordingController = null;
    if (resume) handlers.onShortcutRecording(false);
    if (lastBackend) renderShortcuts(lastBackend);
  };

  const startRecording = (action: ShortcutAction, keyBtn: HTMLButtonElement) => {
    const wasRecording = recordingAction !== null;
    recordingAction = action;
    recordingPreview = null;
    shortcutFeedback.delete(action);
    if (!wasRecording) {
      handlers.onShortcutRecording(true);
      const ac = new AbortController();
      recordingController = ac;
      const { signal } = ac;
      window.addEventListener("keydown", onKeyDown, { capture: true, signal });
      window.addEventListener("keyup", onKeyUp, { capture: true, signal });
      window.addEventListener("blur", () => stopRecording(true), { signal });
      document.addEventListener(
        "pointerdown",
        (ev) => {
          const target = ev.target as Node | null;
          if (!target || !scRows.some((r) => r.keyBtn.contains(target))) {
            stopRecording(true);
          }
        },
        { capture: true, signal },
      );
    }
    if (lastBackend) renderShortcuts(lastBackend);
    keyBtn.focus();
  };

  const makeShortcutRow = (action: ShortcutAction) => {
    const label = el("div", "");
    const desc = el("p", "");
    const keyBtn = el("button", "kit-recorder");
    keyBtn.type = "button";
    keyBtn.onclick = () => {
      if (recordingAction === action) {
        stopRecording(true);
      } else {
        startRecording(action, keyBtn);
      }
    };

    const optRestore = el("option"); optRestore.value = "restore";
    const optClear = el("option"); optClear.value = "clear";
    const more = kitMoreMenu(
      () => [
        { label: optRestore.textContent || "", value: "restore" },
        { label: optClear.textContent || "", value: "clear" },
      ],
      (cmd) => {
        stopRecording(!cmd);
        if (cmd === "restore") {
          void handlers.onRestoreShortcut(action).then(
            () => { shortcutFeedback.delete(action); },
            (err) => handleShortcutErr(action, err),
          );
        } else if (cmd === "clear") {
          void handlers.onSetShortcut(action, "").then(
            () => { shortcutFeedback.delete(action); },
            (err) => handleShortcutErr(action, err),
          );
        }
      },
      action,
    );
    const actions = el("div", "kit-actions", keyBtn, more);
    const status = el("p", "kit-status");
    status.hidden = true;
    const row = el(
      "div",
      "kit-row kit-binding",
      el("div", "", label, desc),
      actions,
      status,
    );
    return { action, label, desc, actions, keyBtn, optRestore, optClear, status, row };
  };

  const handleShortcutErr = (action: ShortcutAction, err: unknown) => {
    const raw = String(err);
    let text = raw;
    if (raw.includes("conflict:self")) text = t("shortcutSelfConflict");
    else if (raw.startsWith("conflict:")) text = t("shortcutConflictReason", { reason: raw.slice(9) });
    else if (raw.includes("conflict")) text = t("shortcutConflict");
    shortcutFeedback.set(action, { tone: "warn", text });
    if (lastBackend) renderShortcuts(lastBackend);
  };

  const scCapture = makeShortcutRow("capture");
  const scPin = makeShortcutRow("pin");
  const scRestore = makeShortcutRow("restore");
  const scRows = [scCapture, scPin, scRestore];

  const autoFallbackToggle = switchInput("Auto fallback");
  autoFallbackToggle.onchange = () => handlers.onAutoFallbackChange(autoFallbackToggle.checked);
  const autoFallbackLabel = el("div", "");
  const autoFallbackDesc = el("p", "");

  const secShortcutsTitle = el("h2", "");
  const secShortcuts = el(
    "section",
    "",
    secShortcutsTitle,
    el(
      "div",
      "kit-group",
      scCapture.row,
      scPin.row,
      scRestore.row,
      el("div", "kit-row", el("div", "", autoFallbackLabel, autoFallbackDesc), autoFallbackToggle),
    ),
  );
  secShortcuts.id = "sec-shortcuts";

  const onKeyDown = (e: KeyboardEvent) => {
    if (!recordingAction || !dialog.open) return;
    e.preventDefault();
    e.stopPropagation();
    const recorded = keyboardEventToShortcut(e);
    if (recorded.cancelled) {
      stopRecording(true);
      return;
    }
    if (recorded.preview) {
      recordingPreview = recorded.preview;
      if (lastBackend) renderShortcuts(lastBackend);
      return;
    }
    if (recorded.errorCode || !recorded.shortcut) {
      const target = recordingAction;
      shortcutFeedback.set(target, {
        tone: "warn",
        text: t(recorded.errorCode === "escape" ? "shortcutErrorEscape" : "shortcutErrorInvalid"),
      });
      stopRecording(true);
      return;
    }
    const target = recordingAction;
    stopRecording(false);
    void handlers.onSetShortcut(target, recorded.shortcut).then(
      () => { shortcutFeedback.delete(target); },
      (err) => handleShortcutErr(target, err),
    );
  };

  const onKeyUp = (e: KeyboardEvent) => {
    if (!recordingAction || !dialog.open) return;
    const nextPreview = formatModifierPreview(e);
    if (nextPreview !== recordingPreview) {
      recordingPreview = nextPreview;
      if (lastBackend) renderShortcuts(lastBackend);
    }
  };

  // --- Section 4: Capture & Recording + Section 5: Library & Retention ---
  const storageOverviewLabel = el("div", "");
  const storageOverviewDesc = el("p", "");
  const poolImagesRowLabel = el("span", "sance-storage-name");
  const poolImagesRowVal = el("span", "sance-storage-val mono kit-value", "—");
  const poolRecsRowLabel = el("span", "sance-storage-name");
  const poolRecsRowVal = el("span", "sance-storage-val mono kit-value", "—");
  const poolSavedRowLabel = el("span", "sance-storage-name");
  const poolSavedRowVal = el("span", "sance-storage-val mono kit-value", "—");
  const storageGrid = el(
    "div",
    "sance-storage-grid",
    el("div", "sance-storage-line", poolImagesRowLabel, poolImagesRowVal),
    el("div", "sance-storage-line", poolRecsRowLabel, poolRecsRowVal),
    el("div", "sance-storage-line", poolSavedRowLabel, poolSavedRowVal),
  );
  const openDirBtn = el("button", "kit-btn", "");
  openDirBtn.type = "button";
  openDirBtn.onclick = () => handlers.onOpenLibraryDir();
  const clearBtn = el("button", "kit-btn", "");
  clearBtn.type = "button";
  clearBtn.onclick = handlers.onClearUnpinned;
  const storageActions = el("div", "sance-storage-actions", openDirBtn, clearBtn);

  const imgDaysSelect = el("select");
  const optImgDays1 = el("option"); optImgDays1.value = "1";
  const optImgDays3 = el("option"); optImgDays3.value = "3";
  const optImgDays7 = el("option"); optImgDays7.value = "7";
  const optImgDays30 = el("option"); optImgDays30.value = "30";
  const optImgDaysNever = el("option"); optImgDaysNever.value = "0";
  imgDaysSelect.append(optImgDays1, optImgDays3, optImgDays7, optImgDays30, optImgDaysNever);

  const imgItemsSelect = el("select");
  const imgItemOptions = [50, 100, 200, 500, 1000, 0].map((v) => {
    const opt = el("option");
    opt.value = String(v);
    imgItemsSelect.append(opt);
    return { v, opt };
  });

  const imgBytesSelect = el("select");
  for (const mb of [100, 200, 500, 1024, 2048]) {
    const opt = el("option", "", mb >= 1024 ? `${mb / 1024} GB` : `${mb} MB`);
    opt.value = String(mb);
    imgBytesSelect.append(opt);
  }

  const recDaysSelect = el("select");
  const optRecDays1 = el("option"); optRecDays1.value = "1";
  const optRecDays3 = el("option"); optRecDays3.value = "3";
  const optRecDays7 = el("option"); optRecDays7.value = "7";
  const optRecDays30 = el("option"); optRecDays30.value = "30";
  const optRecDaysNever = el("option"); optRecDaysNever.value = "0";
  recDaysSelect.append(optRecDays1, optRecDays3, optRecDays7, optRecDays30, optRecDaysNever);

  const recItemsSelect = el("select");
  const recItemOptions = [10, 20, 50, 100, 200, 0].map((v) => {
    const opt = el("option");
    opt.value = String(v);
    recItemsSelect.append(opt);
    return { v, opt };
  });

  const recBytesSelect = el("select");
  for (const mb of [250, 500, 1024, 2048, 5120]) {
    const opt = el("option", "", mb >= 1024 ? `${mb / 1024} GB` : `${mb} MB`);
    opt.value = String(mb);
    recBytesSelect.append(opt);
  }

  const poolControls = [
    imgDaysSelect,
    imgItemsSelect,
    imgBytesSelect,
    recDaysSelect,
    recItemsSelect,
    recBytesSelect,
  ];

  const renderStorageAndPools = () => {
    const policy = lastBackend?.retention_policy ?? lastLibrary?.retention_policy;
    if (policy) {
      setSelectNumeric(imgDaysSelect, policy.images.days ?? 0, "7");
      setSelectNumeric(imgItemsSelect, policy.images.max_items ?? 0, "200");
      setSelectNumeric(imgBytesSelect, Math.round(policy.images.max_bytes / MIB), "200");
      setSelectNumeric(recDaysSelect, policy.recordings.days ?? 0, "3");
      setSelectNumeric(recItemsSelect, policy.recordings.max_items ?? 0, "20");
      setSelectNumeric(recBytesSelect, Math.round(policy.recordings.max_bytes / MIB), "500");
    }

    if (lastLibrary && policy) {
      poolImagesRowVal.textContent = t("storagePoolUsage", {
        used: formatBytes(lastLibrary.image_bytes) || "0 B",
        limit: formatBytes(policy.images.max_bytes) || "0 B",
        count: lastLibrary.image_count,
      });
      poolRecsRowVal.textContent = t("storagePoolUsage", {
        used: formatBytes(lastLibrary.recording_bytes) || "0 B",
        limit: formatBytes(policy.recordings.max_bytes) || "0 B",
        count: lastLibrary.recording_count,
      });
      poolSavedRowVal.textContent = t("storageSavedUsage", {
        used: formatBytes(lastLibrary.saved_bytes) || "0 B",
        count: lastLibrary.saved_count,
      });
    } else if (policy) {
      poolImagesRowVal.textContent = `— / ${formatBytes(policy.images.max_bytes) || "0 B"}`;
      poolRecsRowVal.textContent = `— / ${formatBytes(policy.recordings.max_bytes) || "0 B"}`;
      poolSavedRowVal.textContent = "—";
    } else {
      poolImagesRowVal.textContent = "—";
      poolRecsRowVal.textContent = "—";
      poolSavedRowVal.textContent = "—";
    }
  };

  const commitPools = () => {
    if (!lastBackend) return;
    const base = lastBackend.retention_policy;
    const next: RetentionPolicy = {
      images: {
        days: Number(imgDaysSelect.value) > 0 ? Number(imgDaysSelect.value) : null,
        max_items: Number(imgItemsSelect.value) > 0 ? Number(imgItemsSelect.value) : null,
        max_bytes: (Number(imgBytesSelect.value) || Math.round(base.images.max_bytes / MIB)) * MIB,
      },
      recordings: {
        days: Number(recDaysSelect.value) > 0 ? Number(recDaysSelect.value) : null,
        max_items: Number(recItemsSelect.value) > 0 ? Number(recItemsSelect.value) : null,
        max_bytes: (Number(recBytesSelect.value) || Math.round(base.recordings.max_bytes / MIB)) * MIB,
      },
    };
    poolControls.forEach((c) => { c.disabled = true; });
    void handlers
      .onRetentionPoolsChange(next)
      .then(
        () => showToast(t("saved")),
        (err) => {
          renderStorageAndPools();
          showToast(t("actionFailed", { msg: String(err) }));
        },
      )
      .finally(() => {
        poolControls.forEach((c) => { c.disabled = false; });
      });
  };

  for (const ctrl of poolControls) ctrl.onchange = commitPools;

  // Recording preferences controls (in sec-capture)
  const recSectionHeading = el("h3", "sance-pool-heading");
  const recFormatSelect = el("select");
  const optFmtMp4 = el("option"); optFmtMp4.value = "mp4";
  const optFmtGif = el("option"); optFmtGif.value = "gif";
  recFormatSelect.append(optFmtMp4, optFmtGif);

  const recFpsSelect = el("select");
  const recQualitySelect = el("select");
  const optQualCompact = el("option"); optQualCompact.value = "compact";
  const optQualStandard = el("option"); optQualStandard.value = "standard";
  const optQualHigh = el("option"); optQualHigh.value = "high";
  recQualitySelect.append(optQualCompact, optQualStandard, optQualHigh);

  const recCursorToggle = switchInput("Show cursor");

  const recPostSelect = el("select");
  const optPostOpen = el("option"); optPostOpen.value = "open_library";
  const optPostCopyOpen = el("option"); optPostCopyOpen.value = "copy_and_open";
  const optPostCopy = el("option"); optPostCopy.value = "copy_file";
  const optPostLib = el("option"); optPostLib.value = "library_only";
  recPostSelect.append(optPostOpen, optPostCopyOpen, optPostCopy, optPostLib);

  const recControls = [recFormatSelect, recFpsSelect, recQualitySelect, recCursorToggle, recPostSelect];
  const recFormatLabel = el("div", "");
  const recFormatDesc = el("p", "");
  const recFpsLabel = el("div", "");
  const recFpsDesc = el("p", "");
  const recQualityLabel = el("div", "");
  const recQualityDesc = el("p", "");
  const recCursorLabel = el("div", "");
  const recCursorDesc = el("p", "");
  const recPostLabel = el("div", "");
  const recPostDesc = el("p", "");

  const populateFpsOptions = (fmt: "mp4" | "gif", supports60: boolean, selectedFps: number) => {
    const items: Array<{ val: number; label: string }> =
      fmt === "gif"
        ? [
            { val: 10, label: t("recFps10") },
            { val: 15, label: t("recFps15Rec") },
            { val: 20, label: t("recFps20") },
          ]
        : [
            { val: 15, label: t("recFps15") },
            { val: 24, label: t("recFps24") },
            { val: 30, label: t("recFps30") },
            ...(supports60 ? [{ val: 60, label: t("recFps60") }] : []),
          ];
    recFpsSelect.replaceChildren();
    for (const item of items) {
      const opt = el("option", "", item.label);
      opt.value = String(item.val);
      recFpsSelect.append(opt);
    }
    const valid = items.some((i) => i.val === selectedFps)
      ? selectedFps
      : fmt === "gif"
        ? 15
        : 30;
    recFpsSelect.value = String(valid);
  };

  const populateQualityOptions = (fmt: "mp4" | "gif", selected: RecordingPrefs["quality"]) => {
    optQualCompact.textContent = fmt === "gif" ? t("recQualityGifCompact") : t("recQualityMp4Compact");
    optQualStandard.textContent = fmt === "gif" ? t("recQualityGifStandard") : t("recQualityMp4Standard");
    optQualHigh.textContent = fmt === "gif" ? t("recQualityGifHigh") : t("recQualityMp4High");
    recQualitySelect.value =
      selected === "compact" || selected === "high" ? selected : "standard";
  };

  const recFpsRow = el("div", "kit-row", el("div", "", recFpsLabel, recFpsDesc), selectWrap(recFpsSelect));
  const recQualityRow = el(
    "div",
    "kit-row",
    el("div", "", recQualityLabel, recQualityDesc),
    selectWrap(recQualitySelect),
  );

  const renderRecordingPrefs = () => {
    if (!lastBackend) return;
    const rec = lastBackend.recording;
    const fmt = rec.format === "gif" ? "gif" : "mp4";
    recFormatSelect.value = fmt;
    populateFpsOptions(fmt, lastBackend.supports_60fps, rec.fps);
    populateQualityOptions(fmt, rec.quality);
    recCursorToggle.checked = Boolean(rec.show_cursor);
    recPostSelect.value = rec.post_action || "open_library";
  };

  const commitRecordingPrefs = (changedCtrl?: HTMLElement) => {
    if (!lastBackend) return;
    const fmt = recFormatSelect.value === "gif" ? "gif" : "mp4";
    const supports60 = lastBackend.supports_60fps;
    const quality =
      recQualitySelect.value === "compact" || recQualitySelect.value === "high"
        ? recQualitySelect.value
        : "standard";
    if (changedCtrl === recFormatSelect) {
      populateFpsOptions(fmt, supports60, fmt === "gif" ? 15 : 30);
      populateQualityOptions(fmt, quality);
      syncKitSelects(dialog);
    }
    const fps = Number(recFpsSelect.value) || (fmt === "gif" ? 15 : 30);
    const next: RecordingPrefs = {
      format: fmt,
      fps,
      quality,
      show_cursor: recCursorToggle.checked,
      post_action: recPostSelect.value as RecordingPrefs["post_action"],
    };
    recControls.forEach((c) => { c.disabled = true; });
    void handlers
      .onRecordingPrefsChange(next)
      .then(
        () => showToast(t("saved")),
        (err) => {
          renderRecordingPrefs();
          showToast(t("actionFailed", { msg: String(err) }));
        },
      )
      .finally(() => {
        recControls.forEach((c) => { c.disabled = false; });
      });
  };

  for (const ctrl of recControls) ctrl.onchange = () => commitRecordingPrefs(ctrl);

  const controlSnapToggle = switchInput("UI element snapping");
  controlSnapToggle.onchange = () => handlers.onControlSnapChange(controlSnapToggle.checked);

  const FRAME_PRESETS = [
    { hex: "#C7A96B", key: "colorPresetGold" },
    { hex: "#6EA5A3", key: "colorPresetCeladon" },
    { hex: "#C84B31", key: "colorPresetCinnabar" },
    { hex: "#3D6388", key: "colorPresetIndigo" },
    { hex: "#5E9C76", key: "colorPresetMalachite" },
    { hex: "#E5E7EB", key: "colorPresetPorcelain" },
  ] as const;

  const frameColorInput = el("input", "sance-color-input mono");
  frameColorInput.type = "text";
  frameColorInput.placeholder = "#C7A96B";
  frameColorInput.setAttribute("autocomplete", "off");
  frameColorInput.setAttribute("spellcheck", "false");

  const frameColorPicker = el("input", "sance-color-native");
  frameColorPicker.type = "color";
  const frameColorChip = el("span", "sance-color-chip");
  const frameColorPickerWrap = el("label", "sance-color-picker-btn", frameColorChip, frameColorPicker);

  const commitFrameColor = (raw: string) => {
    void handlers.onCaptureFrameColorChange(raw).then(
      () => showToast(t("saved")),
      () => showToast(t("invalidColor")),
    );
  };

  frameColorPicker.onchange = () => commitFrameColor(frameColorPicker.value);
  frameColorInput.onkeydown = (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      commitFrameColor(frameColorInput.value);
    }
  };
  frameColorInput.onblur = () => {
    const val = frameColorInput.value.trim();
    if (!val) return;
    if (val.toUpperCase() !== (lastBackend?.capture_frame_color ?? "#C7A96B").toUpperCase()) {
      commitFrameColor(val);
    }
  };

  const presetBtns = FRAME_PRESETS.map((preset) => {
    const btn = el("button", "sance-swatch-btn");
    btn.type = "button";
    btn.style.backgroundColor = preset.hex;
    btn.dataset.hex = preset.hex;
    btn.onclick = () => commitFrameColor(preset.hex);
    return { btn, preset };
  });

  const frameColorSwatches = el("div", "sance-color-swatches", ...presetBtns.map((p) => p.btn));
  const frameColorField = el("div", "sance-color-field", frameColorPickerWrap, frameColorInput);
  const frameColorControl = el("div", "sance-color-control", frameColorSwatches, frameColorField);
  const frameColorLabel = el("div", "");
  const frameColorDesc = el("p", "");

  const accStatusText = el("span", "sance-warn-text");
  const accOpenBtn = el("button", "kit-btn ghost sance-link-btn", "");
  accOpenBtn.type = "button";
  accOpenBtn.onclick = () => {
    if (!permissionsRemoved) navPermissions.btn.click();
  };
  const accStatusRow = el("div", "sance-row-status", accStatusText, el("span", "", "·"), accOpenBtn);
  accStatusRow.hidden = true;

  const secCaptureTitle = el("h2", "");
  const secLibraryTitle = el("h2", "");
  const poolImagesHeading = el("h3", "sance-pool-heading");
  const poolRecordingsHeading = el("h3", "sance-pool-heading");
  const imgDaysLabel = el("div", "");
  const imgDaysDesc = el("p", "");
  const imgItemsLabel = el("div", "");
  const imgItemsDesc = el("p", "");
  const imgBytesLabel = el("div", "");
  const imgBytesDesc = el("p", "");
  const recDaysLabel = el("div", "");
  const recDaysDesc = el("p", "");
  const recItemsLabel = el("div", "");
  const recItemsDesc = el("p", "");
  const recBytesLabel = el("div", "");
  const recBytesDesc = el("p", "");
  const snapLabel = el("div", "");
  const snapDesc = el("p", "");

  const redactLabel = el("div", "");
  const redactDesc = el("p", "");
  const strengthLabel = el("div", "");
  const strengthDesc = el("p", "");
  const rememberLabel = el("div", "");
  const rememberDesc = el("p", "");
  const remember = switchInput(t("rememberTools"));
  const redact = el("select");
  const redactStyles = [
    { value: "1", key: "redactFrost" },
    { value: "0", key: "redactMosaic" },
    { value: "2", key: "redactSolid" },
  ] as const;
  redactStyles.forEach((item) => {
    const option = el("option");
    option.value = item.value;
    redact.append(option);
  });
  const strength = el("input");
  Object.assign(strength, { type: "range", min: "5", max: "100", step: "1", value: "32" });
  const percent = el("span", "mono kit-value", "32%");
  strength.oninput = () => { percent.textContent = strength.value + "%"; };
  const saveTools = async () => {
    if (!lastBackend) return;
    const controls = [remember, redact, strength];
    controls.forEach((control) => { control.disabled = true; });
    try {
      await handlers.onCapturePrefsChange({
        ...lastBackend,
        remember_capture_tools: remember.checked,
        default_redact_style: Number(redact.value),
        default_redact_strength: Number(strength.value) / 100,
      });
    } catch (err) {
      renderTools(lastBackend);
      showToast(t("actionFailed", { msg: String(err) }));
    } finally {
      controls.forEach((control) => { control.disabled = false; });
    }
  };
  const renderTools = (tools: CaptureTools) => {
    remember.checked = tools.remember_capture_tools;
    redact.value = String(tools.default_redact_style);
    strength.value = String(Math.round(tools.default_redact_strength * 100));
    percent.textContent = strength.value + "%";
  };
  remember.onchange = redact.onchange = strength.onchange = saveTools;

  const secCapture = el(
    "section",
    "",
    secCaptureTitle,
    el(
      "div",
      "kit-group",
      el("div", "kit-row", el("div", "", frameColorLabel, frameColorDesc), frameColorControl),
      el("div", "kit-row", el("div", "", redactLabel, redactDesc), selectWrap(redact)),
      el("div", "kit-row", el("div", "", strengthLabel, strengthDesc), el("div", "sance-strength", strength, percent)),
      el("div", "kit-row", el("div", "", rememberLabel, rememberDesc), remember),
      el("div", "kit-row sance-row-status-host", el("div", "", snapLabel, snapDesc), controlSnapToggle, accStatusRow),
    ),
    recSectionHeading,
    el(
      "div",
      "kit-group",
      el("div", "kit-row", el("div", "", recFormatLabel, recFormatDesc), selectWrap(recFormatSelect)),
      recFpsRow,
      recQualityRow,
      el("div", "kit-row", el("div", "", recCursorLabel, recCursorDesc), recCursorToggle),
      el("div", "kit-row", el("div", "", recPostLabel, recPostDesc), selectWrap(recPostSelect)),
    ),
  );
  secCapture.id = "sec-capture";

  const secLibrary = el(
    "section",
    "",
    secLibraryTitle,
    el(
      "div",
      "kit-group",
      el(
        "div",
        "kit-row sance-row-stack sance-storage-overview",
        el("div", "", storageOverviewLabel, storageOverviewDesc),
        storageGrid,
        storageActions,
      ),
    ),
    poolImagesHeading,
    el(
      "div",
      "kit-group",
      el("div", "kit-row", el("div", "", imgDaysLabel, imgDaysDesc), selectWrap(imgDaysSelect)),
      el("div", "kit-row", el("div", "", imgItemsLabel, imgItemsDesc), selectWrap(imgItemsSelect)),
      el("div", "kit-row", el("div", "", imgBytesLabel, imgBytesDesc), selectWrap(imgBytesSelect)),
    ),
    poolRecordingsHeading,
    el(
      "div",
      "kit-group",
      el("div", "kit-row", el("div", "", recDaysLabel, recDaysDesc), selectWrap(recDaysSelect)),
      el("div", "kit-row", el("div", "", recItemsLabel, recItemsDesc), selectWrap(recItemsSelect)),
      el("div", "kit-row", el("div", "", recBytesLabel, recBytesDesc), selectWrap(recBytesSelect)),
    ),
  );
  secLibrary.id = "sec-library";

  // --- Section 5: Translation ---
  const freeChainToggle = switchInput("Free fallback chain");

  const chainListEl = el("div", "sance-chain-list");
  const chainNoteEl = el("p", "sance-chain-note");
  const chainRow = el("div", "kit-row sance-row-stack sance-chain-row", chainListEl, chainNoteEl);

  const prioritySelect = el("select");
  const optPrioAuto = el("option"); optPrioAuto.value = "auto";
  const optPrioMyMemory = el("option"); optPrioMyMemory.value = "prefer_mymemory";
  const optPrioCustom = el("option"); optPrioCustom.value = "prefer_custom";
  prioritySelect.append(optPrioAuto, optPrioMyMemory, optPrioCustom);

  const renderTranslateChain = () => {
    const chain = lastBackend?.translate_chain ?? [];
    chainListEl.replaceChildren();
    if (!chain.length) {
      chainListEl.append(el("span", "lib-muted", t("translateChainEmpty")));
      return;
    }
    chain.forEach((step, idx) => {
      if (idx > 0) {
        chainListEl.append(el("span", "sance-chain-arrow", "→"));
      }
      const chip = el(
        "span",
        "sance-chain-chip",
        el("span", "sance-chain-num mono kit-value", String(idx + 1)),
        el("span", "sance-chain-name", providerLabel(t, step.id)),
      );
      if (step.cooldown_secs > 0) {
        const mins = Math.max(1, Math.ceil(step.cooldown_secs / 60));
        const pill = el("span", "kit-badge sance-chain-cooldown", t("translateCooling", { mins }));
        pill.dataset.tone = "warn";
        chip.append(pill);
      }
      chainListEl.append(chip);
    });
  };

  const targetLangSelect = el("select");
  const optLangAuto = el("option"); optLangAuto.value = "auto";
  const optTargetZh = el("option"); optTargetZh.value = "zh-CN";
  const optTargetEn = el("option"); optTargetEn.value = "en";
  const optTargetJa = el("option"); optTargetJa.value = "ja";
  const optTargetKo = el("option"); optTargetKo.value = "ko";
  targetLangSelect.append(optLangAuto, optTargetZh, optTargetEn, optTargetJa, optTargetKo);

  const libreInput = el("input", "sance-input mono");
  libreInput.type = "url";
  libreInput.setAttribute("autocomplete", "off");
  const saveLibreBtn = el("button", "kit-btn", "");
  saveLibreBtn.type = "button";

  const customKindSelect = el("select");
  const optCustomNone = el("option"); optCustomNone.value = "none";
  const optCustomOai = el("option"); optCustomOai.value = "open_ai_compatible";
  const optCustomDeepl = el("option"); optCustomDeepl.value = "deepl";
  customKindSelect.append(optCustomNone, optCustomOai, optCustomDeepl);

  const endpointInput = el("input", "sance-input mono");
  endpointInput.type = "url";
  endpointInput.setAttribute("autocomplete", "off");
  const endpointRow = el("div", "kit-row sance-row-stack");
  const endpointLabel = el("div", "");
  const endpointDesc = el("p", "");
  const saveTransBtn = el("button", "kit-btn", "");
  saveTransBtn.type = "button";

  const modelInput = el("input", "sance-input mono");
  modelInput.type = "text";
  modelInput.placeholder = "gpt-4o-mini";
  modelInput.setAttribute("autocomplete", "off");
  modelInput.setAttribute("spellcheck", "false");
  const modelLabel = el("div", "");
  const modelDesc = el("p", "");
  const modelRow = el("div", "kit-row", el("div", "", modelLabel, modelDesc), modelInput);

  const apiKeyInput = el("input", "sance-input mono");
  apiKeyInput.type = "password";
  apiKeyInput.setAttribute("autocomplete", "new-password");
  const apiKeyLabel = el("div", "");
  const apiKeyStatus = el("p", "");
  const saveKeyBtn = el("button", "kit-btn", "");
  saveKeyBtn.type = "button";
  const clearKeyBtn = el("button", "kit-btn danger", "");
  clearKeyBtn.type = "button";
  clearKeyBtn.hidden = true;
  const apiKeyRow = el(
    "div",
    "kit-row sance-row-stack",
    el("div", "", apiKeyLabel, apiKeyStatus),
    el("div", "sance-inline-field", apiKeyInput, saveKeyBtn, clearKeyBtn),
  );

  const saveTranslate = () => {
    void handlers
      .onSaveTranslate(
        freeChainToggle.checked,
        customKindSelect.value as CustomTranslateKind,
        endpointInput.value.trim(),
        libreInput.value.trim(),
        targetLangSelect.value,
        (prioritySelect.value || "auto") as TranslatePriority,
        modelInput.value.trim(),
      )
      .then(
        () => showToast(t("saved")),
        (err) => {
          renderDirty = true;
          flushRender();
          const raw = String(err);
          showToast(
            raw.includes("invalid_endpoint")
              ? t("invalidEndpoint")
              : raw.includes("invalid_model")
                ? t("invalidModel")
                : t("actionFailed", { msg: raw }),
          );
        },
      );
  };

  freeChainToggle.onchange = saveTranslate;
  prioritySelect.onchange = saveTranslate;
  targetLangSelect.onchange = saveTranslate;
  saveLibreBtn.onclick = saveTranslate;
  libreInput.onkeydown = (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      saveTranslate();
    }
  };
  customKindSelect.onchange = () => {
    const showCustom = customKindSelect.value !== "none";
    const showModel = customKindSelect.value === "open_ai_compatible";
    endpointRow.hidden = !showCustom;
    modelRow.hidden = !showModel;
    apiKeyRow.hidden = !showCustom;
    saveTranslate();
  };
  saveTransBtn.onclick = saveTranslate;
  endpointInput.onkeydown = (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      saveTranslate();
    }
  };
  modelInput.onkeydown = (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      saveTranslate();
    }
  };
  modelInput.onblur = () => {
    if (!lastBackend || lastBackend.translate.custom_kind !== "open_ai_compatible") return;
    const val = modelInput.value.trim();
    const prev = (lastBackend.translate.custom_model ?? "").trim();
    if (val !== prev) saveTranslate();
  };

  const commitApiKey = (value: string, clearing: boolean) => {
    saveKeyBtn.disabled = true;
    clearKeyBtn.disabled = true;
    void handlers.onSaveApiKey(value).then(
      () => {
        apiKeyInput.value = "";
        showToast(clearing ? t("keyCleared") : t("keySaved"));
      },
      (err) => showToast(t("actionFailed", { msg: String(err) })),
    ).finally(() => {
      saveKeyBtn.disabled = false;
      clearKeyBtn.disabled = false;
    });
  };
  saveKeyBtn.onclick = () => {
    const val = apiKeyInput.value.trim();
    if (!val) return;
    commitApiKey(val, false);
  };
  apiKeyInput.onkeydown = (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      const val = apiKeyInput.value.trim();
      if (val) commitApiKey(val, false);
    }
  };
  clearKeyBtn.onclick = () => commitApiKey("", true);

  endpointRow.append(
    el("div", "", endpointLabel, endpointDesc),
    el("div", "sance-inline-field", endpointInput, saveTransBtn),
  );

  const secTransTitle = el("h2", "");
  const freeLabel = el("div", "");
  const freeDesc = el("p", "");
  const priorityLabel = el("div", "");
  const priorityDesc = el("p", "");
  const targetLangLabel = el("div", "");
  const targetLangDesc = el("p", "");
  const libreLabel = el("div", "");
  const libreDesc = el("p", "");
  const customLabel = el("div", "");
  const customDesc = el("p", "");

  const secTranslate = el(
    "section",
    "",
    secTransTitle,
    el(
      "div",
      "kit-group",
      el("div", "kit-row", el("div", "", freeLabel, freeDesc), freeChainToggle),
      chainRow,
      el("div", "kit-row", el("div", "", priorityLabel, priorityDesc), selectWrap(prioritySelect)),
      el("div", "kit-row", el("div", "", targetLangLabel, targetLangDesc), selectWrap(targetLangSelect)),
      el(
        "div",
        "kit-row sance-row-stack",
        el("div", "", libreLabel, libreDesc),
        el("div", "sance-inline-field", libreInput, saveLibreBtn),
      ),
      el("div", "kit-row", el("div", "", customLabel, customDesc), selectWrap(customKindSelect)),
      endpointRow,
      modelRow,
      apiKeyRow,
    ),
  );
  secTranslate.id = "sec-translate";

  // --- Section 6: Permissions ---
  const secPermissionsTitleText = el("span", "");
  const permCheckBtn = el("button", "kit-btn ghost", "");
  permCheckBtn.id = "checkPermissions";
  permCheckBtn.type = "button";
  const secPermissionsTitle = el("h2", "", secPermissionsTitleText, permCheckBtn);

  const makePermRow = (key: "screen_capture" | "accessibility") => {
    const label = el("div", "");
    const desc = el("p", "");
    const state = el("span", "permission-state");
    const btn = el("button", "kit-btn", "");
    btn.type = "button";
    const row = el(
      "div",
      "kit-row",
      el("div", "", label, desc),
      el("div", "", state, btn),
    );
    row.id = `perm-${key}`;
    return { key, label, desc, state, btn, row };
  };

  const permScreenRow = makePermRow("screen_capture");
  const permAccRow = makePermRow("accessibility");
  const permRows = [permScreenRow, permAccRow];

  const permHintText = el("p", "perm-hint-text");
  const permRelaunchBtn = el("button", "kit-btn", "");
  permRelaunchBtn.type = "button";
  permRelaunchBtn.onclick = () => handlers.onRelaunch();
  const permDisableSnapBtn = el("button", "kit-btn", "");
  permDisableSnapBtn.type = "button";
  permDisableSnapBtn.hidden = true;
  permDisableSnapBtn.onclick = () => handlers.onControlSnapChange(false);
  const permHint = el("div", "perm-hint", permHintText, permRelaunchBtn, permDisableSnapBtn);
  permHint.id = "permissionHint";
  permHint.hidden = true;

  const secPermissions = el(
    "section",
    "",
    secPermissionsTitle,
    el("div", "kit-group", permScreenRow.row, permAccRow.row),
    permHint,
  );
  secPermissions.id = "sec-permissions";

  const clearDelayedPermChecks = () => {
    delayedPermChecks.forEach((id) => window.clearTimeout(id));
    delayedPermChecks = [];
  };

  const schedulePermRechecks = () => {
    clearDelayedPermChecks();
    delayedPermChecks = [250, 900, 1800].map((delay) =>
      window.setTimeout(() => {
        if (dialog.open && !permissionsRemoved) {
          void handlers.onCheckPermissions(true).catch(() => {});
        }
      }, delay),
    );
  };

  const triggerPermRecheck = () => {
    if (dialog.open && !permissionsRemoved) {
      void handlers.onCheckPermissions(true).catch(() => {});
      schedulePermRechecks();
    }
  };

  const renderPermissions = () => {
    if (permissionsRemoved) return;
    const perms = lastBackend?.permissions;
    for (const row of permRows) {
      const granted = perms ? perms[row.key] : undefined;
      if (granted === true) {
        attemptedPermissions.delete(row.key);
      }
      if (granted === undefined) {
        row.state.textContent = t("permPending");
        delete row.state.dataset.tone;
      } else if (granted) {
        row.state.textContent = t("permGranted");
        delete row.state.dataset.tone;
      } else if (row.key === "accessibility" && !lastBackend?.control_snap) {
        row.state.textContent = t("permOptionalOff");
        delete row.state.dataset.tone;
      } else if (row.key === "accessibility") {
        row.state.textContent = t("permOptionalControlSnap");
        delete row.state.dataset.tone;
      } else {
        row.state.textContent = t("permInactive");
        row.state.dataset.tone = "warn";
      }
      row.btn.hidden = granted === true;
      row.btn.disabled = granted === undefined;
      const btnText = attemptedPermissions.has(row.key)
        ? t("permOpenSettings")
        : t("permAuthorize");
      row.btn.textContent = btnText;
      row.btn.setAttribute("aria-label", `${row.label.textContent} · ${btnText}`);
    }

    if (perms && !perms.screen_capture) {
      permHintText.textContent = t("permHintScreenMissing");
      permRelaunchBtn.hidden = false;
      permDisableSnapBtn.hidden = true;
      permHint.hidden = false;
    } else if (
      perms &&
      perms.screen_capture &&
      !perms.accessibility &&
      lastBackend?.control_snap
    ) {
      permHintText.textContent = t("permHintAccessibilityMissing");
      permRelaunchBtn.hidden = true;
      permDisableSnapBtn.hidden = false;
      permHint.hidden = false;
    } else {
      permHintText.textContent = "";
      permRelaunchBtn.hidden = false;
      permDisableSnapBtn.hidden = true;
      permHint.hidden = true;
    }
  };

  for (const row of permRows) {
    row.btn.onclick = async () => {
      const alreadyAttempted = attemptedPermissions.has(row.key);
      attemptedPermissions.add(row.key);
      row.btn.disabled = true;
      try {
        if (alreadyAttempted) {
          await handlers.onOpenSystemSettings(row.key);
        } else {
          await handlers.onAuthorizePermission(row.key);
        }
        schedulePermRechecks();
      } catch (err) {
        showToast(t("actionFailed", { msg: String(err) }));
      } finally {
        row.btn.disabled = false;
        renderPermissions();
      }
    };
  }

  permCheckBtn.onclick = async () => {
    permCheckBtn.disabled = true;
    try {
      await handlers.onCheckPermissions(false);
      showToast(t("permChecked"));
    } catch (err) {
      showToast(t("actionFailed", { msg: String(err) }));
    } finally {
      permCheckBtn.disabled = false;
    }
  };

  // --- Section 7: About & Updates ---
  const secUpdatesTitle = el("h2", "");
  const verLabel = el("div", "");
  const updateSub = el("p", "kit-value");
  const checkBtn = el("button", "kit-btn", "");
  checkBtn.type = "button";
  checkBtn.onclick = () => {
    if (lastBackend && isActionableUpdateState(lastBackend.update)) {
      dialog.close();
      handlers.onOpenUpdateModal();
      return;
    }
    checkBtn.disabled = true;
    checkBtn.textContent = t("checking");
    void handlers.onCheckUpdate().then((next) => {
      if (next && isActionableUpdateState(next)) {
        dialog.close();
        handlers.onOpenUpdateModal();
      } else if (lastBackend) {
        renderUpdateInline(lastBackend.update, lastBackend.current_version);
      }
    });
  };
  const releasesLabel = el("div", "");
  const openRelBtn = el("button", "kit-btn", "");
  openRelBtn.type = "button";
  openRelBtn.onclick = () => handlers.onOpenUrl(RELEASES_URL);

  const secUpdates = el(
    "section",
    "",
    secUpdatesTitle,
    el(
      "div",
      "kit-group",
      el("div", "kit-row", el("div", "", verLabel, updateSub), checkBtn),
      el(
        "div",
        "kit-row",
        el("div", "", releasesLabel, el("p", "mono", "github.com/Hxgh/sance/releases")),
        openRelBtn,
      ),
    ),
  );
  secUpdates.id = "sec-updates";

  const scroll = el("div", "kit-scroll", secGeneral, secWindow, secShortcuts, secCapture, secLibrary, secTranslate, secPermissions, secUpdates);
  const content = el("div", "kit-content", nav, scroll);
  const dialog = el("dialog", "kit-dialog kit-panel", header, content, toastEl);
  dialog.id = "panel";
  dialog.setAttribute("aria-labelledby", "panelTitle");

  dialog.addEventListener("close", () => {
    closeActiveKitMenu();
    disarmReset();
    stopRecording(true);
    clearDelayedPermChecks();
    apiKeyInput.value = "";
  });
  const onPermWindowFocus = () => {
    triggerPermRecheck();
  };
  window.addEventListener("focus", onPermWindowFocus);
  navPermissions.btn.addEventListener("click", triggerPermRecheck);
  let stopSections = sections(dialog);
  const stopBackdrop = bindDialogBackdropClose(dialog, () => {
    stopRecording(true);
    return true;
  });

  const renderShortcuts = (backend: AppSnapshot) => {
    const map: Record<ShortcutAction, ShortcutStatus> = backend.shortcuts;
    for (const row of scRows) {
      const st = map[row.action];
      const activeRec = recordingAction === row.action;
      row.actions.classList.toggle("is-recording", activeRec);
      if (activeRec) {
        row.keyBtn.textContent = recordingPreview ?? t("shortcutRecording");
      } else {
        renderKeycaps(row.keyBtn, st.active, t("shortcutDisabled"), "");
      }
      const fb = shortcutFeedback.get(row.action);
      if (fb) {
        row.status.hidden = false;
        row.status.dataset.tone = fb.tone;
        row.status.textContent = fb.text;
      } else if (st.conflict && !st.active) {
        row.status.hidden = false;
        row.status.dataset.tone = "warn";
        row.status.textContent = st.conflict_reason && st.conflict_reason !== "occupied"
          ? t("shortcutConflictReason", { reason: st.conflict_reason })
          : t("shortcutConflict");
      } else if (st.requested && st.active && st.requested !== st.active) {
        row.status.hidden = false;
        row.status.dataset.tone = "warn";
        row.status.textContent = t("shortcutFallbackNotice", { active: formatShortcutReadable(st.active) });
      } else {
        row.status.hidden = true;
      }
    }
  };

  const renderUpdateInline = (u: UpdateState, version: string) => {
    const prefix = version ? `v${version}` : "";
    let detail = t("check");
    if (u.status === "checking") detail = t("checking");
    else if (u.status === "up_to_date") detail = t("upToDate");
    else if (u.status === "available") detail = `${t("availableHead")} v${u.version}`;
    else if (u.status === "downloading") detail = t("downloadingHead");
    else if (u.status === "paused") detail = t("pausedHead");
    else if (u.status === "ready") detail = t("readyHead");
    else if (u.status === "installing") detail = t("installingHead");
    else if (u.status === "restart_required") detail = t("restartHead");
    else if (u.status === "error") detail = u.message;

    updateSub.textContent = prefix && u.status !== "idle" ? `${prefix} · ${detail}` : prefix || detail;
    if (u.status === "error") updateSub.dataset.tone = "error";
    else delete updateSub.dataset.tone;

    const busy = u.status === "checking" || u.status === "installing";
    checkBtn.disabled = busy;
    checkBtn.textContent =
      u.status === "checking"
        ? t("checking")
        : isActionableUpdateState(u)
          ? t("viewUpdate")
          : u.status === "error"
            ? t("retry")
            : t("check");
  };

  const applyStaticLabels = () => {
    titleEl.textContent = t("settings");
    doneBtn.textContent = t("done");
    nav.setAttribute("aria-label", t("settingsNavAria"));
    navGeneral.label.textContent = t("general");
    navWindow.label.textContent = t("window");
    navShortcuts.label.textContent = t("shortcuts");
    navCapture.label.textContent = t("captureSection");
    navLibrary.label.textContent = t("librarySection");
    navTranslate.label.textContent = t("translationSection");
    navPermissions.label.textContent = t("permissionsSection");
    navUpdates.label.textContent = t("aboutUpdates");

    secGeneralTitle.textContent = t("general");
    resetLabel.textContent = t("resetAll");
    resetDesc.textContent = t("resetAllDesc");
    disarmReset();
    secCaptureTitle.textContent = t("captureSection");
    rememberLabel.textContent = t("rememberTools");
    rememberDesc.textContent = t("rememberToolsDesc");
    redactLabel.textContent = t("redactStyle");
    redactDesc.textContent = t("redactStyleDesc");
    strengthLabel.textContent = t("redactStrength");
    strengthDesc.textContent = t("redactStrengthDesc");
    remember.setAttribute("aria-label", t("rememberTools"));
    redact.setAttribute("aria-label", t("redactStyle"));
    strength.setAttribute("aria-label", t("redactStrength"));
    redactStyles.forEach((item, index) => { redact.options[index].textContent = t(item.key); });
    themeLabel.textContent = t("theme");
    themeDesc.textContent = t("themeDesc");
    optThemeSys.textContent = t("system");
    optThemeLight.textContent = t("light");
    optThemeDark.textContent = t("dark");
    langLabel.textContent = t("language");
    langDesc.textContent = t("languageDesc");
    optLangSys.textContent = t("system");

    secWindowTitle.textContent = t("window");
    headerLabel.textContent = t("headerStyle");
    headerDesc.textContent = t("headerStyleDesc");
    optHeaderStd.textContent = t("headerStandard");
    optHeaderCmp.textContent = t("headerCompact");
    sizeLabel.textContent = t("windowSize");
    resetWinBtn.textContent = t("reset");
    closeLabel.textContent = t("closeBehavior");
    optTray.textContent = t("closeTray");
    optQuit.textContent = t("closeQuit");
    loginLabel.textContent = t("autostart");
    loginToggle.setAttribute("aria-label", t("autostart"));

    secShortcutsTitle.textContent = t("shortcuts");
    scCapture.label.textContent = t("shortcutCapture");
    scCapture.desc.textContent = t("shortcutCaptureDesc");
    scPin.label.textContent = t("shortcutPin");
    scPin.desc.textContent = t("shortcutPinDesc");
    scRestore.label.textContent = t("shortcutRestore");
    scRestore.desc.textContent = t("shortcutRestoreDesc");
    for (const r of scRows) {
      r.optRestore.textContent = t("restoreDefault");
      r.optClear.textContent = t("disableShortcut");
    }
    autoFallbackLabel.textContent = t("autoFallback");
    autoFallbackDesc.textContent = t("autoFallbackDesc");
    autoFallbackToggle.setAttribute("aria-label", t("autoFallback"));

    secLibraryTitle.textContent = t("librarySection");
    storageOverviewLabel.textContent = t("storageOverview");
    storageOverviewDesc.textContent = t("storageOverviewDesc");
    poolImagesRowLabel.textContent = t("poolImages");
    poolRecsRowLabel.textContent = t("poolRecordings");
    poolSavedRowLabel.textContent = t("poolSaved");
    openDirBtn.textContent = t("openLibraryDir");
    clearBtn.textContent = t("clearUnpinnedBtn");

    poolImagesHeading.textContent = t("poolImagesTitle");
    imgDaysLabel.textContent = t("retentionDays");
    imgDaysDesc.textContent = t("retentionImagesDesc");
    optImgDays1.textContent = t("days1");
    optImgDays3.textContent = t("days3");
    optImgDays7.textContent = t("days7");
    optImgDays30.textContent = t("days30");
    optImgDaysNever.textContent = t("daysNever");
    imgItemsLabel.textContent = t("maxItems");
    imgItemsDesc.textContent = t("maxItemsImagesDesc");
    for (const { v, opt } of imgItemOptions) {
      opt.textContent = v > 0 ? t("itemsCount", { count: v }) : t("limitUnlimited");
    }
    imgBytesLabel.textContent = t("maxBudget");
    imgBytesDesc.textContent = t("budgetImagesDesc");

    poolRecordingsHeading.textContent = t("poolRecordingsTitle");
    recDaysLabel.textContent = t("retentionDays");
    recDaysDesc.textContent = t("retentionRecordingsDesc");
    optRecDays1.textContent = t("days1");
    optRecDays3.textContent = t("days3");
    optRecDays7.textContent = t("days7");
    optRecDays30.textContent = t("days30");
    optRecDaysNever.textContent = t("daysNever");
    recItemsLabel.textContent = t("maxItems");
    recItemsDesc.textContent = t("maxItemsRecordingsDesc");
    for (const { v, opt } of recItemOptions) {
      opt.textContent = v > 0 ? t("itemsCount", { count: v }) : t("limitUnlimited");
    }
    recBytesLabel.textContent = t("maxBudget");
    recBytesDesc.textContent = t("budgetRecordingsDesc");

    imgDaysSelect.setAttribute("aria-label", `${t("poolImagesTitle")} · ${t("retentionDays")}`);
    imgItemsSelect.setAttribute("aria-label", `${t("poolImagesTitle")} · ${t("maxItems")}`);
    imgBytesSelect.setAttribute("aria-label", `${t("poolImagesTitle")} · ${t("maxBudget")}`);
    recDaysSelect.setAttribute("aria-label", `${t("poolRecordingsTitle")} · ${t("retentionDays")}`);
    recItemsSelect.setAttribute("aria-label", `${t("poolRecordingsTitle")} · ${t("maxItems")}`);
    recBytesSelect.setAttribute("aria-label", `${t("poolRecordingsTitle")} · ${t("maxBudget")}`);

    recSectionHeading.textContent = t("recSectionTitle");
    recFormatLabel.textContent = t("recFormat");
    recFormatDesc.textContent = t("recFormatDesc");
    optFmtMp4.textContent = t("recFormatMp4");
    optFmtGif.textContent = t("recFormatGif");
    recFormatSelect.setAttribute("aria-label", t("recFormat"));
    recFpsLabel.textContent = t("recFps");
    recFpsDesc.textContent = t("recFpsDesc");
    recFpsSelect.setAttribute("aria-label", t("recFps"));
    recQualityLabel.textContent = t("recQuality");
    recQualityDesc.textContent = t("recQualityDesc");
    populateQualityOptions(
      recFormatSelect.value === "gif" ? "gif" : "mp4",
      recQualitySelect.value === "compact" || recQualitySelect.value === "high"
        ? recQualitySelect.value
        : "standard",
    );
    recQualitySelect.setAttribute("aria-label", t("recQuality"));
    recCursorLabel.textContent = t("recShowCursor");
    recCursorDesc.textContent = t("recShowCursorDesc");
    recCursorToggle.setAttribute("aria-label", t("recShowCursor"));
    recPostLabel.textContent = t("recPostAction");
    recPostDesc.textContent = t("recPostActionDesc");
    optPostOpen.textContent = t("recPostOpenLibrary");
    optPostCopyOpen.textContent = t("recPostCopyAndOpen");
    optPostCopy.textContent = t("recPostCopyFile");
    optPostLib.textContent = t("recPostLibraryOnly");
    recPostSelect.setAttribute("aria-label", t("recPostAction"));

    renderStorageAndPools();
    renderRecordingPrefs();

    snapLabel.textContent = t("controlSnap");
    snapDesc.textContent = t("controlSnapDesc");
    controlSnapToggle.setAttribute("aria-label", t("controlSnap"));
    frameColorLabel.textContent = t("captureFrameColor");
    frameColorDesc.textContent = t("captureFrameColorDesc");
    frameColorPickerWrap.title = t("colorPickerTip");
    frameColorPicker.setAttribute("aria-label", t("colorPickerTip"));
    frameColorInput.setAttribute("aria-label", t("captureFrameColor"));
    for (const { btn, preset } of presetBtns) {
      const name = t(preset.key);
      btn.title = `${name} (${preset.hex})`;
      btn.setAttribute("aria-label", name);
    }
    accStatusText.textContent = t("controlSnapNeedsAccessibility");
    accOpenBtn.textContent = t("viewPermissions");

    secTransTitle.textContent = t("translationSection");
    freeLabel.textContent = t("freeChain");
    freeDesc.textContent = t("freeChainDesc");
    freeChainToggle.setAttribute("aria-label", t("freeChain"));
    chainNoteEl.textContent = t("translateChainNote");
    priorityLabel.textContent = t("translatePriority");
    priorityDesc.textContent = t("translatePriorityDesc");
    optPrioAuto.textContent = t("translatePriorityAuto");
    optPrioMyMemory.textContent = t("translatePriorityMymemory");
    optPrioCustom.textContent = t("translatePriorityCustom");
    prioritySelect.setAttribute("aria-label", t("translatePriority"));
    renderTranslateChain();
    targetLangLabel.textContent = t("targetLang");
    targetLangDesc.textContent = t("targetLangDesc");
    optLangAuto.textContent = t("targetLangAuto");
    optTargetZh.textContent = t("targetLangZh");
    optTargetEn.textContent = t("targetLangEn");
    optTargetJa.textContent = t("targetLangJa");
    optTargetKo.textContent = t("targetLangKo");
    libreLabel.textContent = t("libreEndpoint");
    libreDesc.textContent = t("libreEndpointDesc");
    libreInput.placeholder = t("libreEndpointPlaceholder");
    saveLibreBtn.textContent = t("save");
    customLabel.textContent = t("customApi");
    customDesc.textContent = t("customApiDesc");
    optCustomNone.textContent = t("customNone");
    optCustomOai.textContent = t("customOpenAi");
    optCustomDeepl.textContent = t("customDeepl");
    endpointLabel.textContent = t("customEndpoint");
    endpointDesc.textContent = t("customEndpointDesc");
    endpointInput.placeholder = t("customEndpointPlaceholder");
    modelLabel.textContent = t("customModel");
    modelDesc.textContent = t("customModelDesc");
    modelInput.setAttribute("aria-label", t("customModel"));
    saveTransBtn.textContent = t("save");
    apiKeyLabel.textContent = t("customApiKey");
    apiKeyInput.placeholder = t("customApiKeyPlaceholder");
    saveKeyBtn.textContent = t("saveKey");
    clearKeyBtn.textContent = t("clearKey");

    secPermissionsTitleText.textContent = t("permissionsSection");
    permCheckBtn.textContent = t("permCheckAgain");
    permScreenRow.label.textContent = t("permScreenCapture");
    permScreenRow.desc.textContent = t("permScreenCaptureDesc");
    permAccRow.label.textContent = t("permAccessibility");
    permAccRow.desc.textContent = t("permAccessibilityDesc");
    permRelaunchBtn.textContent = t("relaunchApp");
    permDisableSnapBtn.textContent = t("permDisableControlSnap");
    renderPermissions();

    secUpdatesTitle.textContent = t("aboutUpdates");
    verLabel.textContent = t("currentVersion");
    releasesLabel.textContent = t("releasesPage");
    openRelBtn.textContent = t("openGithub");
    syncKitSelects(dialog);
  };

  const flushRender = () => {
    if (labelsDirty) {
      labelsDirty = false;
      applyStaticLabels();
    }
    if (!renderDirty || !lastPrefs) return;
    renderDirty = false;
    const backend = lastBackend;
    const prefs = lastPrefs;

    themeSelect.value = prefs.theme;
    langSelect.value = prefs.language;
    headerSelect.value = prefs.header;
    if (!backend) {
      renderStorageAndPools();
      syncKitSelects(dialog);
      return;
    }

    if (backend.platform && backend.platform !== "macos" && !permissionsRemoved) {
      permissionsRemoved = true;
      clearDelayedPermChecks();
      disarmReset();
      stopSections();
      navPermissions.btn.remove();
      secPermissions.remove();
      stopSections = sections(dialog);
    }

    sizeVal.textContent = `${backend.window_size.width} × ${backend.window_size.height}`;
    resetWinBtn.disabled = backend.window_size.is_default;
    traySelect.value = backend.tray ? "tray" : "quit";
    closeDesc.textContent = backend.tray ? t("closeTrayDesc") : t("closeQuitDesc");
    loginToggle.checked = backend.login;
    loginToggle.disabled = !backend.autostart_supported;
    loginDesc.textContent = backend.autostart_supported ? (backend.tray ? t("autostartDesc") : t("autostartDescWindow")) : t("autostartBlocked");
    autoFallbackToggle.checked = backend.auto;

    controlSnapToggle.checked = backend.control_snap;
    renderTools(backend);
    renderRecordingPrefs();
    renderStorageAndPools();
    const activeColor = (backend.capture_frame_color || "#C7A96B").toUpperCase();
    frameColorPicker.value = /^#[0-9A-F]{6}$/.test(activeColor) ? activeColor : "#C7A96B";
    frameColorChip.style.backgroundColor = frameColorPicker.value;
    if (document.activeElement !== frameColorInput) {
      frameColorInput.value = activeColor;
    }
    for (const { btn, preset } of presetBtns) {
      btn.classList.toggle("is-active", preset.hex === activeColor);
      btn.setAttribute("aria-pressed", String(preset.hex === activeColor));
    }
    const showAccWarn =
      backend.platform === "macos" &&
      backend.control_snap &&
      Boolean(backend.permissions && !backend.permissions.accessibility);
    accStatusRow.hidden = !showAccWarn;

    freeChainToggle.checked = backend.translate.free_chain_enabled;
    prioritySelect.value = backend.translate.priority || "auto";
    targetLangSelect.value = backend.translate.target_lang || "auto";
    if (document.activeElement !== libreInput) {
      libreInput.value = backend.translate.libre_endpoint ?? "";
    }
    customKindSelect.value = backend.translate.custom_kind;
    if (document.activeElement !== endpointInput) {
      endpointInput.value = backend.translate.custom_endpoint ?? "";
    }
    if (document.activeElement !== modelInput) {
      modelInput.value = backend.translate.custom_model ?? "";
    }
    const showCustom = backend.translate.custom_kind !== "none";
    const showModel = backend.translate.custom_kind === "open_ai_compatible";
    endpointRow.hidden = !showCustom;
    modelRow.hidden = !showModel;
    apiKeyRow.hidden = !showCustom;
    apiKeyStatus.textContent = backend.translate.has_custom_key
      ? t("customApiKeySaved")
      : t("customApiKeyUnset");
    clearKeyBtn.hidden = !backend.translate.has_custom_key;
    renderTranslateChain();

    renderPermissions();
    renderShortcuts(backend);
    renderUpdateInline(backend.update, backend.current_version);
    syncKitSelects(dialog);
  };

  applyStaticLabels();

  return {
    dialog,
    open: (sectionId) => {
      const wasOpen = dialog.open;
      flushRender();
      if (!wasOpen) dialog.showModal();
      handlers.onRefreshState?.();
      if (sectionId === "sec-permissions" && !permissionsRemoved) {
        if (!wasOpen) {
          const offset = secPermissions.getBoundingClientRect().top - scroll.getBoundingClientRect().top;
          scroll.scrollTop = Math.max(0, scroll.scrollTop + offset - 20);
          scroll.dispatchEvent(new Event("scroll"));
          triggerPermRecheck();
        } else {
          navPermissions.btn.click();
        }
        navPermissions.btn.focus({ preventScroll: true });
        return;
      }
      if (sectionId) {
        const target = dialog.querySelector(`#${sectionId}`);
        target?.scrollIntoView({ block: "start" });
      }
    },
    close: () => {
      stopRecording(true);
      clearDelayedPermChecks();
      if (dialog.open) dialog.close();
    },
    render: (backend, prefs, library) => {
      lastBackend = backend;
      lastPrefs = prefs;
      if (library !== undefined) lastLibrary = library;
      renderDirty = true;
      if (dialog.open) {
        flushRender();
      }
    },
    showToast,
    setTranslator: (nextT) => {
      t = nextT;
      labelsDirty = true;
      renderDirty = true;
      if (dialog.open) {
        flushRender();
      }
    },
    dispose: () => {
      window.removeEventListener("focus", onPermWindowFocus);
      navPermissions.btn.removeEventListener("click", triggerPermRecheck);
      clearDelayedPermChecks();
      stopRecording(true);
      stopSections();
      stopBackdrop();
      if (toastTimer !== null) window.clearTimeout(toastTimer);
    },
  };
}
