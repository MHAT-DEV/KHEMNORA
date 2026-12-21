import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { unsavedWork } from "../window";
import { Titlebar } from "./Titlebar";

const fakeWindow = vi.hoisted(() => ({
  minimize: vi.fn(),
  toggleMaximize: vi.fn(),
  isMaximized: vi.fn(),
  close: vi.fn(),
  startResizeDragging: vi.fn(),
  onResized: vi.fn(),
  onFocusChanged: vi.fn(),
  onCloseRequested: vi.fn(),
  onScaleChanged: vi.fn(),
}));

const invokeMock = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

vi.mock("../window", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../window")>();
  return {
    ...actual,
    isTauri: () => true,
    appWindow: () => fakeWindow,
  };
});

function renderTitlebar() {
  return render(<Titlebar context="Home" onOpenSearch={() => {}} />);
}

describe("Titlebar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    unsavedWork.clear();
    fakeWindow.minimize.mockResolvedValue(undefined);
    fakeWindow.toggleMaximize.mockResolvedValue(undefined);
    fakeWindow.isMaximized.mockResolvedValue(false);
    fakeWindow.close.mockResolvedValue(undefined);
    fakeWindow.startResizeDragging.mockResolvedValue(undefined);
    fakeWindow.onResized.mockResolvedValue(() => {});
    fakeWindow.onFocusChanged.mockResolvedValue(() => {});
    fakeWindow.onCloseRequested.mockResolvedValue(() => {});
    fakeWindow.onScaleChanged.mockResolvedValue(() => {});
  });

  afterEach(() => {
    unsavedWork.clear();
  });

  it("exposes native window controls with accessible names", async () => {
    renderTitlebar();
    expect(screen.getByRole("button", { name: "Minimize" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Maximize" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Window controls" })).toBeInTheDocument();
  });

  it("minimizes, maximizes and reflects the restored state", async () => {
    fakeWindow.isMaximized.mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    renderTitlebar();

    fireEvent.click(screen.getByRole("button", { name: "Minimize" }));
    expect(fakeWindow.minimize).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "Maximize" }));
    expect(fakeWindow.toggleMaximize).toHaveBeenCalledTimes(1);
    expect(await screen.findByRole("button", { name: "Restore" })).toBeInTheDocument();
  });

  it("closes directly when there is no unsaved work", () => {
    renderTitlebar();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(fakeWindow.close).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("guards unsaved work and discards only after confirmation", async () => {
    renderTitlebar();
    act(() => unsavedWork.set("draft", "Draft memory"));

    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(fakeWindow.close).not.toHaveBeenCalled();
    const dialog = screen.getByRole("dialog", {
      name: "Close with unsaved changes?",
    });
    expect(dialog).toHaveTextContent("1 editor(s) have unsaved changes");

    fireEvent.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(fakeWindow.close).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    fireEvent.click(screen.getByRole("button", { name: "Discard and close" }));
    await waitFor(() => expect(fakeWindow.close).toHaveBeenCalledTimes(1));
    expect(unsavedWork.getSnapshot()).toHaveLength(0);
  });

  it("keeps a drag region while controls stay interactive", () => {
    const { container } = renderTitlebar();
    const titlebar = container.querySelector(".titlebar");
    expect(titlebar).toHaveAttribute("data-tauri-drag-region");
    expect(screen.getByRole("button", { name: "Search knowledge" })).not.toHaveAttribute(
      "data-tauri-drag-region",
    );
    expect(screen.getByRole("button", { name: "Close" })).not.toHaveAttribute(
      "data-tauri-drag-region",
    );
  });

  it("starts native resizing from the edge handles", () => {
    const { container } = renderTitlebar();
    const handle = container.querySelector(".resize-se");
    expect(handle).not.toBeNull();
    fireEvent.mouseDown(handle as Element);
    expect(fakeWindow.startResizeDragging).toHaveBeenCalledWith("SouthEast");
  });

  it("reports the maximize button rectangle for Snap Layouts and clears it", async () => {
    const rect = { x: 900, y: 0, width: 46, height: 40, top: 0, right: 946, bottom: 40, left: 900, toJSON: () => ({}) } as DOMRect;
    const spy = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockReturnValue(rect);
    const { unmount } = renderTitlebar();
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_maximize_button_rect", {
        rect: { x: 900, y: 0, width: 46, height: 40, scale: 1 },
      }),
    );
    unmount();
    expect(invokeMock).toHaveBeenCalledWith("set_maximize_button_rect", { rect: null });
    spy.mockRestore();
  });
});
