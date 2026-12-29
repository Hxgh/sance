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
    onDelete: (id: string) => void;
    onRestoreInteractive: () => void;
    onRequestScreenPermission: () => void;
    onOpenSystemSettings: (pane: "screen_capture" | "accessibility") => void;
    onRelaunch: () => void;
  },
): LibraryView {
  let t = initialT;
  let filter: LibraryFilter = "all";
  let search = "";
  let lastSnapshot: LibrarySnapshot | null = null;
  let lastBackend: AppSnapshot | null = null;

  const searchInput = el("input", "lib-search");
  searchInput.type = "search";
  searchInput.setAttribute("autocomplete", "off");
  searchInput.oninput = () => {
    search = searchInput.value;
    handlers.onQueryChange(filter, search);
  };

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

  const restoreBtn = el("button", "kit-btn ghost lib-restore-btn");
  restoreBtn.type = "button";
  restoreBtn.hidden = true;
  restoreBtn.onclick = handlers.onRestoreInteractive;

  const quotaEl = el("span", "lib-quota mono kit-value");
  const controls = el("div", "lib-controls", tabs, el("div", "lib-spacer"), restoreBtn, quotaEl);
  const toolbar = el("div", "lib-toolbar", searchInput, controls);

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
    tabAll.textContent = t("filterAll");
    tabPinned.textContent = t("filterPinned");
    tabSaved.textContent = t("filterSaved");
    restoreBtn.textContent = t("restoreInteractive");
    syncTabs();
  };

  const renderPermissionBanner = (): HTMLElement | null => {
    if (
      lastBackend?.platform !== "macos" ||
      !lastBackend.permissions ||
      lastBackend.permissions.screen_capture
    ) {
      return null;
    }
    const grantBtn = el("button", "kit-btn", t("grantPermission"));
    grantBtn.type = "button";
    grantBtn.onclick = () => handlers.onRequestScreenPermission();

    const openBtn = el("button", "kit-btn ghost", t("openSystemSettings"));
    openBtn.type = "button";
    openBtn.onclick = () => handlers.onOpenSystemSettings("screen_capture");

    const relaunchBtn = el("button", "kit-btn ghost", t("relaunchApp"));
    relaunchBtn.type = "button";
    relaunchBtn.onclick = () => handlers.onRelaunch();

    const icon = svgIcon([
      "M12 9v4",
      "M12 17h.01",
      "M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z",
    ]);

    return el(
      "div",
      "lib-perm-banner",
      icon,
      el("span", "lib-perm-text", t("screenPermBanner")),
      el("div", "lib-perm-actions", grantBtn, openBtn, relaunchBtn),
    );
  };

  const renderPreview = (entry: LibraryEntryView): HTMLElement => {
    const badges = el("div", "lib-card-badges");
    if (entry.is_pinned) badges.append(el("span", "kit-badge lib-pill", t("badgePinned")));
    if (entry.is_saved) badges.append(el("span", "kit-badge lib-pill", t("badgeSaved")));
    if (entry.click_through) {
      badges.append(el("span", "kit-badge lib-pill", t("badgeClickThrough")));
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
    const sizeText = isImageSource(entry.source)
      ? formatBytes(entry.file_size) || "0 B"
      : sourceLabel(t, entry.source);

    const meta = el(
      "div",
      "lib-card-meta",
      el("span", "lib-card-app", titleText),
      el("span", "lib-muted mono kit-value", sizeText),
    );

    const snippetText = isImageSource(entry.source) ? entry.ocr_text : entry.translated_text;
    const snippet = snippetText ? el("p", "lib-card-ocr", snippetText) : null;

    const pinBtn = el(
      "button",
      "kit-btn ghost",
      entry.is_pinned ? t("locatePin") : t("pinEntry"),
    );
    pinBtn.type = "button";
    pinBtn.onclick = (e) => {
      e.stopPropagation();
      handlers.onPin(entry.id);
    };

    const saveBtn = el(
      "button",
      "kit-btn ghost",
      entry.is_saved ? t("unsaveEntry") : t("saveEntry"),
    );
    saveBtn.type = "button";
    saveBtn.onclick = (e) => {
      e.stopPropagation();
      handlers.onToggleSaved(entry.id);
    };

    const delBtn = el("button", "kit-btn ghost sance-btn-del", t("deleteEntry"));
    delBtn.type = "button";
    delBtn.onclick = (e) => {
      e.stopPropagation();
      handlers.onDelete(entry.id);
    };

    const actions = el("div", "lib-card-actions", pinBtn, saveBtn, delBtn);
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
    const mark = svgIcon([
      "M4 8V5a1 1 0 0 1 1-1h3",
      "M16 4h3a1 1 0 0 1 1 1v3",
      "M20 16v3a1 1 0 0 1-1 1h-3",
      "M8 20H5a1 1 0 0 1-1-1v-3",
    ]);
    box.append(mark, el("h2", "", hasQuery ? t("emptyNoMatch") : t("emptyTitle")));
    if (!hasQuery) {
      box.append(el("p", "lib-muted", t("emptySub")));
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
      restoreBtn.textContent = t("restoreInteractiveCount", { count: clickThroughCount });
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
  };

  applyStaticLabels();

  return {
    root,
    getFilter: () => filter,
    getSearch: () => search,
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
