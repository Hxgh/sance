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
  return `rotate(${rot}deg) scaleX(${sx}) scaleY(${sy})`;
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
  svg.setAttribute("viewBox", "3 3 58 58");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("fill", "currentColor");
  const p1 = document.createElementNS(SVG_NS, "path");
  p1.setAttribute("d", "M8 10H44V22H20V42H8Z");
  p1.setAttribute("fill-opacity", "0.72");
  const p2 = document.createElementNS(SVG_NS, "path");
  p2.setAttribute("d", "M56 54H20V42H44V22H56Z");
  svg.append(p1, p2);
  return svg;
}

export function renderKeycaps(
  container: HTMLElement,
  shortcut: string | null | undefined,
  emptyLabel: string,
) {
  container.replaceChildren();
  const parts = formatShortcutParts(shortcut);
  if (!parts.length) {
    const span = el("span", "lib-muted", emptyLabel);
    container.append(span);
    return;
  }
  for (const part of parts) {
    container.append(el("kbd", "sance-kbd", part));
  }
}
