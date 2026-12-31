import { formatShortcutParts } from "../kit/panel";
import type { Translator } from "../app/i18n";
import type { ItemSource, LibraryEntryView, TransformState } from "../model/types";

const SVG_NS = "http://www.w3.org/2000/svg";

const SAFE_COLOR_RE = /^(?:#[0-9a-fA-F]{3,8}|(?:rgb|hsl)a?\([\d.,\s%/+-]+\))$/;

export function isImageSource(source: ItemSource): boolean {
  return source === "capture" || source === "clipboard_image";
}

export function sourceLabel(t: Translator, source: ItemSource): string {
  if (source === "capture") return t("sourceCapture");
  if (source === "clipboard_image") return t("sourceClipboardImage");
  if (source === "clipboard_text") return t("sourceClipboardText");
  return t("sourceClipboardColor");
}

export function safeCssColor(raw: string | null | undefined): string | null {
  const val = raw?.trim();
  if (!val) return null;
  return SAFE_COLOR_RE.test(val) ? val : null;
}

export function buildTransformCss(transform: TransformState): string {
  const rot = Number.isFinite(transform.rotation) ? transform.rotation : 0;
  const sx = transform.flip_x ? -1 : 1;
  const sy = transform.flip_y ? -1 : 1;
  return `scaleX(${sx}) scaleY(${sy}) rotate(${rot}deg)`;
}

export function isExpiringSoon(entry: LibraryEntryView, nowSec = Math.floor(Date.now() / 1000)): boolean {
  if (entry.is_saved || entry.is_pinned || entry.expires_at == null) return false;
  return entry.expires_at - nowSec < 86400;
}

export function formatExpiryLabel(
  t: Translator,
  entry: LibraryEntryView,
  nowSec = Math.floor(Date.now() / 1000),
): string {
  if (entry.is_saved) return t("expiryPermanent");
  if (entry.is_pinned) return t("expiryPinned");
  if (entry.expires_at == null) return t("expiryPermanent");
  const remain = entry.expires_at - nowSec;
  if (remain <= 0) return t("expirySoon");
  if (remain < 86400) {
    return t("expiryInHours", { hours: Math.max(1, Math.ceil(remain / 3600)) });
  }
  return t("expiryInDays", { days: Math.max(1, Math.ceil(remain / 86400)) });
}

export function formatTimestamp(epochSec: number): string {
  if (!Number.isFinite(epochSec) || epochSec <= 0) return "";
  const d = new Date(epochSec * 1000);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatRelativeTime(
  t: Translator,
  epochSec: number,
  nowSec = Math.floor(Date.now() / 1000),
): string {
  if (!Number.isFinite(epochSec) || epochSec <= 0) return "";
  const diff = Math.max(0, nowSec - epochSec);
  if (diff < 60) return t("timeJustNow");
  if (diff < 3600) return t("timeMinutesAgo", { n: Math.floor(diff / 60) });
  if (diff < 86400) return t("timeHoursAgo", { n: Math.floor(diff / 3600) });
  if (diff < 172800) return t("timeYesterday");
  const d = new Date(epochSec * 1000);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

export const ICONS = {
  capture: [
    "M4 8V5a1 1 0 0 1 1-1h3",
    "M16 4h3a1 1 0 0 1 1 1v3",
    "M20 16v3a1 1 0 0 1-1 1h-3",
    "M8 20H5a1 1 0 0 1-1-1v-3",
    "M9 12h6",
    "M12 9v6",
  ],
  search: ["m21 21-4.35-4.35", "M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16Z"],
  close: ["M18 6 6 18", "m6 6 12 12"],
  pin: ["M12 17v5", "M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16h14v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"],
  bookmark: ["m19 21-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"],
  copy: ["M8 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2Z", "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"],
  check: ["M20 6 9 17l-5-5"],
  trash: ["M3 6h18", "M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6", "M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"],
  download: ["M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4", "m7 10 5 5 5-5", "M12 15V3"],
  ocr: ["M3 7V5a2 2 0 0 1 2-2h2", "M17 3h2a2 2 0 0 1 2 2v2", "M21 17v2a2 2 0 0 1-2 2h-2", "M7 21H5a2 2 0 0 1-2-2v-2", "M7 9h10", "M7 13h10", "M7 17h6"],
  translate: ["m5 8 6 6", "m4 14 6-6 2-3", "M2 5h12", "M7 2h1", "m22 22-5-10-5 10", "M14 18h6"],
  refresh: ["M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8", "M3 3v5h5", "M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16", "M16 16h5v5"],
  external: ["M15 3h6v6", "M10 14 21 3", "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"],
  chevronLeft: ["m15 18-6-6 6-6"],
  chevronRight: ["m9 18 6-6-6-6"],
  pointer: ["m4 4 7.07 17 2.51-7.39L21 11.07z"],
  clock: ["M12 6v6l4 2", "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20Z"],
} as const;

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className = "",
  ...children: Array<Node | string | null | undefined>
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  for (const child of children) {
    if (child !== null && child !== undefined) node.append(child);
  }
  return node;
}

export function svgIcon(paths: string[], viewBox = "0 0 24 24", fill = false): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", viewBox);
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("fill", "none");
  for (const d of paths) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    if (fill) p.setAttribute("fill", "currentColor");
    svg.append(p);
  }
  return svg;
}

export function brandMark(): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "10 12 44 40");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("fill", "currentColor");
  const p1 = document.createElementNS(SVG_NS, "path");
  p1.setAttribute("d", "M13 15H41V22.5H20.5V40.5H13Z");
  p1.setAttribute("fill-opacity", "0.55");
  const p2 = document.createElementNS(SVG_NS, "path");
  p2.setAttribute("d", "M51 49H23V41.5H43.5V23.5H51Z");
  svg.append(p1, p2);
  return svg;
}

export function renderKeycaps(
  container: HTMLElement,
  shortcut: string | null | undefined,
  emptyLabel: string,
  kbdClass = "sance-kbd",
) {
  container.replaceChildren();
  const parts = formatShortcutParts(shortcut);
  if (!parts.length) {
    const span = el("span", "lib-muted", emptyLabel);
    container.append(span);
    return;
  }
  for (const part of parts) {
    container.append(el("kbd", kbdClass, part));
  }
}

/**
 * Lightweight flat tooltip manager for WKWebView / WebView2 where native HTML
 * `title` tooltips are slow or suppressed inside borderless desktop windows.
 */
export function initFlatTooltips(): () => void {
  const tip = el("div", "sance-tip");
  tip.setAttribute("role", "tooltip");
  tip.hidden = true;

  let activeTarget: HTMLElement | null = null;
  let showTimer: number | null = null;
  let warmUntil = 0;

  const hide = () => {
    if (showTimer !== null) {
      window.clearTimeout(showTimer);
      showTimer = null;
    }
    activeTarget = null;
    tip.hidden = true;
  };

  const resolveHost = (target: HTMLElement): HTMLElement => {
    const dlg = target.closest("dialog[open]");
    return (dlg as HTMLElement) || document.body;
  };

  const showFor = (target: HTMLElement) => {
    if (!target.isConnected) {
      hide();
      return;
    }
    const text = (target.getAttribute("data-tip") || target.getAttribute("title") || "").trim();
    if (!text) {
      hide();
      return;
    }
    if (target.hasAttribute("title")) {
      target.setAttribute("data-tip", text);
      target.removeAttribute("title");
    }
    const host = resolveHost(target);
    if (tip.parentElement !== host) {
      host.append(tip);
    }
    tip.textContent = text;
    tip.hidden = false;

    const r = target.getBoundingClientRect();
    const tr = tip.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    let left = r.left + (r.width - tr.width) / 2;
    left = Math.max(8, Math.min(left, vw - tr.width - 8));
    let top = r.top - tr.height - 6;
    if (top < 8) {
      top = r.bottom + 6;
    }
    if (top + tr.height > vh - 8) {
      top = Math.max(8, r.top - tr.height - 6);
    }
    tip.style.left = `${Math.round(left)}px`;
    tip.style.top = `${Math.round(top)}px`;
    warmUntil = Date.now() + 450;
  };

  const findTipTarget = (node: EventTarget | null): HTMLElement | null => {
    if (!(node instanceof Element)) return null;
    const match = node.closest("[title],[data-tip]");
    if (!(match instanceof HTMLElement)) return null;
    if (match.tagName === "SELECT" || match.tagName === "INPUT") return null;
    return match;
  };

  const onOver = (e: PointerEvent) => {
    if (activeTarget && !activeTarget.isConnected) hide();
    const target = findTipTarget(e.target);
    if (!target || !target.isConnected) {
      if (activeTarget) hide();
      return;
    }
    if (target === activeTarget) return;
    if (showTimer !== null) {
      window.clearTimeout(showTimer);
      showTimer = null;
    }
    activeTarget = target;
    // Sync dynamic title updates if JS reassigned `.title`.
    const freshTitle = target.getAttribute("title");
    if (freshTitle) {
      target.setAttribute("data-tip", freshTitle);
      target.removeAttribute("title");
    }
    const delay = Date.now() < warmUntil ? 0 : 140;
    if (delay === 0) {
      showFor(target);
    } else {
      showTimer = window.setTimeout(() => {
        showTimer = null;
        if (activeTarget === target && target.isConnected) {
          showFor(target);
        } else if (activeTarget && !activeTarget.isConnected) {
          hide();
        }
      }, delay);
    }
  };

  const onOut = (e: PointerEvent) => {
    if (!activeTarget) return;
    if (!activeTarget.isConnected) {
      hide();
      return;
    }
    const rel = e.relatedTarget;
    if (rel instanceof Node && activeTarget.contains(rel)) return;
    hide();
  };

  const onFocusIn = (e: FocusEvent) => {
    if (activeTarget && !activeTarget.isConnected) hide();
    const target = findTipTarget(e.target);
    if (!target || !target.isConnected) {
      if (activeTarget) hide();
      return;
    }
    if (showTimer !== null) {
      window.clearTimeout(showTimer);
      showTimer = null;
    }
    activeTarget = target;
    showFor(target);
  };

  const onFocusOut = (e: FocusEvent) => {
    if (!activeTarget) return;
    if (!activeTarget.isConnected) {
      hide();
      return;
    }
    const rel = e.relatedTarget;
    if (rel instanceof Node && activeTarget.contains(rel)) return;
    hide();
  };

  document.addEventListener("pointerover", onOver, true);
  document.addEventListener("pointerout", onOut, true);
  document.addEventListener("focusin", onFocusIn, true);
  document.addEventListener("focusout", onFocusOut, true);
  document.addEventListener("pointerdown", hide, true);
  document.addEventListener("scroll", hide, true);
  window.addEventListener("keydown", hide, true);
  window.addEventListener("blur", hide);

  return () => {
    hide();
    tip.remove();
    document.removeEventListener("pointerover", onOver, true);
    document.removeEventListener("pointerout", onOut, true);
    document.removeEventListener("focusin", onFocusIn, true);
    document.removeEventListener("focusout", onFocusOut, true);
    document.removeEventListener("pointerdown", hide, true);
    document.removeEventListener("scroll", hide, true);
    window.removeEventListener("keydown", hide, true);
    window.removeEventListener("blur", hide);
  };
}

let activeMenuClose: (() => void) | null = null;

export function closeActiveKitMenu() {
  if (activeMenuClose) {
    const fn = activeMenuClose;
    activeMenuClose = null;
    fn();
  }
}

function openAnchoredKitMenu(
  trigger: HTMLButtonElement,
  items: Array<{ label: string; value: string; checked?: boolean; disabled?: boolean }>,
  onSelect: (value: string) => void,
  alignRight = false,
) {
  const wasOpen = trigger.getAttribute("aria-expanded") === "true";
  closeActiveKitMenu();
  if (wasOpen) return;

  const menu = el("div", "kit-menu sance-kit-menu");
  menu.setAttribute("role", "menu");
  const btns: HTMLButtonElement[] = [];

  const ac = new AbortController();
  const { signal } = ac;

  const close = () => {
    ac.abort();
    menu.remove();
    trigger.setAttribute("aria-expanded", "false");
    if (activeMenuClose === close) activeMenuClose = null;
  };
  activeMenuClose = close;

  for (const item of items) {
    const b = el("button", "", item.label);
    b.type = "button";
    b.setAttribute("role", item.checked !== undefined ? "menuitemradio" : "menuitem");
    if (item.checked !== undefined) b.setAttribute("aria-checked", String(item.checked));
    if (item.disabled) b.disabled = true;
    b.onclick = () => {
      close();
      onSelect(item.value);
      trigger.focus({ preventScroll: true });
    };
    btns.push(b);
    menu.append(b);
  }

  const host = (trigger.closest("dialog[open]") as HTMLElement) || document.body;
  host.append(menu);
  trigger.setAttribute("aria-expanded", "true");

  const position = () => {
    const box = trigger.getBoundingClientRect();
    const minW = Math.max(alignRight ? 136 : box.width, 136);
    menu.style.minWidth = `${Math.round(minW)}px`;
    const mw = menu.offsetWidth || minW;
    const mh = menu.offsetHeight || 160;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    let left = alignRight ? box.right - mw : box.left;
    left = Math.max(8, Math.min(left, vw - mw - 8));
    let top = box.bottom + 5;
    if (top + mh > vh - 8 && box.top - mh - 5 >= 8) {
      top = box.top - mh - 5;
    } else if (top + mh > vh - 8) {
      top = Math.max(8, vh - mh - 8);
    }
    menu.style.left = `${Math.round(left)}px`;
    menu.style.top = `${Math.round(top)}px`;
    menu.style.right = "auto";
  };
  position();

  const initial = btns.find((b) => b.getAttribute("aria-checked") === "true" && !b.disabled) ?? btns.find((b) => !b.disabled);
  initial?.focus({ preventScroll: true });

  document.addEventListener(
    "pointerdown",
    (e) => {
      const target = e.target as Node | null;
      if (!target || (!menu.contains(target) && !trigger.contains(target))) {
        close();
      }
    },
    { capture: true, signal },
  );
  window.addEventListener("resize", close, { signal });
  window.addEventListener("blur", close, { signal });
  document.addEventListener(
    "scroll",
    (e) => {
      if (e.target !== menu) close();
    },
    { capture: true, signal },
  );
  menu.addEventListener(
    "keydown",
    (e) => {
      if (e.key === "Escape" || e.key === "Tab") {
        e.preventDefault();
        e.stopPropagation();
        close();
        trigger.focus({ preventScroll: true });
        return;
      }
      const enabled = btns.filter((b) => !b.disabled);
      if (!enabled.length) return;
      const cur = enabled.indexOf(document.activeElement as HTMLButtonElement);
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const delta = e.key === "ArrowDown" ? 1 : -1;
        enabled[(cur + delta + enabled.length) % enabled.length]?.focus({ preventScroll: true });
      } else if (e.key === "Home") {
        e.preventDefault();
        enabled[0]?.focus({ preventScroll: true });
      } else if (e.key === "End") {
        e.preventDefault();
        enabled[enabled.length - 1]?.focus({ preventScroll: true });
      }
    },
    { signal },
  );
}

const kitSelectSyncers = new WeakMap<HTMLElement, () => void>();

export function syncKitSelects(root: ParentNode) {
  if (root instanceof HTMLElement) {
    kitSelectSyncers.get(root)?.();
  }
  root.querySelectorAll<HTMLElement>("[data-kit-select-wrap]").forEach((node) => {
    kitSelectSyncers.get(node)?.();
  });
}

export function kitSelectWrap(selectEl: HTMLSelectElement, extraClass = ""): HTMLDivElement {
  selectEl.hidden = true;
  selectEl.tabIndex = -1;
  selectEl.setAttribute("aria-hidden", "true");

  const labelSpan = el("span", "sance-select-label");
  const trigger = el("button", "sance-select-trigger", labelSpan);
  trigger.type = "button";
  trigger.setAttribute("aria-haspopup", "menu");
  trigger.setAttribute("aria-expanded", "false");

  const sync = () => {
    const selected =
      selectEl.selectedOptions[0] ??
      Array.from(selectEl.options).find((o) => o.value === selectEl.value && !o.hidden) ??
      Array.from(selectEl.options).find((o) => !o.hidden);
    labelSpan.textContent = selected?.textContent ?? "";
    trigger.disabled = selectEl.disabled;
    const aria = selectEl.getAttribute("aria-label");
    if (aria) trigger.setAttribute("aria-label", aria);
    const tip = selectEl.getAttribute("title");
    if (tip) {
      trigger.setAttribute("data-tip", tip);
      selectEl.removeAttribute("title");
    }
  };

  trigger.onclick = () => {
    if (selectEl.disabled) return;
    sync();
    const opts = Array.from(selectEl.options)
      .filter((o) => !o.hidden)
      .map((o) => ({
        label: o.textContent ?? o.value,
        value: o.value,
        checked: o.value === selectEl.value,
        disabled: o.disabled,
      }));
    openAnchoredKitMenu(
      trigger,
      opts,
      (next) => {
        if (selectEl.value !== next) {
          selectEl.value = next;
          sync();
          selectEl.dispatchEvent(new Event("change", { bubbles: true }));
        }
      },
      false,
    );
  };

  trigger.onkeydown = (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      trigger.click();
    }
  };

  selectEl.addEventListener("change", sync);

  const observer = new MutationObserver(() => sync());
  observer.observe(selectEl, {
    attributes: true,
    attributeFilter: ["disabled", "aria-label", "title"],
  });

  const wrap = el(
    "div",
    `kit-select${extraClass ? ` ${extraClass}` : ""}`,
    selectEl,
    trigger,
    svgIcon(["m6 9 6 6 6-6"]),
  );
  wrap.dataset.kitSelectWrap = "1";
  kitSelectSyncers.set(wrap, sync);
  sync();
  return wrap;
}

export function kitMoreMenu(
  getItems: () => Array<{ label: string; value: string }>,
  onPick: (value: string) => void,
  ariaLabel: string,
): HTMLButtonElement {
  const btn = el("button", "kit-more sance-more-btn", el("span", "", "⋯"));
  btn.type = "button";
  btn.setAttribute("aria-label", ariaLabel);
  btn.setAttribute("aria-haspopup", "menu");
  btn.setAttribute("aria-expanded", "false");
  btn.onclick = () => {
    openAnchoredKitMenu(
      btn,
      getItems().map((it) => ({ label: it.label, value: it.value })),
      onPick,
      true,
    );
  };
  return btn;
}
