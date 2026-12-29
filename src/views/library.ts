import { formatBytes } from "../kit/panel";
import type { Translator } from "../app/i18n";
import { mediaUrl } from "../app/transport";
import type {
  AppSnapshot,
  LibraryEntryView,
  LibraryFilter,
  LibrarySnapshot,
} from "../model/types";
import {
  buildTransformCss,
  el,
  formatRelativeTime,
  ICONS,
  isExpiringSoon,
  isImageSource,
  kitSelectWrap,
  renderKeycaps,
  safeCssColor,
  sourceLabel,
  svgIcon,
  syncKitSelects,
} from "../ui/dom";

const PLAY_ICON = ["M8 5.5v13l10-6.5z"] as const;

function isRecordingEntry(entry: LibraryEntryView): boolean {
  return entry.media_kind === "mp4" || entry.media_kind === "gif";
}

function formatDuration(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms < 0) return "";
  const totalSec = Math.floor(ms / 1000);
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
}

type PreviewMode = "recording" | "image" | "color" | "text";

interface CardRecord {
  el: HTMLElement;
  entry: LibraryEntryView;
  key: string;
  badgesKey: string;
  rightBadgeKey: string;
  previewMode: PreviewMode;
  preview: HTMLDivElement;
  stage: HTMLDivElement | null;
  img: HTMLImageElement | null;
  imgSrc: string;
  fallback: HTMLSpanElement | null;
  swatch: HTMLDivElement | null;
  hex: HTMLSpanElement | null;
  textPre: HTMLPreElement | null;
  overlay: HTMLDivElement;
  badges: HTMLDivElement;
  rightBadge: HTMLSpanElement | null;
  meta: HTMLDivElement;
  appEl: HTMLSpanElement;
  timeEl: HTMLSpanElement;
  snippetEl: HTMLParagraphElement | null;
  foot: HTMLDivElement;
  sizeEl: HTMLSpanElement | null;
  actions: HTMLDivElement;
  pinBtn: HTMLButtonElement | null;
  saveBtn: HTMLButtonElement;
  saveBtnState: string;
  copyBtn: HTMLButtonElement;
  copyTimer: number | null;
  delBtn: HTMLButtonElement;
  delBtnState: string;
}

function getPreviewMode(entry: LibraryEntryView): PreviewMode {
  if (isRecordingEntry(entry)) return "recording";
  if (isImageSource(entry.source)) return "image";
  if (entry.source === "clipboard_color") return "color";
  return "text";
}

function setTooltip(node: HTMLElement, label: string) {
  node.setAttribute("aria-label", label);
  if (node.hasAttribute("data-tip")) {
    node.setAttribute("data-tip", label);
  } else {
    node.title = label;
  }
}

export interface LibraryView {
  root: HTMLElement;
  getFilter: () => LibraryFilter;
  getSearch: () => string;
  getSourceApp: () => string | null;
  focusSearch: () => void;
  clearSearch: () => void;
  setTranslator: (t: Translator) => void;
  render: (snapshot: LibrarySnapshot | null, backend: AppSnapshot | null) => void;
}

export function createLibraryView(
  initialT: Translator,
  handlers: {
    onQueryChange: (filter: LibraryFilter, search: string, sourceApp: string | null) => void;
    onOpenDetail: (entry: LibraryEntryView) => void;
    onPin: (id: string) => void;
    onToggleSaved: (id: string) => void;
    onCopy: (entry: LibraryEntryView) => Promise<boolean>;
    onDelete: (id: string) => void;
    onRestoreInteractive: () => void;
    onOpenPermissions: () => void;
  },
): LibraryView {
  let t = initialT;
  let filter: LibraryFilter = "all";
  let search = "";
  let sourceApp: string | null = null;
  let lastSnapshot: LibrarySnapshot | null = null;
  let lastBackend: AppSnapshot | null = null;
  let searchTimer: number | null = null;
  let pendingDeleteId: string | null = null;
  let pendingDeleteTimer: number | null = null;
  let localeRev = 0;
  let lastAppFilterKey = "";
  let bannerLocaleRev = -1;
  let bannerEl: HTMLElement | null = null;
  let emptyEl: HTMLElement | null = null;
  let currentMain: HTMLElement | null = null;
  const gridEl = el("div", "lib-grid");
  const cardMap = new Map<string, CardRecord>();

  const searchInput = el("input", "lib-search");
  searchInput.type = "search";
  searchInput.setAttribute("autocomplete", "off");

  const searchClearBtn = el("button", "lib-search-clear", svgIcon([...ICONS.close]));
  searchClearBtn.type = "button";
  searchClearBtn.hidden = true;

  const syncClearBtn = () => {
    searchClearBtn.hidden = !searchInput.value.length;
  };

  const cancelSearchDebounce = () => {
    if (searchTimer !== null) {
      window.clearTimeout(searchTimer);
      searchTimer = null;
    }
  };

  const emitQuery = () => handlers.onQueryChange(filter, search, sourceApp);

  const emitSearchDebounced = () => {
    cancelSearchDebounce();
    searchTimer = window.setTimeout(() => {
      searchTimer = null;
      emitQuery();
    }, 120);
  };

  searchInput.oninput = () => {
    search = searchInput.value;
    syncClearBtn();
    emitSearchDebounced();
  };

  searchClearBtn.onclick = () => {
    if (!searchInput.value) return;
    searchInput.value = "";
    search = "";
    syncClearBtn();
    cancelSearchDebounce();
    emitQuery();
    searchInput.focus();
  };

  const searchWrap = el("div", "lib-search-wrap", svgIcon([...ICONS.search]), searchInput, searchClearBtn);

  const makeTab = (key: LibraryFilter) => {
    const btn = el("button", "lib-tab");
    btn.type = "button";
    btn.dataset.filter = key;
    btn.onclick = () => {
      if (filter === key) return;
      filter = key;
      syncTabs();
      cancelSearchDebounce();
      emitQuery();
    };
    return btn;
  };

  const tabAll = makeTab("all");
  const tabPinned = makeTab("pinned");
  const tabSaved = makeTab("saved");
  const tabs = el("div", "lib-tabs", tabAll, tabPinned, tabSaved);

  const appSelect = el("select");
  appSelect.onchange = () => {
    const next = appSelect.value.trim();
    sourceApp = next ? next : null;
    cancelSearchDebounce();
    emitQuery();
  };
  const appFilterWrap = kitSelectWrap(appSelect, "sance-app-filter");
  appFilterWrap.hidden = true;

  const restoreCountEl = el("span", "mono kit-value");
  const restoreBtn = el("button", "kit-btn ghost lib-restore-btn", svgIcon([...ICONS.pointer]), restoreCountEl);
  restoreBtn.type = "button";
  restoreBtn.hidden = true;
  restoreBtn.onclick = handlers.onRestoreInteractive;

  const quotaEl = el("span", "lib-quota mono kit-value");
  const controls = el("div", "lib-controls", tabs, appFilterWrap, el("div", "lib-spacer"), restoreBtn, quotaEl);
  const toolbar = el("div", "lib-toolbar", searchWrap, controls);

  const body = el("div", "lib-body");
  const root = el("main", "lib-workspace", toolbar, body);

  const syncTabs = () => {
    for (const [btn, key] of [
      [tabAll, "all"],
      [tabPinned, "pinned"],
      [tabSaved, "saved"],
    ] as const) {
      const active = filter === key;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-pressed", String(active));
    }
  };

  const syncAppFilter = (): boolean => {
    const apps = lastSnapshot?.source_apps ?? [];
    let resetMissing = false;
    if (sourceApp && !apps.some((a) => a.name === sourceApp)) {
      sourceApp = null;
      resetMissing = true;
    }
    const appsKey = `${localeRev}|${sourceApp ?? ""}|${apps.map((a) => `${a.name}:${a.count}`).join("\u001f")}`;
    if (appsKey !== lastAppFilterKey) {
      lastAppFilterKey = appsKey;
      const shouldShow = apps.length > 0 || Boolean(sourceApp);
      appFilterWrap.hidden = !shouldShow;
      const allOpt = el("option", "", t("allApps"));
      allOpt.value = "";
      const options: HTMLOptionElement[] = [allOpt];
      for (const item of apps) {
        const opt = el("option", "", t("appCountOption", { name: item.name, count: item.count }));
        opt.value = item.name;
        options.push(opt);
      }
      appSelect.replaceChildren(...options);
      appSelect.value = sourceApp ?? "";
      syncKitSelects(appFilterWrap);
    }
    if (resetMissing) {
      emitQuery();
    }
    return resetMissing;
  };

  const applyStaticLabels = () => {
    searchInput.placeholder = t("searchPlaceholder");
    searchInput.setAttribute("aria-label", t("searchPlaceholder"));
    setTooltip(searchClearBtn, t("clearSearch"));
    appSelect.setAttribute("aria-label", t("sourceAppFilter"));
    appSelect.title = t("sourceAppFilter");
    tabAll.textContent = t("filterAll");
    tabPinned.textContent = t("filterPinned");
    tabSaved.textContent = t("filterSaved");
    setTooltip(restoreBtn, t("restoreInteractive"));
    syncTabs();
    syncAppFilter();
  };

  const makeIconAction = (
    paths: readonly string[],
    label: string,
    extraClass = "",
    filled = false,
  ) => {
    const btn = el(
      "button",
      `sance-icon-action${extraClass ? ` ${extraClass}` : ""}`,
      svgIcon([...paths], "0 0 24 24", filled),
    );
    btn.type = "button";
    btn.title = label;
    btn.setAttribute("aria-label", label);
    return btn;
  };

  const renderPermissionBanner = (): HTMLElement | null => {
    if (
      lastBackend?.platform !== "macos" ||
      !lastBackend.permissions ||
      lastBackend.permissions.screen_capture
    ) {
      return null;
    }
    const viewBtn = el("button", "kit-btn", t("viewPermissions"));
    viewBtn.type = "button";
    viewBtn.onclick = () => handlers.onOpenPermissions();

    const icon = svgIcon([
      "M12 9v4",
      "M12 17h.01",
      "M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z",
    ]);

    return el(
      "div",
      "lib-perm-notice",
      icon,
      el("span", "lib-perm-notice-text", t("screenPermNotice")),
      viewBtn,
    );
  };

  const makeBadgeIcon = (paths: readonly string[], label: string, filled = false, tone?: string) => {
    const pill = el("span", "kit-badge lib-pill lib-pill-icon", svgIcon([...paths], "0 0 24 24", filled));
    pill.title = label;
    pill.setAttribute("aria-label", label);
    if (tone) pill.dataset.tone = tone;
    return pill;
  };

  const syncBanner = () => {
    const shouldShow =
      lastBackend?.platform === "macos" &&
      Boolean(lastBackend.permissions) &&
      !lastBackend.permissions?.screen_capture;
    if (!shouldShow) {
      if (bannerEl) {
        bannerEl.remove();
        bannerEl = null;
      }
      return;
    }
    if (!bannerEl || bannerLocaleRev !== localeRev) {
      const nextBanner = renderPermissionBanner();
      if (!nextBanner) return;
      if (bannerEl) {
        bannerEl.replaceWith(nextBanner);
      } else {
        body.prepend(nextBanner);
      }
      bannerEl = nextBanner;
      bannerLocaleRev = localeRev;
    }
  };

  const buildCardKey = (
    entry: LibraryEntryView,
    expiringSoon: boolean,
    isConfirming: boolean,
    timeText: string,
  ): string => {
    const tr = entry.transform;
    return [
      localeRev,
      entry.media_kind,
      entry.source,
      entry.source_app ?? "",
      entry.is_pinned ? 1 : 0,
      entry.is_saved ? 1 : 0,
      entry.click_through ? 1 : 0,
      entry.expires_at ?? "",
      expiringSoon ? 1 : 0,
      isConfirming ? 1 : 0,
      tr.rotation,
      tr.flip_x ? 1 : 0,
      tr.flip_y ? 1 : 0,
      entry.width,
      entry.height,
      entry.file_size,
      entry.duration_ms ?? "",
      entry.ocr_text ?? "",
      entry.translated_text ?? "",
      entry.payload ?? "",
      timeText,
    ].join("\u001f");
  };

  const clearCardTimers = (rec: CardRecord) => {
    if (rec.copyTimer !== null) {
      window.clearTimeout(rec.copyTimer);
      rec.copyTimer = null;
    }
  };

  const populatePreviewContent = (rec: CardRecord, entry: LibraryEntryView, mode: PreviewMode) => {
    rec.previewMode = mode;
    rec.stage = null;
    rec.img = null;
    rec.imgSrc = "";
    rec.fallback = null;
    rec.swatch = null;
    rec.hex = null;
    rec.textPre = null;
    const recording = mode === "recording";

    if (recording || mode === "image") {
      const stage = el("div", "lib-card-media");
      const img = el("img", "lib-card-img");
      img.loading = "lazy";
      img.decoding = "async";
      // Static first-frame thumbnail only — never auto-play video/GIF in grid.
      const nextSrc = mediaUrl("thumb", entry.id);
      const fallback = el("span", "lib-card-fallback", t("previewUnavailable"));
      fallback.hidden = true;
      const markLoaded = () => img.classList.add("is-loaded");
      img.onload = markLoaded;
      img.onerror = () => {
        img.hidden = true;
        fallback.hidden = false;
      };
      img.src = nextSrc;
      rec.imgSrc = nextSrc;
      img.alt = entry.source_app || (recording ? t("sourceRecording") : sourceLabel(t, entry.source));
      if (!recording) {
        img.style.transform = buildTransformCss(entry.transform);
        if (Math.abs(entry.transform.rotation) % 180 === 90) {
          img.dataset.rotated = "1";
        }
      }
      if (img.complete && img.naturalWidth > 0) {
        markLoaded();
      }
      stage.append(img, fallback);
      rec.stage = stage;
      rec.img = img;
      rec.fallback = fallback;
      rec.preview.replaceChildren(stage, rec.overlay);
      return;
    }

    if (mode === "color") {
      const swatch = el("div", "lib-card-swatch");
      const hex = el("span", "lib-card-hex mono kit-value");
      const colorBody = el("div", "lib-card-color", swatch, hex);
      rec.swatch = swatch;
      rec.hex = hex;
      rec.preview.replaceChildren(colorBody, rec.overlay);
      return;
    }

    const textPre = el("pre", "lib-card-text mono");
    rec.textPre = textPre;
    rec.preview.replaceChildren(textPre, rec.overlay);
  };

  const syncCardBadges = (rec: CardRecord, entry: LibraryEntryView, expiringSoon: boolean) => {
    const badgesKey = `${localeRev}|${entry.is_pinned ? 1 : 0}|${entry.is_saved ? 1 : 0}|${entry.click_through ? 1 : 0}|${expiringSoon ? 1 : 0}`;
    if (rec.badgesKey === badgesKey) return;
    rec.badgesKey = badgesKey;
    const nodes: Node[] = [];
    if (entry.is_pinned) {
      nodes.push(makeBadgeIcon(ICONS.pin, t("badgePinned"), true));
    }
    if (entry.is_saved) {
      nodes.push(makeBadgeIcon(ICONS.bookmark, t("badgeSaved"), true));
    }
    if (entry.click_through) {
      nodes.push(makeBadgeIcon(ICONS.pointer, t("badgeClickThrough"), false, "warn"));
    }
    if (expiringSoon) {
      const warn = el("span", "kit-badge lib-pill", t("badgeExpiringSoon"));
      warn.dataset.tone = "warn";
      warn.title = t("expiringSoonTip");
      nodes.push(warn);
    }
    rec.badges.replaceChildren(...nodes);
  };

  const syncCardRightBadge = (rec: CardRecord, entry: LibraryEntryView, mode: PreviewMode) => {
    const recording = mode === "recording";
    let nextKey = "";
    let badgeText = "";
    if (recording) {
      badgeText =
        entry.media_kind === "gif"
          ? t("badgeGif")
          : formatDuration(entry.duration_ms) || t("badgeMp4");
      nextKey = `rec|${badgeText}`;
    } else if (mode === "image" && entry.width > 0 && entry.height > 0) {
      badgeText = `${entry.width} × ${entry.height}`;
      nextKey = `dim|${badgeText}`;
    }
    if (rec.rightBadgeKey === nextKey) return;
    rec.rightBadgeKey = nextKey;

    if (!nextKey) {
      if (rec.rightBadge) {
        rec.rightBadge.remove();
        rec.rightBadge = null;
      }
      return;
    }

    if (recording) {
      const node = el(
        "span",
        "lib-card-media-badge mono kit-value",
        svgIcon([...PLAY_ICON], "0 0 24 24", true),
        badgeText,
      );
      if (rec.rightBadge) rec.rightBadge.replaceWith(node);
      else rec.overlay.append(node);
      rec.rightBadge = node;
      return;
    }

    if (rec.rightBadge && rec.rightBadge.classList.contains("lib-card-dim")) {
      rec.rightBadge.textContent = badgeText;
      return;
    }
    const node = el("span", "lib-card-dim mono kit-value", badgeText);
    if (rec.rightBadge) rec.rightBadge.replaceWith(node);
    else rec.overlay.append(node);
    rec.rightBadge = node;
  };

  const updateCard = (
    rec: CardRecord,
    entry: LibraryEntryView,
    key: string,
    expiringSoon: boolean,
    isConfirming: boolean,
    timeText: string,
  ) => {
    rec.entry = entry;
    rec.key = key;

    const mode = getPreviewMode(entry);
    const recording = mode === "recording";

    if (rec.previewMode !== mode) {
      populatePreviewContent(rec, entry, mode);
    }

    if (recording || mode === "image") {
      if (rec.img) {
        const nextSrc = mediaUrl("thumb", entry.id);
        if (rec.imgSrc !== nextSrc) {
          rec.imgSrc = nextSrc;
          rec.img.classList.remove("is-loaded");
          rec.img.hidden = false;
          if (rec.fallback) rec.fallback.hidden = true;
          rec.img.src = nextSrc;
        }
        const altText =
          entry.source_app || (recording ? t("sourceRecording") : sourceLabel(t, entry.source));
        if (rec.img.alt !== altText) rec.img.alt = altText;
        if (recording) {
          if (rec.img.style.transform) rec.img.style.transform = "";
          if (rec.img.dataset.rotated) delete rec.img.dataset.rotated;
        } else {
          const nextTransform = buildTransformCss(entry.transform);
          if (rec.img.style.transform !== nextTransform) {
            rec.img.style.transform = nextTransform;
          }
          if (Math.abs(entry.transform.rotation) % 180 === 90) {
            if (rec.img.dataset.rotated !== "1") rec.img.dataset.rotated = "1";
          } else if (rec.img.dataset.rotated) {
            delete rec.img.dataset.rotated;
          }
        }
      }
      if (rec.fallback) {
        const fallbackText = t("previewUnavailable");
        if (rec.fallback.textContent !== fallbackText) rec.fallback.textContent = fallbackText;
      }
    } else if (mode === "color") {
      const rawColor = entry.payload?.trim() || "";
      const validColor = safeCssColor(rawColor);
      if (rec.swatch) rec.swatch.style.backgroundColor = validColor ?? "";
      if (rec.hex) rec.hex.textContent = rawColor || "—";
    } else if (rec.textPre) {
      const excerpt = (entry.payload ?? entry.ocr_text ?? "").trim();
      rec.textPre.textContent = excerpt || t("sourceClipboardText");
    }

    syncCardBadges(rec, entry, expiringSoon);
    syncCardRightBadge(rec, entry, mode);

    const titleText =
      entry.source_app || (recording ? t("sourceRecording") : sourceLabel(t, entry.source));
    rec.el.setAttribute("aria-label", titleText);
    if (rec.appEl.textContent !== titleText) rec.appEl.textContent = titleText;
    const metaRight = timeText || formatBytes(entry.file_size) || "";
    if (rec.timeEl.textContent !== metaRight) rec.timeEl.textContent = metaRight;

    const snippetText = recording
      ? null
      : isImageSource(entry.source)
        ? entry.ocr_text
        : entry.translated_text;
    if (snippetText) {
      if (!rec.snippetEl) {
        rec.snippetEl = el("p", "lib-card-ocr", snippetText);
        rec.el.insertBefore(rec.snippetEl, rec.foot);
      } else if (rec.snippetEl.textContent !== snippetText) {
        rec.snippetEl.textContent = snippetText;
      }
    } else if (rec.snippetEl) {
      rec.snippetEl.remove();
      rec.snippetEl = null;
    }

    const showSize = recording || isImageSource(entry.source);
    if (showSize) {
      const sizeText = formatBytes(entry.file_size) || "";
      if (!rec.sizeEl) {
        rec.sizeEl = el("span", "lib-card-size mono kit-value", sizeText);
        rec.foot.insertBefore(rec.sizeEl, rec.actions);
      } else if (rec.sizeEl.textContent !== sizeText) {
        rec.sizeEl.textContent = sizeText;
      }
    } else if (rec.sizeEl) {
      rec.sizeEl.remove();
      rec.sizeEl = null;
    }

    if (recording) {
      if (rec.pinBtn) {
        rec.pinBtn.remove();
        rec.pinBtn = null;
      }
    } else {
      const pinLabel = entry.is_pinned ? t("locatePin") : t("pinEntry");
      if (!rec.pinBtn) {
        const pinBtn = makeIconAction(
          ICONS.pin,
          pinLabel,
          entry.is_pinned ? "is-active" : "",
          entry.is_pinned,
        );
        pinBtn.onclick = (e) => {
          e.stopPropagation();
          handlers.onPin(rec.entry.id);
        };
        rec.pinBtn = pinBtn;
        rec.actions.insertBefore(pinBtn, rec.saveBtn);
      } else {
        rec.pinBtn.classList.toggle("is-active", entry.is_pinned);
        rec.pinBtn.replaceChildren(svgIcon([...ICONS.pin], "0 0 24 24", entry.is_pinned));
        setTooltip(rec.pinBtn, pinLabel);
      }
    }

    const saveState = `${entry.is_saved ? 1 : 0}|${localeRev}`;
    if (rec.saveBtnState !== saveState) {
      rec.saveBtnState = saveState;
      rec.saveBtn.classList.toggle("is-active", entry.is_saved);
      rec.saveBtn.replaceChildren(svgIcon([...ICONS.bookmark], "0 0 24 24", entry.is_saved));
      setTooltip(rec.saveBtn, entry.is_saved ? t("unsaveEntry") : t("saveEntry"));
    }

    setTooltip(rec.copyBtn, recording ? t("detailCopyFile") : t("copyEntry"));

    const delState = `${isConfirming ? 1 : 0}|${localeRev}`;
    if (rec.delBtnState !== delState) {
      rec.delBtnState = delState;
      rec.delBtn.classList.toggle("is-confirming", isConfirming);
      rec.delBtn.replaceChildren(svgIcon([...(isConfirming ? ICONS.check : ICONS.trash)]));
      setTooltip(rec.delBtn, isConfirming ? t("confirmDeleteSaved") : t("deleteEntry"));
    }
  };

  const createCard = (
    entry: LibraryEntryView,
    key: string,
    expiringSoon: boolean,
    isConfirming: boolean,
    timeText: string,
  ): CardRecord => {
    const badges = el("div", "lib-card-badges");
    const overlay = el("div", "lib-card-overlay", badges);
    const preview = el("div", "lib-card-preview", overlay);
    const appEl = el("span", "lib-card-app");
    const timeEl = el("span", "lib-muted mono kit-value");
    const meta = el("div", "lib-card-meta", appEl, timeEl);

    const saveBtn = makeIconAction(ICONS.bookmark, "", "", false);
    const copyBtn = makeIconAction(ICONS.copy, "");
    const delBtn = makeIconAction(ICONS.trash, "", "sance-btn-del");
    const actions = el("div", "lib-card-actions", saveBtn, copyBtn, delBtn);
    const foot = el("div", "lib-card-foot", actions);
    const card = el("article", "lib-card", preview, meta, foot);
    card.tabIndex = 0;
    card.setAttribute("role", "button");

    const rec: CardRecord = {
      el: card,
      entry,
      key: "",
      badgesKey: "",
      rightBadgeKey: "",
      previewMode: getPreviewMode(entry),
      preview,
      stage: null,
      img: null,
      imgSrc: "",
      fallback: null,
      swatch: null,
      hex: null,
      textPre: null,
      overlay,
      badges,
      rightBadge: null,
      meta,
      appEl,
      timeEl,
      snippetEl: null,
      foot,
      sizeEl: null,
      actions,
      pinBtn: null,
      saveBtn,
      saveBtnState: "",
      copyBtn,
      copyTimer: null,
      delBtn,
      delBtnState: "",
    };

    saveBtn.onclick = (e) => {
      e.stopPropagation();
      handlers.onToggleSaved(rec.entry.id);
    };

    copyBtn.onclick = (e) => {
      e.stopPropagation();
      void handlers.onCopy(rec.entry).then((copied) => {
        if (!copied || !rec.copyBtn.isConnected) return;
        rec.copyBtn.replaceChildren(svgIcon([...ICONS.check]));
        rec.copyBtn.classList.add("is-active");
        if (rec.copyTimer !== null) window.clearTimeout(rec.copyTimer);
        rec.copyTimer = window.setTimeout(() => {
          rec.copyTimer = null;
          if (!rec.copyBtn.isConnected) return;
          rec.copyBtn.replaceChildren(svgIcon([...ICONS.copy]));
          rec.copyBtn.classList.remove("is-active");
        }, 900);
      });
    };

    delBtn.onclick = (e) => {
      e.stopPropagation();
      const target = rec.entry;
      if (target.is_saved && pendingDeleteId !== target.id) {
        pendingDeleteId = target.id;
        if (pendingDeleteTimer !== null) window.clearTimeout(pendingDeleteTimer);
        pendingDeleteTimer = window.setTimeout(() => {
          pendingDeleteId = null;
          pendingDeleteTimer = null;
          redraw();
        }, 2500);
        redraw();
        return;
      }
      pendingDeleteId = null;
      if (pendingDeleteTimer !== null) {
        window.clearTimeout(pendingDeleteTimer);
        pendingDeleteTimer = null;
      }
      handlers.onDelete(target.id);
    };

    card.onclick = () => handlers.onOpenDetail(rec.entry);
    card.onkeydown = (e) => {
      if (e.target !== card) return;
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        handlers.onOpenDetail(rec.entry);
      }
    };

    populatePreviewContent(rec, entry, rec.previewMode);
    updateCard(rec, entry, key, expiringSoon, isConfirming, timeText);
    return rec;
  };

  const renderEmpty = (): HTMLElement => {
    const hasQuery = search.trim().length > 0 || filter !== "all" || Boolean(sourceApp);
    const box = el("section", "lib-empty");
    const mark = svgIcon([...ICONS.capture]);
    box.append(mark, el("h2", "", hasQuery ? t("emptyNoMatch") : t("emptyTitle")));
    if (hasQuery) {
      const resetBtn = el("button", "kit-btn", t("resetFilter"));
      resetBtn.type = "button";
      resetBtn.onclick = () => {
        filter = "all";
        search = "";
        sourceApp = null;
        searchInput.value = "";
        appSelect.value = "";
        syncClearBtn();
        syncTabs();
        syncAppFilter();
        cancelSearchDebounce();
        emitQuery();
      };
      box.append(resetBtn);
    } else {
      const sc = lastBackend?.shortcuts;
      if (sc) {
        const row = el("div", "lib-shortcut-row");
        for (const [label, key] of [
          [t("shortcutCaptureLabel"), sc.capture.active],
          [t("shortcutPinLabel"), sc.pin.active],
          [t("shortcutRestoreLabel"), sc.restore.active],
        ] as const) {
          const capBox = el("span", "lib-cap-group");
          renderKeycaps(capBox, key, t("shortcutDisabled"));
          row.append(el("div", "lib-shortcut-chip", capBox, el("span", "lib-muted", label)));
        }
        box.append(row);

        const usesDefaultFn =
          /^F(?:1|3)$/i.test(sc.capture.active) || /^F(?:1|3)$/i.test(sc.pin.active);
        if (lastBackend?.platform === "macos" && usesDefaultFn) {
          box.append(el("p", "lib-fn-hint", t("macFnHint")));
        }
      }
    }
    return box;
  };

  const clearGridCards = () => {
    for (const rec of cardMap.values()) {
      clearCardTimers(rec);
    }
    cardMap.clear();
    gridEl.replaceChildren();
  };

  const mountMain = (nextMain: HTMLElement) => {
    if (currentMain === nextMain && nextMain.parentElement === body) return;
    if (currentMain) currentMain.remove();
    body.append(nextMain);
    currentMain = nextMain;
  };

  const redraw = () => {
    syncBanner();

    if (!lastSnapshot) {
      quotaEl.textContent = "";
      restoreBtn.hidden = true;
      appFilterWrap.hidden = true;
      clearGridCards();
      const nextEmpty = renderEmpty();
      emptyEl = nextEmpty;
      mountMain(nextEmpty);
      return;
    }

    const resetMissingApp = syncAppFilter();
    if (resetMissingApp && !lastSnapshot.entries.length) {
      return;
    }

    const used = formatBytes(lastSnapshot.total_bytes) || "0 B";
    const imgDays = lastSnapshot.retention_policy?.images.days ?? lastSnapshot.retention_days;
    const recDays = lastSnapshot.retention_policy?.recordings.days ?? null;
    const nextQuota =
      lastSnapshot.recording_count > 0
        ? t("quotaDualPool", {
            used,
            imgDays: imgDays ? t("quotaShortDays", { days: imgDays }) : t("quotaShortNever"),
            recDays: recDays ? t("quotaShortDays", { days: recDays }) : t("quotaShortNever"),
          })
        : imgDays
          ? t("quotaDays", { used, days: imgDays })
          : t("quotaNever", { used });
    if (quotaEl.textContent !== nextQuota) quotaEl.textContent = nextQuota;

    const clickThroughCount = lastSnapshot.click_through_count ?? 0;
    restoreBtn.hidden = clickThroughCount <= 0;
    if (clickThroughCount > 0) {
      const countText = String(clickThroughCount);
      if (restoreCountEl.textContent !== countText) restoreCountEl.textContent = countText;
      const label = t("restoreInteractiveCount", { count: clickThroughCount });
      setTooltip(restoreBtn, label);
    }

    const allLabel = lastSnapshot.total_count
      ? `${t("filterAll")} ${lastSnapshot.total_count}`
      : t("filterAll");
    const pinnedLabel = lastSnapshot.pinned_count
      ? `${t("filterPinned")} ${lastSnapshot.pinned_count}`
      : t("filterPinned");
    const savedLabel = lastSnapshot.saved_count
      ? `${t("filterSaved")} ${lastSnapshot.saved_count}`
      : t("filterSaved");
    if (tabAll.textContent !== allLabel) tabAll.textContent = allLabel;
    if (tabPinned.textContent !== pinnedLabel) tabPinned.textContent = pinnedLabel;
    if (tabSaved.textContent !== savedLabel) tabSaved.textContent = savedLabel;

    if (!lastSnapshot.entries.length) {
      clearGridCards();
      const nextEmpty = renderEmpty();
      emptyEl = nextEmpty;
      mountMain(nextEmpty);
      return;
    }

    if (emptyEl) {
      emptyEl = null;
    }
    mountMain(gridEl);

    const nowSec = Math.floor(Date.now() / 1000);
    const nextIds = new Set<string>();
    for (const entry of lastSnapshot.entries) {
      nextIds.add(entry.id);
    }

    // Remove disappeared cards first to avoid unnecessary DOM moves on deletions.
    for (const [id, rec] of cardMap) {
      if (!nextIds.has(id)) {
        clearCardTimers(rec);
        rec.el.remove();
        cardMap.delete(id);
      }
    }

    let cursor: ChildNode | null = gridEl.firstChild;
    for (const entry of lastSnapshot.entries) {
      const expiringSoon = isExpiringSoon(entry, nowSec);
      const isConfirming = pendingDeleteId === entry.id;
      const timeText = formatRelativeTime(t, entry.created_at, nowSec);
      const key = buildCardKey(entry, expiringSoon, isConfirming, timeText);
      let rec = cardMap.get(entry.id);
      if (!rec) {
        rec = createCard(entry, key, expiringSoon, isConfirming, timeText);
        cardMap.set(entry.id, rec);
      } else {
        rec.entry = entry;
        if (rec.key !== key) {
          updateCard(rec, entry, key, expiringSoon, isConfirming, timeText);
        }
      }
      if (rec.el === cursor) {
        cursor = cursor.nextSibling;
      } else {
        gridEl.insertBefore(rec.el, cursor);
      }
    }
  };

  applyStaticLabels();

  return {
    root,
    getFilter: () => filter,
    getSearch: () => search,
    getSourceApp: () => sourceApp,
    focusSearch: () => {
      searchInput.focus();
      searchInput.select();
    },
    clearSearch: () => {
      if (!searchInput.value) return;
      searchInput.value = "";
      search = "";
      syncClearBtn();
      cancelSearchDebounce();
      emitQuery();
    },
    setTranslator: (nextT) => {
      t = nextT;
      localeRev += 1;
      applyStaticLabels();
      redraw();
    },
    render: (snapshot, backend) => {
      lastSnapshot = snapshot;
      lastBackend = backend;
      redraw();
    },
  };
}
