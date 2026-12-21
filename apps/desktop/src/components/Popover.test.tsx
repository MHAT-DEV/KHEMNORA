import { fireEvent, render, screen } from "@testing-library/react";
import { useRef, useState } from "react";
import { describe, expect, it } from "vitest";
import { Popover } from "./Popover";

function Harness() {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  return (
    <>
      <button ref={trigger} type="button" onClick={() => setOpen(true)}>
        Details
      </button>
      <Popover
        open={open}
        anchor={trigger}
        onClose={() => setOpen(false)}
        label="Memory details"
      >
        <input aria-label="Title" />
        <button type="button">Save</button>
      </Popover>
    </>
  );
}

describe("Popover", () => {
  it("focuses its first control and closes on Escape with focus restored", () => {
    render(<Harness />);
    const trigger = screen.getByRole("button", { name: "Details" });
    fireEvent.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "Memory details" });
    expect(dialog).toBeInTheDocument();
    expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "Title" }));

    fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("closes on an outside pointer down", () => {
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("stays open for clicks inside", () => {
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    fireEvent.pointerDown(screen.getByRole("textbox", { name: "Title" }));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });
});
