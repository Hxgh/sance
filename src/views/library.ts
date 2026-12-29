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
  renderKeycaps,
  safeCssColor,
  sourceLabel,
  svgIcon,
} from "../ui/dom";

export interface LibraryView {
  root: HTMLElement;
  getFilter: () => LibraryFilter;
  getSearch: () => string;
  focusSearch: () => void;
  clearSearch: () => void;
  setTranslator: (t: Translator) => void;
  render: (snapshot: LibrarySnapshot | null, backend: AppSnapshot | null) => void;
}

export function createLibraryView(
  initialT: Translator,
  handlers: {
    onQueryChange: (filter: LibraryFilter, search: string) => void;
    onOpenDetail: (entry: LibraryEntryView) => void;
    onPin: (id: string) => void;
    onToggleSaved: (id: string) => void;
    onCopy: (entry: LibraryEntryView) => Promise<void>;
    onDelete: (id: string) => void;
    onRestoreInteractive: () => void;
    onOpenPermissions: () => void;
  },
): LibraryView {
  let t = initialT;
  let filter: LibraryFilter = "all";
  let search = "";
  let lastSnapshot: LibrarySnapshot | null = null;
  let lastBackend: AppSnapshot | null = null;
  let searchTimer: number | null = null;
  let pendingDeleteId: string | null = null;
  let pendingDeleteTimer: number | null = null;

  const searchInput = el("input", "lib-search");
  searchInput.type = "search";
  searchInput.setAttribute("autocomplete", "off");

  const searchClearBtn = el("button", "lib-search-clear", svgIcon([...ICONS.close]));
  searchClearBtn.type = "button";
  searchClearBtn.hidden = true;

  const syncClearBtn = () => {
    searchClearBtn.hidden = !searchInput.value.length;
  };

  const emitSearchDebounced = () => {
    if (searchTimer !== null) window.clearTimeout(searchTimer);
    searchTimer = window.setTimeout(() => {
      searchTimer = null;
      handlers.onQueryChange(filter, search);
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
    if (searchTimer !== null) {
      window.clearTimeout(searchTimer);
      searchTimer = null;
    }
    handlers.onQueryChange(filter, search);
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
      handlers.onQueryChange(filter, search);
    };
    return btn;
  };

  const tabAll = makeTab("all");
  const tabPinned = makeTab("pinned");
  const tabSaved = makeTab("saved");
  const tabs = el("div", "lib-tabs", tabAll, tabPinned, tabSaved);

  const restoreCountEl = el("span", "mono kit-value");
  const restoreBtn = el("button", "kit-btn ghost lib-restore-btn", svgIcon([...ICONS.pointer]), restoreCountEl);
  restoreBtn.type = "button";
  restoreBtn.hidden = true;
  restoreBtn.onclick = handlers.onRestoreInteractive;

  const quotaEl = el("span", "lib-quota mono kit-value");
  const controls = el("div", "lib-controls", tabs, el("div", "lib-spacer"), restoreBtn, quotaEl);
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

  const applyStaticLabels = () => {
    searchInput.placeholder = t("searchPlaceholder");
    searchInput.setAttribute("aria-label", t("searchPlaceholder"));
    searchClearBtn.setAttribute("aria-label", t("clearSearch"));
    searchClearBtn.title = t("clearSearch");
    tabAll.textContent = t("filterAll");
    tabPinned.textContent = t("filterPinned");
    tabSaved.textContent = t("filterSaved");
    restoreBtn.setAttribute("aria-label", t("restoreInteractive"));
    restoreBtn.title = t("restoreInteractive");
    syncTabs();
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

  const renderPreview = (entry: LibraryEntryView): HTMLElement => {
    const badges = el("div", "lib-card-badges");
    if (entry.is_pinned) {
      badges.append(makeBadgeIcon(ICONS.pin, t("badgePinned"), true));
    }
    if (entry.is_saved) {
      badges.append(makeBadgeIcon(ICONS.bookmark, t("badgeSaved"), true));
    }
    if (entry.click_through) {
      badges.append(makeBadgeIcon(ICONS.pointer, t("badgeClickThrough"), false, "warn"));
    }
    if (isExpiringSoon(entry)) {
      const warn = el("span", "kit-badge lib-pill", t("badgeExpiringSoon"));
      warn.dataset.tone = "warn";
      warn.title = t("expiringSoonTip");
      badges.append(warn);
    }

    const preview = el("div", "lib-card-preview");

    if (isImageSource(entry.source)) {
      const stage = el("div", "lib-card-media");
      const img = el("img", "lib-card-img");
      img.loading = "lazy";
      img.decoding = "async";
      img.src = mediaUrl("thumb", entry.id);
      img.alt = entry.source_app || sourceLabel(t, entry.source);
      img.style.transform = buildTransformCss(entry.transform);
      if (Math.abs(entry.transform.rotation) % 180 === 90) {
        img.dataset.rotated = "1";
      }
      const fallback = el("span", "lib-card-fallback", t("previewUnavailable"));
      fallback.hidden = true;
      const markLoaded = () => img.classList.add("is-loaded");
      if (img.complete && img.naturalWidth > 0) {
        markLoaded();
      } else {
        img.onload = markLoaded;
      }
      img.onerror = () => {
        img.hidden = true;
        fallback.hidden = false;
      };
      stage.append(img, fallback);
      preview.append(stage);
      const overlay = el(
        "div",
        "lib-card-overlay",
        badges,
        entry.width > 0 && entry.height > 0
          ? el("span", "lib-card-dim mono kit-value", `${entry.width} × ${entry.height}`)
          : null,
      );
      preview.append(overlay);
      return preview;
    }

    if (entry.source === "clipboard_color") {
      const rawColor = entry.payload?.trim() || "";
      const validColor = safeCssColor(rawColor);
      const swatch = el("div", "lib-card-swatch");
      if (validColor) swatch.style.backgroundColor = validColor;
      const colorBody = el(
        "div",
        "lib-card-color",
        swatch,
        el("span", "lib-card-hex mono kit-value", rawColor || "—"),
      );
      preview.append(colorBody, el("div", "lib-card-overlay", badges));
      return preview;
    }

    const excerpt = (entry.payload ?? entry.ocr_text ?? "").trim();
    preview.append(
      el("pre", "lib-card-text mono", excerpt || t("sourceClipboardText")),
      el("div", "lib-card-overlay", badges),
    );
    return preview;
  };

  const renderCard = (entry: LibraryEntryView) => {
    const preview = renderPreview(entry);
    const titleText = entry.source_app || sourceLabel(t, entry.source);
    const timeText = formatRelativeTime(t, entry.created_at);

    const meta = el(
      "div",
      "lib-card-meta",
      el("span", "lib-card-app", titleText),
      el("span", "lib-muted mono kit-value", timeText || formatBytes(entry.file_size) || ""),
    );

    const snippetText = isImageSource(entry.source) ? entry.ocr_text : entry.translated_text;
    const snippet = snippetText ? el("p", "lib-card-ocr", snippetText) : null;

    const pinBtn = makeIconAction(
      ICONS.pin,
      entry.is_pinned ? t("locatePin") : t("pinEntry"),
      entry.is_pinned ? "is-active" : "",
      entry.is_pinned,
    );
    pinBtn.onclick = (e) => {
      e.stopPropagation();
      handlers.onPin(entry.id);
    };

    const saveBtn = makeIconAction(
      ICONS.bookmark,
      entry.is_saved ? t("unsaveEntry") : t("saveEntry"),
      entry.is_saved ? "is-active" : "",
      entry.is_saved,
    );
    saveBtn.onclick = (e) => {
      e.stopPropagation();
      handlers.onToggleSaved(entry.id);
    };

    const copyBtn = makeIconAction(ICONS.copy, t("copyEntry"));
    copyBtn.onclick = (e) => {
      e.stopPropagation();
      void handlers.onCopy(entry).then(() => {
        copyBtn.replaceChildren(svgIcon([...ICONS.check]));
        copyBtn.classList.add("is-active");
        window.setTimeout(() => {
          copyBtn.replaceChildren(svgIcon([...ICONS.copy]));
          copyBtn.classList.remove("is-active");
        }, 900);
      });
    };

    const isConfirming = pendingDeleteId === entry.id;
    const delBtn = makeIconAction(
      isConfirming ? ICONS.check : ICONS.trash,
      isConfirming ? t("confirmDeleteSaved") : t("deleteEntry"),
      isConfirming ? "sance-btn-del is-confirming" : "sance-btn-del",
    );
    delBtn.onclick = (e) => {
      e.stopPropagation();
      if (entry.is_saved && pendingDeleteId !== entry.id) {
        pendingDeleteId = entry.id;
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
      handlers.onDelete(entry.id);
    };

    const sizeBadge = isImageSource(entry.source)
      ? el("span", "lib-card-size mono kit-value", formatBytes(entry.file_size) || "")
      : null;

    const actions = el(
      "div",
      "lib-card-foot",
      sizeBadge,
      el("div", "lib-card-actions", pinBtn, saveBtn, copyBtn, delBtn),
    );

    const card = el("article", "lib-card", preview, meta, snippet, actions);
    card.tabIndex = 0;
    card.setAttribute("role", "button");
    card.setAttribute("aria-label", titleText);
    card.onclick = () => handlers.onOpenDetail(entry);
    card.onkeydown = (e) => {
      if (e.target !== card) return;
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        handlers.onOpenDetail(entry);
      }
    };
    return card;
  };

  const renderEmpty = (): HTMLElement => {
    const hasQuery = search.trim().length > 0 || filter !== "all";
    const box = el("section", "lib-empty");
    const mark = svgIcon([...ICONS.capture]);
    box.append(mark, el("h2", "", hasQuery ? t("emptyNoMatch") : t("emptyTitle")));
    if (hasQuery) {
      const resetBtn = el("button", "kit-btn", t("resetFilter"));
      resetBtn.type = "button";
      resetBtn.onclick = () => {
        filter = "all";
        search = "";
        searchInput.value = "";
        syncClearBtn();
        syncTabs();
        handlers.onQueryChange(filter, search);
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

  const redraw = () => {
    const scrollTop = body.scrollTop;
    const banner = renderPermissionBanner();

    if (!lastSnapshot) {
      quotaEl.textContent = "";
      restoreBtn.hidden = true;
      const frag = el("div", "lib-body-inner");
      if (banner) frag.append(banner);
      frag.append(renderEmpty());
      body.replaceChildren(frag);
      return;
    }

    const used = formatBytes(lastSnapshot.total_bytes) || "0 B";
    quotaEl.textContent = lastSnapshot.retention_days
      ? t("quotaDays", { used, days: lastSnapshot.retention_days })
      : t("quotaNever", { used });

    const clickThroughCount = lastSnapshot.click_through_count ?? 0;
    restoreBtn.hidden = clickThroughCount <= 0;
    if (clickThroughCount > 0) {
      restoreCountEl.textContent = String(clickThroughCount);
      const label = t("restoreInteractiveCount", { count: clickThroughCount });
      restoreBtn.title = label;
      restoreBtn.setAttribute("aria-label", label);
    }

    tabAll.textContent = lastSnapshot.total_count
      ? `${t("filterAll")} ${lastSnapshot.total_count}`
      : t("filterAll");
    tabPinned.textContent = lastSnapshot.pinned_count
      ? `${t("filterPinned")} ${lastSnapshot.pinned_count}`
      : t("filterPinned");
    tabSaved.textContent = lastSnapshot.saved_count
      ? `${t("filterSaved")} ${lastSnapshot.saved_count}`
      : t("filterSaved");

    const nodes: Node[] = [];
    if (banner) nodes.push(banner);

    if (!lastSnapshot.entries.length) {
      nodes.push(renderEmpty());
    } else {
      const grid = el("div", "lib-grid");
      for (const entry of lastSnapshot.entries) {
        grid.append(renderCard(entry));
      }
      nodes.push(grid);
    }
    body.replaceChildren(...nodes);
    body.scrollTop = scrollTop;
  };

  applyStaticLabels();

  return {
    root,
    getFilter: () => filter,
    getSearch: () => search,
    focusSearch: () => {
      searchInput.focus();
      searchInput.select();
    },
    clearSearch: () => {
      if (!searchInput.value) return;
      searchInput.value = "";
      search = "";
      syncClearBtn();
      if (searchTimer !== null) {
        window.clearTimeout(searchTimer);
        searchTimer = null;
      }
      handlers.onQueryChange(filter, search);
    },
    setTranslator: (nextT) => {
      t = nextT;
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
