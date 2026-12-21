import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ContextMenu } from "./ContextMenu";

describe("ContextMenu", () => {
  it("opens at the pointer on right click and runs the chosen entry", () => {
    const copy = vi.fn();
    render(
      <ContextMenu
        label="Row actions"
        entries={[
          { id: "copy", label: "Copy id", onSelect: copy },
          { id: "delete", label: "Delete", onSelect: () => {}, danger: true, separatorBefore: true },
        ]}
      >
        <div>Memory row</div>
      </ContextMenu>,
    );

    fireEvent.contextMenu(screen.getByText("Memory row"), { clientX: 120, clientY: 80 });
    expect(screen.getByRole("menu", { name: "Row actions" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("menuitem", { name: "Copy id" }));
    expect(copy).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("opens from the keyboard with Shift+F10", () => {
    render(
      <ContextMenu entries={[{ id: "open", label: "Open", onSelect: () => {} }]}>
        <div>Row</div>
      </ContextMenu>,
    );
    fireEvent.keyDown(screen.getByText("Row"), { key: "F10", shiftKey: true });
    expect(screen.getByRole("menu")).toBeInTheDocument();
  });

  it("closes with Escape", () => {
    render(
      <ContextMenu entries={[{ id: "open", label: "Open", onSelect: () => {} }]}>
        <div>Row</div>
      </ContextMenu>,
    );
    fireEvent.contextMenu(screen.getByText("Row"), { clientX: 10, clientY: 10 });
    fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("does not open when disabled", () => {
    render(
      <ContextMenu disabled entries={[{ id: "open", label: "Open", onSelect: () => {} }]}>
        <div>Row</div>
      </ContextMenu>,
    );
    fireEvent.contextMenu(screen.getByText("Row"), { clientX: 10, clientY: 10 });
    expect(screen.queryByRole("menu")).toBeNull();
  });
});
