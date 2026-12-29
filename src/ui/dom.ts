import { formatShortcutParts } from "../kit/panel";

const SVG_NS = "http://www.w3.org/2000/svg";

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
  svg.setAttribute("viewBox", "0 0 64 64");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("fill", "currentColor");
  const p1 = document.createElementNS(SVG_NS, "path");
  p1.setAttribute("d", "M10 10H28V16H16V28H10Z");
  const p2 = document.createElementNS(SVG_NS, "path");
  p2.setAttribute("d", "M54 54H36V48H48V36H54Z");
  const r = document.createElementNS(SVG_NS, "rect");
  r.setAttribute("x", "22");
  r.setAttribute("y", "22");
  r.setAttribute("width", "20");
  r.setAttribute("height", "20");
  r.setAttribute("rx", "2.5");
  svg.append(p1, p2, r);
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
