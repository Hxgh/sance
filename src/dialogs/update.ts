import {
  bindDialogBackdropClose,
  formatBytes,
  formatShortDate,
  formatUpdateProgress,
  formatUpdateTrustLine,
  formatVersionTransition,
  renderReleaseNotes,
  shouldAutoCloseUpdateModal,
} from "../kit/panel";
import type { Translator } from "../app/i18n";
import type { UpdateState } from "../model/types";
import { el, svgIcon } from "../ui/dom";

export const RELEASES_URL = "https://github.com/Hxgh/sance/releases";

export interface UpdateDialogView {
  dialog: HTMLDialogElement;
  open: () => void;
  close: () => void;
  render: (u: UpdateState, currentVersion: string) => void;
  showToast: (text: string) => void;
  setTranslator: (t: Translator) => void;
  dispose: () => void;
}

export function createUpdateDialog(
  initialT: Translator,
  handlers: {
    onAutoUpdate: () => void;
    onDownload: () => void;
    onPause: () => void;
    onCancel: () => void;
    onInstall: () => void;
    onRetryCheck: () => void;
    onOpenUrl: (url: string) => void;
    getLocale: () => string;
  },
): UpdateDialogView {
  let t = initialT;
  let lastState: UpdateState = { status: "idle" };
  let lastVersion = "";
  let toastTimer: number | null = null;

  const titleEl = el("strong", "");
  titleEl.id = "updateModalTitle";
  const badgeEl = el("span", "kit-badge");
  badgeEl.hidden = true;
  const metaEl = el("span", "kit-modal-meta");
  const head = el("div", "kit-modal-head", el("div", "kit-modal-title-row", titleEl, badgeEl), metaEl);

  const closeX = el("button", "kit-btn ghost", svgIcon(["M18 6 6 18", "m6 6 12 12"]));
  closeX.type = "button";
  closeX.onclick = () => {
    if (lastState.status !== "installing") dialog.close();
  };

  const header = el("header", "", head, closeX);
  const bodyEl = el("div", "kit-modal-body");
  const linkBtn = el("button", "kit-btn ghost", t("openGithub"));
  linkBtn.type = "button";
  const actionsEl = el("div", "kit-modal-actions");
  const footer = el("footer", "", linkBtn, actionsEl);

  const toastEl = el("div", "kit-toast");
  toastEl.hidden = true;
  const showToast = (text: string) => {
    toastEl.textContent = text;
    toastEl.hidden = false;
    if (toastTimer !== null) window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      toastTimer = null;
      toastEl.hidden = true;
    }, 2600);
  };

  const dialog = el("dialog", "kit-dialog kit-modal", header, bodyEl, footer, toastEl);
  dialog.id = "updateModal";
  dialog.setAttribute("aria-labelledby", "updateModalTitle");
  dialog.addEventListener("close", () => {
    if (toastTimer !== null) {
      window.clearTimeout(toastTimer);
      toastTimer = null;
    }
    toastEl.hidden = true;
  });

  const stopBackdrop = bindDialogBackdropClose(dialog, () => lastState.status !== "installing");

  const makeBtn = (label: string, cls: string, onClick: () => void) => {
    const b = el("button", `kit-btn ${cls}`.trim(), label);
    b.type = "button";
    b.onclick = onClick;
    return b;
  };

  const redraw = () => {
    const u = lastState;
    linkBtn.textContent = t("openGithub");
    closeX.setAttribute("aria-label", t("close"));

    if (shouldAutoCloseUpdateModal(u)) {
      if (dialog.open) dialog.close();
      return;
    }

    const releaseUrl =
      u.status === "available" || u.status === "ready" ? u.release_url || RELEASES_URL : RELEASES_URL;
    linkBtn.onclick = () => handlers.onOpenUrl(releaseUrl);

    const installing = u.status === "installing";
    closeX.disabled = installing;
    closeX.hidden = installing;

    if (u.status === "downloading" && bodyEl.dataset.mode === "downloading") {
      const prog = formatUpdateProgress(u);
      const left = bodyEl.querySelector<HTMLElement>("[data-upd-bytes]");
      const right = bodyEl.querySelector<HTMLElement>("[data-upd-speed]");
      const fill = bodyEl.querySelector<HTMLElement>("[data-upd-fill]");
      if (left && right && fill) {
        left.textContent = [prog.percent !== null ? `${prog.percent}%` : "", prog.transferred]
          .filter(Boolean)
          .join(" · ");
        right.textContent = prog.speed;
        fill.classList.toggle("indeterminate", prog.percent === null);
        fill.style.width = prog.percent !== null ? `${prog.percent}%` : "";
        return;
      }
    }

    bodyEl.dataset.mode = u.status;
    badgeEl.hidden = true;
    metaEl.textContent = "";
    bodyEl.replaceChildren();
    actionsEl.replaceChildren();

    if (u.status === "checking") {
      titleEl.textContent = t("update");
      metaEl.textContent = lastVersion ? `v${lastVersion}` : "";
      const fill = el("div", "kit-progress-fill indeterminate");
      bodyEl.append(
        el(
          "div",
          "kit-progress-box",
          el("div", "kit-progress-meta", t("checking")),
          el("div", "kit-progress-track", fill),
        ),
      );
      actionsEl.append(makeBtn(t("close"), "", () => dialog.close()));
      return;
    }

    if (u.status === "available") {
      titleEl.textContent = t("availableHead");
      badgeEl.textContent = formatVersionTransition(lastVersion, u.version);
      badgeEl.hidden = false;
      metaEl.textContent = [formatShortDate(u.pub_date), formatBytes(u.total), formatUpdateTrustLine({ license: "MIT", minisign: "required", locale: handlers.getLocale() })]
        .filter(Boolean)
        .join(" · ");
      const notes = el("div", "kit-notes");
      renderReleaseNotes(notes, u.notes, t("noNotes"));
      bodyEl.append(notes);
      actionsEl.append(
        makeBtn(t("later"), "", () => dialog.close()),
        makeBtn(t("availableAction"), "primary", handlers.onAutoUpdate),
      );
      return;
    }

    if (u.status === "downloading" || u.status === "paused") {
      const paused = u.status === "paused";
      titleEl.textContent = paused ? t("pausedHead") : t("downloadingHead");
      badgeEl.textContent = formatVersionTransition(lastVersion, u.version);
      badgeEl.hidden = false;
      const prog = formatUpdateProgress(u);
      const left = el(
        "span",
        "",
        [prog.percent !== null ? `${prog.percent}%` : "", prog.transferred].filter(Boolean).join(" · "),
      );
      left.dataset.updBytes = "1";
      const right = el("span", "", prog.speed);
      right.dataset.updSpeed = "1";
      const fill = el("div", !paused && prog.percent === null ? "kit-progress-fill indeterminate" : "kit-progress-fill");
      fill.dataset.updFill = "1";
      fill.style.width = prog.percent !== null ? `${prog.percent}%` : paused ? "0%" : "";
      bodyEl.append(
        el(
          "div",
          "kit-progress-box",
          el("div", "kit-progress-meta", left, right),
          el("div", "kit-progress-track", fill),
        ),
      );
      actionsEl.append(
        makeBtn(t("cancel"), "ghost", handlers.onCancel),
        paused
          ? makeBtn(t("resume"), "primary", handlers.onDownload)
          : makeBtn(t("pause"), "", handlers.onPause),
      );
      return;
    }

    if (u.status === "ready") {
      titleEl.textContent = t("readyHead");
      badgeEl.textContent = formatVersionTransition(lastVersion, u.version);
      badgeEl.hidden = false;
      metaEl.textContent = [formatShortDate(u.pub_date), formatBytes(u.size), formatUpdateTrustLine({ license: "MIT", minisign: "required", locale: handlers.getLocale() })]
        .filter(Boolean)
        .join(" · ");
      const notes = el("div", "kit-notes");
      renderReleaseNotes(notes, u.notes, t("noNotes"));
      bodyEl.append(notes);
      actionsEl.append(
        makeBtn(t("later"), "", () => dialog.close()),
        makeBtn(t("installNow"), "primary", handlers.onInstall),
      );
      return;
    }

    if (u.status === "installing" || u.status === "restart_required") {
      const restart = u.status === "restart_required";
      titleEl.textContent = restart ? t("restartHead") : t("installingHead");
      badgeEl.textContent = formatVersionTransition(lastVersion, u.version);
      badgeEl.hidden = false;
      const fill = el("div", restart ? "kit-progress-fill" : "kit-progress-fill indeterminate");
      if (restart) fill.style.width = "100%";
      bodyEl.append(
        el(
          "div",
          "kit-progress-box",
          el("div", "kit-progress-meta", titleEl.textContent),
          el("div", "kit-progress-track", fill),
        ),
      );
      if (restart) actionsEl.append(makeBtn(t("close"), "primary", () => dialog.close()));
      return;
    }

    if (u.status === "error") {
      titleEl.textContent = t("errorHead");
      if (u.version) {
        badgeEl.textContent = formatVersionTransition(lastVersion, u.version);
        badgeEl.hidden = false;
      }
      const notice = el("div", "kit-notice", u.message);
      notice.dataset.tone = "error";
      bodyEl.append(notice);
      actionsEl.append(
        makeBtn(t("close"), "", () => dialog.close()),
        makeBtn(
          t("retry"),
          "primary",
          u.stage === "download" ? handlers.onDownload : handlers.onRetryCheck,
        ),
      );
    }
  };

  return {
    dialog,
    open: () => {
      redraw();
      if (!dialog.open && !shouldAutoCloseUpdateModal(lastState)) {
        dialog.showModal();
      }
    },
    close: () => {
      if (dialog.open && lastState.status !== "installing") dialog.close();
    },
    render: (u, currentVersion) => {
      lastState = u;
      lastVersion = currentVersion;
      if (dialog.open) redraw();
    },
    showToast,
    setTranslator: (nextT) => {
      t = nextT;
      if (dialog.open) redraw();
    },
    dispose: () => {
      if (toastTimer !== null) {
        window.clearTimeout(toastTimer);
        toastTimer = null;
      }
      stopBackdrop();
    },
  };
}
