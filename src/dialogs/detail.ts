import { bindDialogBackdropClose, formatBytes, isMacPlatform } from "../kit/panel";
import type { Translator } from "../app/i18n";
import { api, mediaUrl } from "../app/transport";
import type { LibraryEntryView } from "../model/types";
import {
  buildTransformCss,
  el,
  formatExpiryLabel,
  formatTimestamp,
  ICONS,
  isExpiringSoon,
  isImageSource,
  safeCssColor,
  sourceLabel,
  svgIcon,
} from "../ui/dom";

export interface DetailDialogView {
  dialog: HTMLDialogElement;
  open: (entry: LibraryEntryView, list?: LibraryEntryView[]) => void;
  syncList: (list: LibraryEntryView[]) => void;
  update: (entry: LibraryEntryView) => void;
  close: () => void;
  getCurrentId: () => string | null;
  setTranslator: (t: Translator) => void;
  dispose: () => void;
}

const FOLDER_ICON = ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"] as const;

function formatDuration(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms < 0) return "";
  const totalSec = Math.floor(ms / 1000);
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
}

const HTTP_URL_RE = /^https?:\/\//i;

function copyText(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) {
    return navigator.clipboard.writeText(text);
  }
  return Promise.reject(new Error("Clipboard unavailable"));
}

const flashBtnTimers = new WeakMap<HTMLButtonElement, number>();
const activeFlashTimers = new Set<number>();

function flashIconBtn(btn: HTMLButtonElement, restorePaths: readonly string[], restoreFilled = false) {
  const prev = flashBtnTimers.get(btn);
  if (prev !== undefined) {
    window.clearTimeout(prev);
    activeFlashTimers.delete(prev);
  }
  btn.replaceChildren(svgIcon([...ICONS.check]));
  btn.classList.add("is-active");
  const timerId = window.setTimeout(() => {
    flashBtnTimers.delete(btn);
    activeFlashTimers.delete(timerId);
    if (!btn.isConnected) return;
    btn.replaceChildren(svgIcon([...restorePaths], "0 0 24 24", restoreFilled));
    btn.classList.remove("is-active");
  }, 900);
  flashBtnTimers.set(btn, timerId);
  activeFlashTimers.add(timerId);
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
    getGifFps?: () => number;
  },
): DetailDialogView {
  let t = initialT;
  let current: LibraryEntryView | null = null;
  let entries: LibraryEntryView[] = [];
  let viewToken = 0;
  let ocrBusy = false;
  let ocrError: string | null = null;
  let ocrRanEmpty = false;
  let transBusy = false;
  let transError: string | null = null;
  const convertingIds = new Set<string>();
  let toastTimer: number | null = null;
  let confirmDelete = false;
  let confirmTimer: number | null = null;

  const titleEl = el("strong", "sance-detail-title");
  titleEl.id = "detailModalTitle";
  const badgesEl = el("div", "sance-detail-badges");
  const headInfo = el("div", "sance-detail-head", titleEl, badgesEl);

  const prevBtn = el("button", "sance-icon-action", svgIcon([...ICONS.chevronLeft]));
  prevBtn.type = "button";
  const pagerCount = el("span", "sance-detail-pager-count mono kit-value");
  const nextBtn = el("button", "sance-icon-action", svgIcon([...ICONS.chevronRight]));
  nextBtn.type = "button";
  const pager = el("div", "sance-detail-pager", prevBtn, pagerCount, nextBtn);

  const closeX = el("button", "sance-icon-action", svgIcon([...ICONS.close]));
  closeX.type = "button";
  closeX.onclick = () => dialog.close();

  const headRight = el("div", "sance-detail-head-right", pager, closeX);
  const header = el("header", "", headInfo, headRight);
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

  const resetPerItemState = () => {
    ocrBusy = false;
    transBusy = false;
    ocrError = null;
    ocrRanEmpty = false;
    transError = null;
    confirmDelete = false;
    if (confirmTimer !== null) {
      window.clearTimeout(confirmTimer);
      confirmTimer = null;
    }
  };

  const isRecording = (entry: LibraryEntryView) =>
    entry.media_kind === "mp4" || entry.media_kind === "gif";
  let protectedId: string | null = null;
  let activeVideo: HTMLVideoElement | null = null;
  const releaseVideo = () => {
    if (!activeVideo) return;
    try {
      activeVideo.pause();
      activeVideo.removeAttribute("src");
      activeVideo.load();
    } catch {
      // ignore teardown errors
    }
    activeVideo = null;
  };
  const protect = (id: string | null) => {
    if (protectedId === id) return;
    if (protectedId) void api.setProtectedEntry(protectedId, false).catch(() => {});
    protectedId = id;
    if (id) void api.setProtectedEntry(id, true).catch(() => {});
  };

  dialog.addEventListener("close", () => {
    viewToken += 1;
    releaseVideo();
    protect(null);
    delete bodyEl.dataset.recording;
    delete bodyEl.dataset.previewKey;
    bodyEl.classList.remove("sance-detail-body--single");
    bodyEl.replaceChildren();
    resetPerItemState();
    current = null;
  });

  const showToast = (text: string) => {
    toastEl.textContent = text;
    toastEl.hidden = false;
    if (toastTimer !== null) window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      toastEl.hidden = true;
    }, 2000);
  };

  const currentIndex = () => (current ? entries.findIndex((e) => e.id === current?.id) : -1);

  const syncPager = () => {
    const idx = currentIndex();
    pager.hidden = entries.length < 2 || idx < 0;
    if (!pager.hidden) {
      pagerCount.textContent = `${idx + 1} / ${entries.length}`;
    }
  };

  const stepEntry = (delta: number) => {
    if (entries.length < 2) return;
    const idx = currentIndex();
    if (idx < 0) return;
    const nextIdx = (idx + delta + entries.length) % entries.length;
    viewToken += 1;
    resetPerItemState();
    current = entries[nextIdx];
    redraw();
  };

  prevBtn.onclick = () => stepEntry(-1);
  nextBtn.onclick = () => stepEntry(1);

  const copyCurrentPrimary = (btn?: HTMLButtonElement) => {
    if (!current) return;
    if (isRecording(current)) {
      void api.copyEntryFile(current.id).then(
        () => {
          if (btn) flashIconBtn(btn, ICONS.copy);
          showToast(t("detailFileCopied"));
        },
        (err) => showToast(t("actionFailed", { msg: String(err) })),
      );
      return;
    } else if (isImageSource(current.source)) {
      void handlers.onCopyImage(current.id).then(
        () => {
          if (btn) flashIconBtn(btn, ICONS.copy);
          showToast(t("detailImageCopied"));
        },
        (err) => showToast(t("actionFailed", { msg: String(err) })),
      );
      return;
    }
    const text = (current.payload ?? current.ocr_text ?? "").trim();
    if (!text) return;
    void copyText(text).then(
      () => {
        if (btn) flashIconBtn(btn, ICONS.copy);
        showToast(t("detailCopied"));
      },
      (err) => showToast(t("actionFailed", { msg: String(err) })),
    );
  };

  const onDialogKeyDown = (e: KeyboardEvent) => {
    if (!dialog.open || !current) return;
    const videoFocused =
      e.target instanceof HTMLVideoElement || document.activeElement?.tagName === "VIDEO";
    if (!videoFocused && e.key === "ArrowLeft" && !e.metaKey && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      stepEntry(-1);
      return;
    }
    if (!videoFocused && e.key === "ArrowRight" && !e.metaKey && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      stepEntry(1);
      return;
    }
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "c") {
      const sel = window.getSelection()?.toString();
      if (!sel) {
        e.preventDefault();
        copyCurrentPrimary();
      }
      return;
    }
    if (
      (e.metaKey || e.ctrlKey) &&
      e.key.toLowerCase() === "s" &&
      (isRecording(current) || isImageSource(current.source))
    ) {
      e.preventDefault();
      const targetId = current.id;
      const targetRec = isRecording(current);
      const token = viewToken;
      void handlers.onSaveAs(targetId).then(
        (saved) => {
          if (!dialog.open || current?.id !== targetId || token !== viewToken) return;
          if (saved) showToast(targetRec ? t("detailSavedFile") : t("detailSavedPng"));
        },
        (err) => {
          if (!dialog.open || current?.id !== targetId || token !== viewToken) return;
          showToast(t("actionFailed", { msg: String(err) }));
        },
      );
    }
  };
  dialog.addEventListener("keydown", onDialogKeyDown);

  const makePanelIconBtn = (
    paths: readonly string[],
    label: string,
    extra = "",
    filled = false,
  ) => {
    const btn = el(
      "button",
      `sance-icon-action${extra ? ` ${extra}` : ""}`,
      svgIcon([...paths], "0 0 24 24", filled),
    );
    btn.type = "button";
    btn.title = label;
    btn.setAttribute("aria-label", label);
    return btn;
  };

  const buildMetaText = (entry: LibraryEntryView): string => {
    const recording = isRecording(entry);
    const parts: string[] = [];
    if (entry.width > 0 && entry.height > 0) parts.push(`${entry.width} × ${entry.height}`);
    if (recording) {
      const dur = formatDuration(entry.duration_ms);
      if (dur) parts.push(dur);
      if (entry.fps && entry.fps > 0) parts.push(t("detailFps", { fps: entry.fps }));
    }
    const sz = formatBytes(entry.file_size);
    if ((recording || isImageSource(entry.source)) && sz) parts.push(sz);
    if (!recording) {
      if (entry.transform.rotation !== 0) parts.push(`${entry.transform.rotation}°`);
      if (entry.opacity < 0.999) {
        parts.push(t("detailOpacity", { pct: Math.round(entry.opacity * 100) }));
      }
    }
    const ts = formatTimestamp(entry.created_at);
    if (ts) parts.push(ts);
    return parts.join(" · ");
  };

  const renderPreviewCol = (entry: LibraryEntryView): HTMLElement => {
    const col = el("div", "sance-detail-col-left");
    const stage = el("div", "sance-detail-stage");

    if (entry.media_kind === "mp4") {
      releaseVideo();
      const video = el("video", "sance-detail-video");
      video.controls = true;
      video.preload = "metadata";
      video.setAttribute("aria-label", t("detailVideoLabel"));
      video.src = mediaUrl("original", entry.id, "mp4");
      activeVideo = video;
      stage.append(video);
    } else if (entry.media_kind === "gif") {
      releaseVideo();
      const img = el("img", "sance-detail-img");
      img.src = mediaUrl("original", entry.id, "gif");
      img.alt = entry.source_app || t("sourceRecording");
      const fallback = el("span", "lib-card-fallback", t("previewUnavailable"));
      fallback.hidden = true;
      const markLoaded = () => img.classList.add("is-loaded");
      if (img.complete && img.naturalWidth > 0) markLoaded();
      else img.onload = markLoaded;
      img.onerror = () => {
        img.hidden = true;
        fallback.hidden = false;
      };
      stage.append(img, fallback);
    } else if (isImageSource(entry.source)) {
      releaseVideo();
      const img = el("img", "sance-detail-img");
      img.src = mediaUrl("original", entry.id, entry.media_kind);
      img.alt = entry.source_app || sourceLabel(t, entry.source);
      img.style.transform = buildTransformCss(entry.transform);
      if (Math.abs(entry.transform.rotation) % 180 === 90) {
        img.dataset.rotated = "1";
      }
      const fallback = el("span", "lib-card-fallback", t("previewUnavailable"));
      fallback.hidden = true;
      const markLoaded = () => img.classList.add("is-loaded");
      if (img.complete && img.naturalWidth > 0) markLoaded();
      else img.onload = markLoaded;
      img.onerror = () => {
        img.hidden = true;
        fallback.hidden = false;
      };
      stage.append(img, fallback);
    } else if (entry.source === "clipboard_color") {
      releaseVideo();
      const rawColor = entry.payload?.trim() || "";
      const validColor = safeCssColor(rawColor);
      const swatch = el("div", "sance-detail-swatch");
      if (validColor) swatch.style.backgroundColor = validColor;
      const hex = el("span", "sance-detail-hex mono kit-value", rawColor || "—");
      stage.append(el("div", "sance-detail-color", swatch, hex));
    } else {
      releaseVideo();
      const fullText = (entry.payload ?? entry.ocr_text ?? "").trim();
      stage.append(el("pre", "sance-detail-text mono", fullText || t("sourceClipboardText")));
    }

    const meta = el("div", "sance-detail-meta mono kit-value", buildMetaText(entry));
    col.append(stage, meta);
    return col;
  };

  const renderQrPanel = (entry: LibraryEntryView): HTMLElement | null => {
    const payloads = entry.qr_payloads ?? [];
    if (!payloads.length) return null;

    const list = el("div", "sance-qr-list");
    for (const payload of payloads) {
      const textEl = el("code", "sance-qr-text mono", payload);
      const copyBtn = makePanelIconBtn(ICONS.copy, t("detailCopyText"));
      copyBtn.onclick = () => {
        void copyText(payload).then(
          () => {
            flashIconBtn(copyBtn, ICONS.copy);
            showToast(t("detailCopied"));
          },
          (err) => showToast(t("actionFailed", { msg: String(err) })),
        );
      };
      const rowActions = el("div", "sance-qr-actions", copyBtn);
      if (HTTP_URL_RE.test(payload.trim())) {
        const openBtn = makePanelIconBtn(ICONS.external, t("detailOpenUrl"));
        openBtn.onclick = () => handlers.onOpenUrl(payload.trim());
        rowActions.append(openBtn);
      }
      list.append(el("div", "sance-qr-item", textEl, rowActions));
    }

    return el(
      "section",
      "sance-detail-panel sance-detail-panel--qr",
      el("div", "sance-detail-panel-head", el("h3", "", t("detailQrTitle"))),
      list,
    );
  };

  const renderOcrPanel = (entry: LibraryEntryView): HTMLElement => {
    const isImg = isImageSource(entry.source);
    const ocrText = (isImg ? entry.ocr_text : entry.ocr_text ?? entry.payload)?.trim() ?? "";

    const btnGroup = el("div", "sance-panel-actions");
    if (isImg) {
      const runBtn = makePanelIconBtn(
        ocrBusy ? ICONS.refresh : ICONS.ocr,
        ocrBusy ? t("detailOcrRunning") : ocrText ? t("detailOcrRerun") : t("detailOcrRun"),
        ocrBusy ? "is-spinning" : "",
      );
      runBtn.disabled = ocrBusy;
      runBtn.onclick = () => {
        if (!current || ocrBusy) return;
        const targetId = current.id;
        const token = viewToken;
        ocrBusy = true;
        ocrError = null;
        ocrRanEmpty = false;
        redraw();
        void handlers.onRunOcr(targetId).then(
          (updated) => {
            entries = entries.map((e) => (e.id === updated.id ? updated : e));
            if (!dialog.open || current?.id !== targetId || token !== viewToken) return;
            ocrBusy = false;
            current = updated;
            ocrRanEmpty = !updated.ocr_text?.trim();
            redraw();
          },
          (err) => {
            if (!dialog.open || current?.id !== targetId || token !== viewToken) return;
            ocrBusy = false;
            ocrError = String(err);
            redraw();
          },
        );
      };
      btnGroup.append(runBtn);
    }

    const copyBtn = makePanelIconBtn(ICONS.copy, t("detailOcrCopy"));
    copyBtn.disabled = !ocrText;
    copyBtn.onclick = () => {
      void copyText(ocrText).then(
        () => {
          flashIconBtn(copyBtn, ICONS.copy);
          showToast(t("detailCopied"));
        },
        (err) => showToast(t("actionFailed", { msg: String(err) })),
      );
    };
    btnGroup.append(copyBtn);

    const head = el("div", "sance-detail-panel-head", el("h3", "", t("detailOcrTitle")), btnGroup);
    const panel = el("section", "sance-detail-panel sance-detail-panel--grow", head);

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
      const token = viewToken;
      transBusy = true;
      transError = null;
      redraw();
      void handlers.onTranslate(targetId, excludeProvider).then(
        (updated) => {
          entries = entries.map((e) => (e.id === updated.id ? updated : e));
          if (!dialog.open || current?.id !== targetId || token !== viewToken) return;
          transBusy = false;
          current = updated;
          redraw();
        },
        (err) => {
          if (!dialog.open || current?.id !== targetId || token !== viewToken) return;
          transBusy = false;
          transError = String(err);
          redraw();
        },
      );
    };

    const btnGroup = el("div", "sance-panel-actions");
    const runBtn = makePanelIconBtn(
      transBusy ? ICONS.refresh : ICONS.translate,
      transBusy ? t("detailTransRunning") : t("detailTransRun"),
      transBusy ? "is-spinning" : "",
    );
    runBtn.disabled = transBusy || !hasSourceText;
    runBtn.onclick = () => triggerTranslate(null);
    btnGroup.append(runBtn);

    if (transText) {
      const switchBtn = makePanelIconBtn(ICONS.refresh, t("detailTransSwitch"));
      switchBtn.disabled = transBusy || !hasSourceText;
      switchBtn.onclick = () => triggerTranslate(entry.translate_provider);
      btnGroup.append(switchBtn);
    }

    const copyBtn = makePanelIconBtn(ICONS.copy, t("detailTransCopy"));
    copyBtn.disabled = !transText;
    copyBtn.onclick = () => {
      void copyText(transText).then(
        () => {
          flashIconBtn(copyBtn, ICONS.copy);
          showToast(t("detailCopied"));
        },
        (err) => showToast(t("actionFailed", { msg: String(err) })),
      );
    };
    btnGroup.append(copyBtn);

    const head = el("div", "sance-detail-panel-head", titleWrap, btnGroup);
    const panel = el("section", "sance-detail-panel sance-detail-panel--grow", head);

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
    closeX.title = t("close");
    prevBtn.setAttribute("aria-label", t("prevEntry"));
    prevBtn.title = t("prevEntry");
    nextBtn.setAttribute("aria-label", t("nextEntry"));
    nextBtn.title = t("nextEntry");
    if (!current) return;
    const entry = current;
    const isImg = isImageSource(entry.source);

    const recording = isRecording(entry);
    protect(recording ? entry.id : null);
    syncPager();

    titleEl.textContent = entry.source_app || (recording ? t("sourceRecording") : sourceLabel(t, entry.source));
    badgesEl.replaceChildren();
    if (recording) {
      badgesEl.append(
        el("span", "kit-badge mono", entry.media_kind === "gif" ? t("badgeGif") : t("badgeMp4")),
      );
    }
    if (entry.is_pinned) badgesEl.append(el("span", "kit-badge", t("badgePinned")));
    if (entry.is_saved) badgesEl.append(el("span", "kit-badge", t("badgeSaved")));
    if (entry.click_through) badgesEl.append(el("span", "kit-badge", t("badgeClickThrough")));

    const expiryBadge = el("span", "kit-badge sance-expiry-badge", formatExpiryLabel(t, entry));
    if (isExpiringSoon(entry)) expiryBadge.dataset.tone = "warn";
    badgesEl.append(expiryBadge);

    if (recording) {
      delete bodyEl.dataset.previewKey;
      bodyEl.classList.add("sance-detail-body--single");
      if (bodyEl.dataset.recording !== entry.id) {
        releaseVideo();
        bodyEl.replaceChildren(renderPreviewCol(entry));
        bodyEl.dataset.recording = entry.id;
      } else {
        const meta = bodyEl.querySelector<HTMLElement>(".sance-detail-meta");
        if (meta) meta.textContent = buildMetaText(entry);
        if (activeVideo) {
          activeVideo.setAttribute("aria-label", t("detailVideoLabel"));
        } else {
          const img = bodyEl.querySelector<HTMLImageElement>(".sance-detail-img");
          if (img) img.alt = entry.source_app || t("sourceRecording");
        }
        const fallback = bodyEl.querySelector<HTMLElement>(".lib-card-fallback");
        if (fallback) fallback.textContent = t("previewUnavailable");
      }
    } else {
      releaseVideo();
      delete bodyEl.dataset.recording;
      bodyEl.classList.remove("sance-detail-body--single");
      const rightCol = el("div", "sance-detail-col-right");
      const qrPanel = renderQrPanel(entry);
      if (qrPanel) rightCol.append(qrPanel);
      rightCol.append(renderOcrPanel(entry), renderTranslatePanel(entry));

      const previewKey = [
        entry.id,
        entry.source,
        entry.media_kind,
        entry.transform.rotation,
        entry.transform.flip_x ? 1 : 0,
        entry.transform.flip_y ? 1 : 0,
        isImg ? "" : entry.payload ?? entry.ocr_text ?? "",
      ].join("|");
      const existingLeft = bodyEl.querySelector<HTMLElement>(".sance-detail-col-left");
      const existingRight = bodyEl.querySelector<HTMLElement>(".sance-detail-col-right");
      if (existingLeft && existingRight && bodyEl.dataset.previewKey === previewKey) {
        const meta = existingLeft.querySelector<HTMLElement>(".sance-detail-meta");
        if (meta) meta.textContent = buildMetaText(entry);
        const fallback = existingLeft.querySelector<HTMLElement>(".lib-card-fallback");
        if (fallback) fallback.textContent = t("previewUnavailable");
        existingRight.replaceWith(rightCol);
      } else {
        bodyEl.dataset.previewKey = previewKey;
        bodyEl.replaceChildren(renderPreviewCol(entry), rightCol);
      }
    }

    leftActions.replaceChildren();
    if (recording) {
      const copyFileBtn = el(
        "button",
        "kit-btn primary sance-detail-primary",
        svgIcon([...ICONS.copy]),
        t("detailCopyFile"),
      );
      copyFileBtn.type = "button";
      copyFileBtn.onclick = () => copyCurrentPrimary();

      const saveAsBtn = makePanelIconBtn(ICONS.download, t("detailSaveAs"), "sance-foot-icon");
      saveAsBtn.onclick = () => {
        const srcId = entry.id;
        const token = viewToken;
        void handlers.onSaveAs(srcId).then(
          (saved) => {
            if (!dialog.open || current?.id !== srcId || token !== viewToken) return;
            if (saved) showToast(t("detailSavedFile"));
          },
          (err) => {
            if (!dialog.open || current?.id !== srcId || token !== viewToken) return;
            showToast(t("actionFailed", { msg: String(err) }));
          },
        );
      };

      const revealLabel = isMacPlatform() ? t("detailRevealFinder") : t("detailRevealExplorer");
      const revealBtn = makePanelIconBtn(FOLDER_ICON, revealLabel, "sance-foot-icon");
      revealBtn.onclick = () => {
        void api.revealEntryFile(entry.id).catch((err) => {
          showToast(t("actionFailed", { msg: String(err) }));
        });
      };

      const saveBtn = makePanelIconBtn(
        ICONS.bookmark,
        entry.is_saved ? t("unsaveEntry") : t("saveEntry"),
        entry.is_saved ? "is-active sance-foot-icon" : "sance-foot-icon",
        entry.is_saved,
      );
      saveBtn.onclick = () => void handlers.onToggleSaved(entry.id);

      leftActions.append(copyFileBtn, saveAsBtn, revealBtn, saveBtn);
      if (entry.media_kind === "mp4" && isMacPlatform()) {
        const isConverting = convertingIds.has(entry.id);
        const gifTip = t("detailConvertGifTip", { fps: handlers.getGifFps?.() ?? 15 });
        const gifBtn = el(
          "button",
          `kit-btn sance-detail-primary${isConverting ? " is-spinning" : ""}`,
          svgIcon(isConverting ? [...ICONS.refresh] : [...ICONS.clock]),
          isConverting ? t("detailConvertingGif") : t("detailConvertGif"),
        );
        gifBtn.type = "button";
        gifBtn.disabled = isConverting;
        gifBtn.title = gifTip;
        gifBtn.setAttribute("aria-label", gifTip);
        gifBtn.onclick = () => {
          if (!current) return;
          const srcId = current.id;
          if (convertingIds.has(srcId)) return;
          const token = viewToken;
          convertingIds.add(srcId);
          redraw();
          void api.convertEntryToGif(srcId).then(
            (created) => {
              convertingIds.delete(srcId);
              entries = [created, ...entries.filter((e) => e.id !== created.id)];
              if (!dialog.open) return;
              if (current?.id === srcId && token === viewToken) {
                current = created;
                redraw();
              } else {
                syncPager();
                if (current?.id === srcId) redraw();
              }
              showToast(t("detailConvertedGif"));
            },
            (err) => {
              convertingIds.delete(srcId);
              if (!dialog.open) return;
              if (current?.id === srcId) redraw();
              showToast(t("actionFailed", { msg: String(err) }));
            },
          );
        };
        leftActions.append(gifBtn);
      }
    } else {
      const primaryLabel =
        entry.is_pinned && entry.click_through
          ? t("detailRestoreInteractive")
          : entry.is_pinned
            ? t("detailLocatePin")
            : t("detailRepin");
      const primaryIcon =
        entry.is_pinned && entry.click_through
          ? svgIcon([...ICONS.pointer])
          : svgIcon([...ICONS.pin], "0 0 24 24", entry.is_pinned);
      const primaryBtn = el("button", "kit-btn primary sance-detail-primary", primaryIcon, primaryLabel);
      primaryBtn.type = "button";
      primaryBtn.onclick = () => {
        if (entry.is_pinned && entry.click_through) {
          void handlers.onRestoreInteractive();
        } else {
          void handlers.onPin(entry.id);
        }
      };

      const saveBtn = makePanelIconBtn(
        ICONS.bookmark,
        entry.is_saved ? t("unsaveEntry") : t("saveEntry"),
        entry.is_saved ? "is-active sance-foot-icon" : "sance-foot-icon",
        entry.is_saved,
      );
      saveBtn.onclick = () => void handlers.onToggleSaved(entry.id);

      const copyBtn = makePanelIconBtn(
        ICONS.copy,
        isImg ? t("detailCopyImage") : t("detailCopyText"),
        "sance-foot-icon",
      );
      copyBtn.onclick = () => copyCurrentPrimary(copyBtn);

      leftActions.append(primaryBtn, saveBtn, copyBtn);

      if (isImg) {
        const savePngBtn = makePanelIconBtn(ICONS.download, t("detailSavePng"), "sance-foot-icon");
        savePngBtn.onclick = () => {
          const srcId = entry.id;
          const token = viewToken;
          void handlers.onSaveAs(srcId).then(
            (saved) => {
              if (!dialog.open || current?.id !== srcId || token !== viewToken) return;
              if (saved) showToast(t("detailSavedPng"));
            },
            (err) => {
              if (!dialog.open || current?.id !== srcId || token !== viewToken) return;
              showToast(t("actionFailed", { msg: String(err) }));
            },
          );
        };
        leftActions.append(savePngBtn);
      }
    }

    const delBtn = makePanelIconBtn(
      confirmDelete ? ICONS.check : ICONS.trash,
      confirmDelete ? t("confirmDeleteSaved") : t("deleteEntry"),
      confirmDelete ? "sance-foot-icon sance-btn-del is-confirming" : "sance-foot-icon sance-btn-del",
    );
    delBtn.onclick = () => {
      if (entry.is_saved && !confirmDelete) {
        confirmDelete = true;
        if (confirmTimer !== null) window.clearTimeout(confirmTimer);
        confirmTimer = window.setTimeout(() => {
          confirmDelete = false;
          confirmTimer = null;
          redraw();
        }, 2500);
        redraw();
        return;
      }
      confirmDelete = false;
      if (confirmTimer !== null) {
        window.clearTimeout(confirmTimer);
        confirmTimer = null;
      }
      void handlers.onDelete(entry.id);
    };
    rightActions.replaceChildren(delBtn);
  };

  return {
    dialog,
    open: (entry, list) => {
      viewToken += 1;
      resetPerItemState();
      current = entry;
      if (list) entries = list;
      redraw();
      if (!dialog.open) dialog.showModal();
    },
    syncList: (list) => {
      entries = list;
      if (dialog.open && current) syncPager();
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
      releaseVideo();
      protect(null);
      dialog.removeEventListener("keydown", onDialogKeyDown);
      stopBackdrop();
      if (toastTimer !== null) window.clearTimeout(toastTimer);
      if (confirmTimer !== null) window.clearTimeout(confirmTimer);
      for (const timerId of activeFlashTimers) window.clearTimeout(timerId);
      activeFlashTimers.clear();
    },
  };
}
