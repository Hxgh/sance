import { describeUpdateTrigger } from "../kit/panel";
import type { Translator } from "../app/i18n";
import type { UpdateState } from "../model/types";
import { brandMark, el, svgIcon } from "../ui/dom";

const SVG_NS = "http://www.w3.org/2000/svg";

export interface TopbarView {
  root: HTMLElement;
  winControls: HTMLElement;
  setTranslator: (t: Translator) => void;
  renderUpdate: (u: UpdateState) => void;
}

export function createTopbar(
  initialT: Translator,
  handlers: {
    onOpenSettings: () => void;
    onOpenUpdate: () => void;
  },
): TopbarView {
  let t = initialT;

  const titleEl = el("strong", "", t("appName"));
  const brand = el("div", "kit-brand", brandMark(), titleEl);
  brand.setAttribute("data-tauri-drag-region", "");

  const updateIcon = svgIcon(["M12 17V3", "m6 11 6 6 6-6", "M19 21H5"]);
  const ringSvg = document.createElementNS(SVG_NS, "svg");
  ringSvg.setAttribute("viewBox", "0 0 24 24");
  ringSvg.setAttribute("aria-hidden", "true");
  ringSvg.classList.add("kit-update-ring");
  const track = document.createElementNS(SVG_NS, "circle");
  track.setAttribute("cx", "12");
  track.setAttribute("cy", "12");
  track.setAttribute("r", "10.25");
  track.classList.add("kit-update-ring-track");
  const fill = document.createElementNS(SVG_NS, "circle");
  fill.setAttribute("cx", "12");
  fill.setAttribute("cy", "12");
  fill.setAttribute("r", "10.25");
  fill.classList.add("kit-update-ring-fill");
  fill.setAttribute("stroke-dasharray", "64.403");
  fill.setAttribute("stroke-dashoffset", "64.403");
  ringSvg.append(track, fill);
  ringSvg.setAttribute("hidden", "");

  const dot = el("span", "kit-update-dot");
  dot.hidden = true;

  const updateBtn = el("button", "kit-icon-btn kit-update-btn ghost");
  updateBtn.type = "button";
  updateBtn.hidden = true;
  updateBtn.append(updateIcon, ringSvg, dot);
  updateBtn.onclick = handlers.onOpenUpdate;

  const settingsSvg = svgIcon(["M20 7h-9", "M14 17H5"]);
  for (const [cx, cy] of [["17", "17"], ["7", "7"]]) {
    const c = document.createElementNS(SVG_NS, "circle");
    c.setAttribute("cx", cx);
    c.setAttribute("cy", cy);
    c.setAttribute("r", "3");
    settingsSvg.append(c);
  }

  const settingsBtn = el("button", "kit-icon-btn ghost");
  settingsBtn.type = "button";
  settingsBtn.append(settingsSvg);
  settingsBtn.onclick = handlers.onOpenSettings;

  const toolbar = el("div", "kit-toolbar", updateBtn, settingsBtn);
  toolbar.setAttribute("data-tauri-drag-region", "");

  const minBtn = el("button", "kit-win-btn", svgIcon(["M1.5 5h7"], "0 0 10 10"));
  minBtn.type = "button";
  minBtn.setAttribute("data-win-min", "");

  const maxBtn = el("button", "kit-win-btn", svgIcon(["M1.5 1.5h7v7h-7z"], "0 0 10 10"));
  maxBtn.type = "button";
  maxBtn.setAttribute("data-win-max", "");

  const closeBtn = el("button", "kit-win-btn kit-win-close", svgIcon(["M2 2l6 6M8 2L2 8"], "0 0 10 10"));
  closeBtn.type = "button";
  closeBtn.setAttribute("data-win-close", "");

  const winControls = el("div", "kit-win-controls", minBtn, maxBtn, closeBtn);
  winControls.setAttribute("data-win-controls", "");
  winControls.hidden = true;

  const root = el("header", "kit-bar", brand, toolbar, winControls);
  root.id = "topbar";
  root.setAttribute("data-tauri-drag-region", "");

  const applyLabels = () => {
    titleEl.textContent = t("appName");
    settingsBtn.setAttribute("aria-label", t("settings"));
    settingsBtn.title = t("settings");
    minBtn.setAttribute("aria-label", t("minimize"));
    minBtn.title = t("minimize");
    maxBtn.setAttribute("aria-label", t("maximize"));
    maxBtn.title = t("maximize");
    closeBtn.setAttribute("aria-label", t("close"));
    closeBtn.title = t("close");
  };
  applyLabels();

  return {
    root,
    winControls,
    setTranslator: (nextT) => {
      t = nextT;
      applyLabels();
    },
    renderUpdate: (u) => {
      const trig = describeUpdateTrigger(u);
      updateBtn.hidden = !trig.visible;
      updateBtn.classList.toggle("is-ready", trig.tone === "ready" || trig.tone === "restart_required");
      updateBtn.classList.toggle("is-error", trig.tone === "error");
      updateBtn.classList.toggle("is-paused", trig.tone === "paused");
      updateBtn.classList.toggle("is-indeterminate", trig.tone === "downloading" && trig.spinning);
      updateBtn.classList.toggle("is-installing", trig.tone === "installing");
      if (trig.showRing) ringSvg.removeAttribute("hidden");
      else ringSvg.setAttribute("hidden", "");
      fill.setAttribute("stroke-dasharray", trig.ringDasharray);
      fill.style.strokeDashoffset = trig.spinning ? "" : String(trig.ringOffset);
      dot.hidden = !trig.showDot;
      const tip = trig.visible ? t("viewUpdate") : t("check");
      updateBtn.setAttribute("aria-label", tip);
      updateBtn.title = tip;
    },
  };
}
