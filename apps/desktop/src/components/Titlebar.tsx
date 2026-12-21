import {
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import iconUrl from "../assets/khemnora-icon.svg";
import { useI18n } from "../i18n";
import { appWindow, isTauri, unsavedWork } from "../window";
import { ConfirmDialog } from "./ConfirmDialog";
import { Tooltip } from "./Tooltip";

type ResizeDirection =
  | "North"
  | "South"
  | "East"
  | "West"
  | "NorthEast"
  | "NorthWest"
  | "SouthEast"
  | "SouthWest";

const RESIZE_HANDLES: Array<{ className: string; direction: ResizeDirection }> = [
  { className: "resize-n", direction: "North" },
  { className: "resize-s", direction: "South" },
  { className: "resize-e", direction: "East" },
  { className: "resize-w", direction: "West" },
  { className: "resize-ne", direction: "NorthEast" },
  { className: "resize-nw", direction: "NorthWest" },
  { className: "resize-se", direction: "SouthEast" },
  { className: "resize-sw", direction: "SouthWest" },
];

/**
 * Custom desktop titlebar. The drag region is opt-in per element
 * (`data-tauri-drag-region`), so buttons, search and text stay interactive.
 * Window controls are rendered only inside the Tauri webview.
 */
export function Titlebar({
  context,
  statusSlot,
  onOpenSearch,
  onMenu,
  menuOpen = false,
}: {
  context: string;
  statusSlot?: ReactNode;
  onOpenSearch?: () => void;
  onMenu?: () => void;
  menuOpen?: boolean;
}) {
  const { t } = useI18n();
  const native = isTauri();
  const dirty = useSyncExternalStore(unsavedWork.subscribe, unsavedWork.getSnapshot);
  const [maximized, setMaximized] = useState(false);
  const [focused, setFocused] = useState(true);
  const [confirmClose, setConfirmClose] = useState(false);
  const maximizeRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const win = appWindow();
    if (!win) return;
    let disposed = false;
    const stops: Array<() => void> = [];

    void win
      .isMaximized()
      .then((value) => {
        if (!disposed) setMaximized(value);
      })
      .catch(() => {});

    void win
      .onResized(() => {
        void win
          .isMaximized()
          .then((value) => {
            if (!disposed) setMaximized(value);
          })
          .catch(() => {});
      })
      .then((stop) => (disposed ? stop() : stops.push(stop)))
      .catch(() => {});

    void win
      .onFocusChanged(({ payload }) => {
        if (!disposed) setFocused(payload);
      })
      .then((stop) => (disposed ? stop() : stops.push(stop)))
      .catch(() => {});

    // Alt+F4, the taskbar and the titlebar close button all pass here.
    void win
      .onCloseRequested((event) => {
        if (unsavedWork.getSnapshot().length === 0) return;
        event.preventDefault();
        setConfirmClose(true);
      })
      .then((stop) => (disposed ? stop() : stops.push(stop)))
      .catch(() => {});

    return () => {
      disposed = true;
      for (const stop of stops) stop();
    };
  }, []);

  // Windows 11 Snap Layouts: the native hit test needs the physical rectangle
  // of the maximize button. Re-report it when the layout or the scale changes.
  useEffect(() => {
    const button = maximizeRef.current;
    if (!native || !button) return;
    let disposed = false;

    const report = () => {
      if (disposed) return;
      const rect = button.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      void invoke("set_maximize_button_rect", {
        rect: {
          x: rect.x,
          y: rect.y,
          width: rect.width,
          height: rect.height,
          scale: window.devicePixelRatio || 1,
        },
      }).catch(() => {});
    };

    report();
    const observer =
      typeof ResizeObserver === "undefined" ? null : new ResizeObserver(report);
    observer?.observe(button);
    window.addEventListener("resize", report);

    const win = appWindow();
    let stopScale: (() => void) | undefined;
    const scaleListener = win?.onScaleChanged?.(report);
    if (scaleListener) {
      void scaleListener
        .then((stop) => {
          if (disposed) stop();
          else stopScale = stop;
        })
        .catch(() => {});
    }

    return () => {
      disposed = true;
      observer?.disconnect();
      window.removeEventListener("resize", report);
      stopScale?.();
      void invoke("set_maximize_button_rect", { rect: null }).catch(() => {});
    };
  }, [native]);

  async function minimize() {
    await appWindow()?.minimize();
  }

  async function toggleMaximize() {
    const win = appWindow();
    if (!win) return;
    await win.toggleMaximize();
    setMaximized(await win.isMaximized());
  }

  async function close() {
    if (dirty.length > 0) {
      setConfirmClose(true);
      return;
    }
    await appWindow()?.close();
  }

  async function discardAndClose() {
    unsavedWork.clear();
    setConfirmClose(false);
    await appWindow()?.close();
  }

  function startResize(direction: ResizeDirection) {
    void appWindow()?.startResizeDragging(direction);
  }

  const onDragRegion =
    (handler: () => void) => (event: ReactMouseEvent<HTMLElement>) => {
      if ((event.target as HTMLElement).closest("button, a, input, textarea, select")) {
        return;
      }
      handler();
    };

  return (
    <>
      <header
        className={`titlebar${focused ? "" : " window-inactive"}${
          maximized ? " is-maximized" : ""
        }`}
        data-tauri-drag-region
        onDoubleClick={onDragRegion(() => void toggleMaximize())}
      >
        {onMenu ? (
          <button
            type="button"
            className="icon-button menu-toggle titlebar-menu"
            aria-label={t("shell.openNavigation")}
            aria-expanded={menuOpen}
            onClick={onMenu}
          >
            ☰
          </button>
        ) : null}

        <div className="titlebar-brand" data-tauri-drag-region>
          <img className="titlebar-logo" src={iconUrl} alt="" />
          <span className="titlebar-name">KHEMNORA</span>
          <span className="titlebar-divider" aria-hidden="true" />
          <span className="titlebar-context" title={context}>
            {context}
          </span>
        </div>

        <div className="titlebar-spacer" data-tauri-drag-region />

        {onOpenSearch ? (
          <Tooltip label={t("titlebar.search")} placement="bottom-end">
            <button
              type="button"
              className="titlebar-search"
              onClick={onOpenSearch}
              aria-label={t("titlebar.search")}
            >
              <span aria-hidden="true">⌕</span>
              <span className="titlebar-search-label">{t("titlebar.search")}</span>
            </button>
          </Tooltip>
        ) : null}

        {statusSlot ? <div className="titlebar-status">{statusSlot}</div> : null}

        {native ? (
          <div
            className="titlebar-controls"
            role="group"
            aria-label={t("window.controls")}
          >
            <Tooltip label={t("window.minimize")} placement="bottom-end">
              <button
                type="button"
                className="titlebar-button"
                aria-label={t("window.minimize")}
                onClick={() => void minimize()}
              >
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                  <path d="M0 5h10" stroke="currentColor" strokeWidth="1" />
                </svg>
              </button>
            </Tooltip>
            <Tooltip
              label={maximized ? t("window.restore") : t("window.maximize")}
              placement="bottom-end"
            >
              <button
                ref={maximizeRef}
                type="button"
                className="titlebar-button"
                aria-label={maximized ? t("window.restore") : t("window.maximize")}
                onClick={() => void toggleMaximize()}
              >
                {maximized ? (
                  <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                    <rect x="0.5" y="2.5" width="7" height="7" fill="none" stroke="currentColor" />
                    <path d="M2.5 2.5V0.5h7v7h-2" fill="none" stroke="currentColor" />
                  </svg>
                ) : (
                  <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                    <rect x="0.5" y="0.5" width="9" height="9" fill="none" stroke="currentColor" />
                  </svg>
                )}
              </button>
            </Tooltip>
            <Tooltip label={t("window.close")} placement="bottom-end">
              <button
                type="button"
                className="titlebar-button titlebar-close"
                aria-label={t("window.close")}
                onClick={() => void close()}
              >
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                  <path d="M0 0l10 10M10 0L0 10" stroke="currentColor" strokeWidth="1" />
                </svg>
              </button>
            </Tooltip>
          </div>
        ) : null}
      </header>

      {native && !maximized
        ? RESIZE_HANDLES.map((handle) => (
            <div
              key={handle.className}
              className={`resize-handle ${handle.className}`}
              aria-hidden="true"
              onMouseDown={(event) => {
                event.preventDefault();
                startResize(handle.direction);
              }}
            />
          ))
        : null}

      <ConfirmDialog
        open={confirmClose}
        title={t("window.closeTitle")}
        description={t("window.closeDescription", { count: dirty.length })}
        confirmLabel={t("window.closeConfirm")}
        cancelLabel={t("window.keepEditing")}
        onCancel={() => setConfirmClose(false)}
        onConfirm={() => void discardAndClose()}
      />
    </>
  );
}
