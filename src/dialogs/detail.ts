import { bindDialogBackdropClose, formatBytes } from "../kit/panel";
import type { Translator } from "../app/i18n";
import { mediaUrl } from "../app/transport";
import type { LibraryEntryView } from "../model/types";
import {
  buildTransformCss,
  el,
  formatExpiryLabel,
  formatTimestamp,
  isExpiringSoon,
  isImageSource,
  safeCssColor,
  sourceLabel,
  svgIcon,
} from "../ui/dom";

export interface DetailDialogView {
  dialog: HTMLDialogElement;
  open: (entry: LibraryEntryView) => void;
  update: (entry: LibraryEntryView) => void;
  close: () => void;
  getCurrentId: () => string | null;
  setTranslator: (t: Translator) => void;
  dispose: () => void;
}

const HTTP_URL_RE = /^https?:\/\//i;

function copyText(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) {
    return navigator.clipboard.writeText(text);
  }
  return Promise.reject(new Error("Clipboard unavailable"));
}

export function createDetailDialog(
  initialT: Translator,
  handlers: {
    onPin: (id: string) => Promise<void> | void;
    onRestoreInteractive: () => Promise<void> | void;
    onToggleSaved: (id: string) => Promise<void> | void;
    onCopyImage: (id: string) => Promise<void>;
    onSaveAs: (id: string) => Promise<boolean>;
    onRunOcr: (id: string) => Promise<LibraryEntryView>;
    onTranslate: (id: string, excludeProvider?: string | null) => Promise<LibraryEntryView>;
    onDelete: (id: string) => Promise<void> | void;
    onOpenUrl: (url: string) => void;
  },
): DetailDialogView {
  let t = initialT;
  let current: LibraryEntryView | null = null;
  let ocrBusy = false;
  let ocrError: string | null = null;
  let ocrRanEmpty = false;
  let transBusy = false;
  let transError: string | null = null;
  let toastTimer: number | null = null;

  const titleEl = el("strong", "sance-detail-title");
  titleEl.id = "detailModalTitle";
  const badgesEl = el("div", "sance-detail-badges");
  const headInfo = el("div", "sance-detail-head", titleEl, badgesEl);

  const closeX = el("button", "kit-btn ghost sance-detail-close", svgIcon(["M18 6 6 18", "m6 6 12 12"]));
  closeX.type = "button";
  closeX.onclick = () => dialog.close();

  const header = el("header", "", headInfo, closeX);
  const bodyEl = el("div", "sance-detail-body");

  const leftActions = el("div", "sance-detail-foot-left");
  const rightActions = el("div", "sance-detail-foot-right");
  const footer = el("footer", "", leftActions, rightActions);

  const toastEl = el("div", "kit-toast");
  toastEl.hidden = true;

  const dialog = el("dialog", "kit-dialog sance-detail", header, bodyEl, footer, toastEl);
  dialog.id = "detailModal";
  dialog.setAttribute("aria-labelledby", "detailModalTitle");

  const stopBackdrop = bindDialogBackdropClose(dialog, () => true);

  dialog.addEventListener("close", () => {
    ocrBusy = false;
    transBusy = false;
    ocrError = null;
    ocrRanEmpty = false;
    transError = null;
    current = null;
  });

  const showToast = (text: string) => {
    toastEl.textContent = text;
    toastEl.hidden = false;
    if (toastTimer !== null) window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      toastEl.hidden = true;
    }, 2200);
  };

  const renderPreviewCol = (entry: LibraryEntryView): HTMLElement => {
    const col = el("div", "sance-detail-col-left");
    const stage = el("div", "sance-detail-stage");

    if (isImageSource(entry.source)) {
      const img = el("img", "sance-detail-img");
      img.src = mediaUrl("original", entry.id);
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
    } else if (entry.source === "clipboard_color") {
      const rawColor = entry.payload?.trim() || "";
      const validColor = safeCssColor(rawColor);
      const swatch = el("div", "sance-detail-swatch");
      if (validColor) swatch.style.backgroundColor = validColor;
      const hex = el("span", "sance-detail-hex mono kit-value", rawColor || "—");
      stage.append(el("div", "sance-detail-color", swatch, hex));
    } else {
      const fullText = (entry.payload ?? entry.ocr_text ?? "").trim();
      stage.append(el("pre", "sance-detail-text mono", fullText || t("sourceClipboardText")));
    }

    const parts: string[] = [];
    if (entry.width > 0 && entry.height > 0) parts.push(`${entry.width} × ${entry.height}`);
    const sz = formatBytes(entry.file_size);
    if (isImageSource(entry.source) && sz) parts.push(sz);
    if (entry.transform.rotation !== 0) parts.push(`${entry.transform.rotation}°`);
    if (entry.opacity < 0.999) {
      parts.push(t("detailOpacity", { pct: Math.round(entry.opacity * 100) }));
    }
    const ts = formatTimestamp(entry.created_at);
    if (ts) parts.push(ts);

    const meta = el("div", "sance-detail-meta mono kit-value", parts.join(" · "));
    col.append(stage, meta);
    return col;
  };

  const renderQrPanel = (entry: LibraryEntryView): HTMLElement | null => {
    const payloads = entry.qr_payloads ?? [];
    if (!payloads.length) return null;

    const list = el("div", "sance-qr-list");
    for (const payload of payloads) {
      const textEl = el("code", "sance-qr-text mono", payload);
      const copyBtn = el("button", "kit-btn ghost sance-btn-xs", t("detailCopyText"));
      copyBtn.type = "button";
      copyBtn.onclick = () => {
        void copyText(payload).then(
          () => showToast(t("detailCopied")),
          (err) => showToast(t("actionFailed", { msg: String(err) })),
        );
      };
      const rowActions = el("div", "sance-qr-actions", copyBtn);
      if (HTTP_URL_RE.test(payload.trim())) {
        const openBtn = el("button", "kit-btn sance-btn-xs", t("detailOpenUrl"));
        openBtn.type = "button";
        openBtn.onclick = () => handlers.onOpenUrl(payload.trim());
        rowActions.append(openBtn);
      }
      list.append(el("div", "sance-qr-item", textEl, rowActions));
    }

    return el(
      "section",
      "sance-detail-panel",
      el("div", "sance-detail-panel-head", el("h3", "", t("detailQrTitle"))),
      list,
    );
  };

  const renderOcrPanel = (entry: LibraryEntryView): HTMLElement => {
    const isImg = isImageSource(entry.source);
    const ocrText = (isImg ? entry.ocr_text : entry.ocr_text ?? entry.payload)?.trim() ?? "";

    const btnGroup = el("div", "sance-panel-actions");
    if (isImg) {
      const runBtn = el(
        "button",
        "kit-btn sance-btn-xs",
        ocrBusy
          ? t("detailOcrRunning")
          : ocrText
            ? t("detailOcrRerun")
            : t("detailOcrRun"),
      );
      runBtn.type = "button";
      runBtn.disabled = ocrBusy;
      runBtn.onclick = () => {
        if (!current || ocrBusy) return;
        const targetId = current.id;
        ocrBusy = true;
        ocrError = null;
        ocrRanEmpty = false;
        redraw();
        void handlers.onRunOcr(targetId).then(
          (updated) => {
            if (current?.id !== targetId) return;
            ocrBusy = false;
            current = updated;
            ocrRanEmpty = !updated.ocr_text?.trim();
            redraw();
          },
          (err) => {
            if (current?.id !== targetId) return;
            ocrBusy = false;
            ocrError = String(err);
            redraw();
          },
        );
      };
      btnGroup.append(runBtn);
    }

    const copyBtn = el("button", "kit-btn ghost sance-btn-xs", t("detailOcrCopy"));
    copyBtn.type = "button";
    copyBtn.disabled = !ocrText;
    copyBtn.onclick = () => {
      void copyText(ocrText).then(
        () => showToast(t("detailCopied")),
        (err) => showToast(t("actionFailed", { msg: String(err) })),
      );
    };
    btnGroup.append(copyBtn);

    const head = el("div", "sance-detail-panel-head", el("h3", "", t("detailOcrTitle")), btnGroup);
    const panel = el("section", "sance-detail-panel", head);

    if (ocrError) {
      const errEl = el("div", "kit-notice", ocrError);
      errEl.dataset.tone = "error";
      panel.append(errEl);
    }

    if (ocrText) {
      panel.append(el("pre", "sance-detail-copybox", ocrText));
    } else if (ocrBusy) {
      panel.append(el("p", "sance-detail-placeholder", t("detailOcrRunning")));
    } else if (ocrRanEmpty) {
      panel.append(el("p", "sance-detail-placeholder", t("detailOcrNoText")));
    } else {
      panel.append(el("p", "sance-detail-placeholder", t("detailOcrEmpty")));
    }
    return panel;
  };

  const renderTranslatePanel = (entry: LibraryEntryView): HTMLElement => {
    const transText = entry.translated_text?.trim() ?? "";
    const hasSourceText = Boolean((entry.ocr_text ?? entry.payload)?.trim());

    const titleWrap = el("div", "sance-panel-title-wrap", el("h3", "", t("detailTransTitle")));
    const metaParts = [entry.translate_provider, entry.translate_target_lang].filter(Boolean);
    if (metaParts.length) {
      titleWrap.append(el("span", "kit-badge mono", metaParts.join(" · ")));
    }

    const triggerTranslate = (excludeProvider?: string | null) => {
      if (!current || transBusy) return;
      const targetId = current.id;
      transBusy = true;
      transError = null;
      redraw();
      void handlers.onTranslate(targetId, excludeProvider).then(
        (updated) => {
          if (current?.id !== targetId) return;
          transBusy = false;
          current = updated;
          redraw();
        },
        (err) => {
          if (current?.id !== targetId) return;
          transBusy = false;
          transError = String(err);
          redraw();
        },
      );
    };

    const btnGroup = el("div", "sance-panel-actions");
    const runBtn = el(
      "button",
      "kit-btn sance-btn-xs",
      transBusy ? t("detailTransRunning") : t("detailTransRun"),
    );
    runBtn.type = "button";
    runBtn.disabled = transBusy || !hasSourceText;
    runBtn.onclick = () => triggerTranslate(null);
    btnGroup.append(runBtn);

    if (transText) {
      const switchBtn = el("button", "kit-btn ghost sance-btn-xs", t("detailTransSwitch"));
      switchBtn.type = "button";
      switchBtn.disabled = transBusy || !hasSourceText;
      switchBtn.onclick = () => triggerTranslate(entry.translate_provider);
      btnGroup.append(switchBtn);
    }

    const copyBtn = el("button", "kit-btn ghost sance-btn-xs", t("detailTransCopy"));
    copyBtn.type = "button";
    copyBtn.disabled = !transText;
    copyBtn.onclick = () => {
      void copyText(transText).then(
        () => showToast(t("detailCopied")),
        (err) => showToast(t("actionFailed", { msg: String(err) })),
      );
    };
    btnGroup.append(copyBtn);

    const head = el("div", "sance-detail-panel-head", titleWrap, btnGroup);
    const panel = el("section", "sance-detail-panel", head);

    if (transError) {
      const errEl = el("div", "kit-notice", transError);
      errEl.dataset.tone = "error";
      panel.append(errEl);
    }

    if (transText) {
      panel.append(el("pre", "sance-detail-copybox", transText));
    } else if (transBusy) {
      panel.append(el("p", "sance-detail-placeholder", t("detailTransRunning")));
    } else {
      panel.append(
        el(
          "p",
          "sance-detail-placeholder",
          hasSourceText ? t("detailTransEmpty") : t("detailTransNeedText"),
        ),
      );
    }
    return panel;
  };

  const redraw = () => {
    closeX.setAttribute("aria-label", t("close"));
    if (!current) return;
    const entry = current;
    const isImg = isImageSource(entry.source);

    titleEl.textContent = entry.source_app || sourceLabel(t, entry.source);
    badgesEl.replaceChildren();
    if (entry.is_pinned) badgesEl.append(el("span", "kit-badge", t("badgePinned")));
    if (entry.is_saved) badgesEl.append(el("span", "kit-badge", t("badgeSaved")));
    if (entry.click_through) badgesEl.append(el("span", "kit-badge", t("badgeClickThrough")));

    const expiryBadge = el("span", "kit-badge sance-expiry-badge", formatExpiryLabel(t, entry));
    if (isExpiringSoon(entry)) expiryBadge.dataset.tone = "warn";
    badgesEl.append(expiryBadge);

    const rightCol = el("div", "sance-detail-col-right");
    const qrPanel = renderQrPanel(entry);
    if (qrPanel) rightCol.append(qrPanel);
    rightCol.append(renderOcrPanel(entry), renderTranslatePanel(entry));

    bodyEl.replaceChildren(renderPreviewCol(entry), rightCol);

    leftActions.replaceChildren();
    const primaryLabel =
      entry.is_pinned && entry.click_through
        ? t("detailRestoreInteractive")
        : entry.is_pinned
          ? t("detailLocatePin")
          : t("detailRepin");
    const primaryBtn = el("button", "kit-btn primary", primaryLabel);
    primaryBtn.type = "button";
    primaryBtn.onclick = () => {
      if (entry.is_pinned && entry.click_through) {
        void handlers.onRestoreInteractive();
      } else {
        void handlers.onPin(entry.id);
      }
    };

    const saveBtn = el("button", "kit-btn", entry.is_saved ? t("unsaveEntry") : t("saveEntry"));
    saveBtn.type = "button";
    saveBtn.onclick = () => void handlers.onToggleSaved(entry.id);

    leftActions.append(primaryBtn, saveBtn);

    if (isImg) {
      const copyImgBtn = el("button", "kit-btn", t("detailCopyImage"));
      copyImgBtn.type = "button";
      copyImgBtn.onclick = () => {
        void handlers.onCopyImage(entry.id).then(
          () => showToast(t("detailImageCopied")),
          (err) => showToast(t("actionFailed", { msg: String(err) })),
        );
      };

      const savePngBtn = el("button", "kit-btn", t("detailSavePng"));
      savePngBtn.type = "button";
      savePngBtn.onclick = () => {
        void handlers.onSaveAs(entry.id).then(
          (saved) => {
            if (saved) showToast(t("detailSavedPng"));
          },
          (err) => showToast(t("actionFailed", { msg: String(err) })),
        );
      };
      leftActions.append(copyImgBtn, savePngBtn);
    }

    const delBtn = el("button", "kit-btn ghost sance-btn-del", t("deleteEntry"));
    delBtn.type = "button";
    delBtn.onclick = () => void handlers.onDelete(entry.id);
    rightActions.replaceChildren(delBtn);
  };

  return {
    dialog,
    open: (entry) => {
      current = entry;
      ocrBusy = false;
      transBusy = false;
      ocrError = null;
      ocrRanEmpty = false;
      transError = null;
      redraw();
      if (!dialog.open) dialog.showModal();
    },
    update: (entry) => {
      if (!current || current.id !== entry.id) return;
      current = entry;
      if (dialog.open) redraw();
    },
    close: () => {
      if (dialog.open) dialog.close();
    },
    getCurrentId: () => (dialog.open && current ? current.id : null),
    setTranslator: (nextT) => {
      t = nextT;
      if (dialog.open && current) redraw();
    },
    dispose: () => {
      stopBackdrop();
      if (toastTimer !== null) window.clearTimeout(toastTimer);
    },
  };
}
