import { formatBytes } from "../kit/panel";
import type { Translator } from "../app/i18n";
import type {
  LibraryEntryView,
  LibraryFilter,
  LibrarySnapshot,
  ShortcutSet,
} from "../model/types";
import { el, renderKeycaps, svgIcon } from "../ui/dom";

export interface LibraryView {
  root: HTMLElement;
  getFilter: () => LibraryFilter;
  getSearch: () => string;
  setTranslator: (t: Translator) => void;
  render: (snapshot: LibrarySnapshot | null, shortcuts: ShortcutSet | null) => void;
}

export function createLibraryView(
  initialT: Translator,
  handlers: {
    onQueryChange: (filter: LibraryFilter, search: string) => void;
    onToggleSaved: (id: string) => void;
    onDelete: (id: string) => void;
    onRestoreInteractive: () => void;
  },
): LibraryView {
  let t = initialT;
  let filter: LibraryFilter = "all";
  let search = "";
  let lastSnapshot: LibrarySnapshot | null = null;
  let lastShortcuts: ShortcutSet | null = null;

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

  const quotaEl = el("span", "lib-quota mono");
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

  const renderCard = (entry: LibraryEntryView) => {
    const badges = el("div", "lib-card-badges");
    if (entry.is_pinned) badges.append(el("span", "kit-badge", t("badgePinned")));
    if (entry.is_saved) badges.append(el("span", "kit-badge", t("badgeSaved")));
    if (entry.click_through) badges.append(el("span", "kit-badge", t("badgeClickThrough")));

    const preview = el(
      "div",
      "lib-card-preview",
      badges,
      el("span", "lib-card-dim mono", `${entry.width} × ${entry.height}`),
    );

    const meta = el(
      "div",
      "lib-card-meta",
      el("span", "lib-card-app", entry.source_app || entry.source),
      el("span", "lib-muted mono", formatBytes(entry.file_size) || "0 B"),
    );

    const saveBtn = el(
      "button",
      "kit-btn ghost",
      entry.is_saved ? t("unsaveEntry") : t("saveEntry"),
    );
    saveBtn.type = "button";
    saveBtn.onclick = () => handlers.onToggleSaved(entry.id);

    const delBtn = el("button", "kit-btn ghost", t("deleteEntry"));
    delBtn.type = "button";
    delBtn.onclick = () => handlers.onDelete(entry.id);

    const actions = el("div", "lib-card-actions", saveBtn, delBtn);
    const snippet = entry.ocr_text
      ? el("p", "lib-card-ocr", entry.ocr_text)
      : null;

    return el("article", "lib-card", preview, meta, snippet, actions);
  };

  const renderEmpty = () => {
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
      if (lastShortcuts) {
        const row = el("div", "lib-shortcut-row");
        for (const [label, key] of [
          [t("shortcutCaptureLabel"), lastShortcuts.capture.active],
          [t("shortcutPinLabel"), lastShortcuts.pin.active],
          [t("shortcutRestoreLabel"), lastShortcuts.restore.active],
        ] as const) {
          const capBox = el("span", "lib-cap-group");
          renderKeycaps(capBox, key, t("shortcutDisabled"));
          row.append(el("div", "lib-shortcut-chip", capBox, el("span", "lib-muted", label)));
        }
        box.append(row);
      }
    }
    body.replaceChildren(box);
  };

  const redraw = () => {
    if (!lastSnapshot) {
      quotaEl.textContent = "";
      restoreBtn.hidden = true;
      renderEmpty();
      return;
    }

    const used = formatBytes(lastSnapshot.total_bytes) || "0 B";
    quotaEl.textContent = lastSnapshot.retention_days
      ? t("quotaDays", { used, days: lastSnapshot.retention_days })
      : t("quotaNever", { used });

    const anyClickThrough = lastSnapshot.entries.some((e) => e.click_through);
    restoreBtn.hidden = !anyClickThrough;

    tabAll.textContent = lastSnapshot.total_count
      ? `${t("filterAll")} ${lastSnapshot.total_count}`
      : t("filterAll");
    tabPinned.textContent = lastSnapshot.pinned_count
      ? `${t("filterPinned")} ${lastSnapshot.pinned_count}`
      : t("filterPinned");
    tabSaved.textContent = lastSnapshot.saved_count
      ? `${t("filterSaved")} ${lastSnapshot.saved_count}`
      : t("filterSaved");

    if (!lastSnapshot.entries.length) {
      renderEmpty();
      return;
    }
    const grid = el("div", "lib-grid");
    for (const entry of lastSnapshot.entries) {
      grid.append(renderCard(entry));
    }
    body.replaceChildren(grid);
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
    render: (snapshot, shortcuts) => {
      lastSnapshot = snapshot;
      lastShortcuts = shortcuts;
      redraw();
    },
  };
}
