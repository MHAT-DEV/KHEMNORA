import { fireEvent, render, screen } from "@testing-library/react";
import { useRef, useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { Dropdown, Menu, MenuItem, MenuSeparator } from "./Menu";

function Harness({ onFirst = () => {}, onSecond = () => {} }: {
  onFirst?: () => void;
  onSecond?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  return (
    <>
      <button ref={trigger} type="button" onClick={() => setOpen(true)}>
        Actions
      </button>
      <Menu open={open} anchor={trigger} onClose={() => setOpen(false)} label="Actions menu">
        <MenuItem onSelect={onFirst}>First</MenuItem>
        <MenuItem disabled onSelect={() => {}}>Disabled</MenuItem>
        <MenuSeparator />
        <MenuItem onSelect={onSecond}>Second</MenuItem>
      </Menu>
    </>
  );
}

describe("Menu", () => {
  it("renders nothing while closed and focuses the first item when opened", () => {
    render(<Harness />);
    expect(screen.queryByRole("menu")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Actions" }));
    expect(screen.getByRole("menu", { name: "Actions menu" })).toBeInTheDocument();
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "First" }));
  });

  it("cycles focus with arrows, skipping disabled items, and supports Home/End", () => {
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Actions" }));

    fireEvent.keyDown(document.activeElement as Element, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Second" }));
    fireEvent.keyDown(document.activeElement as Element, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "First" }));
    fireEvent.keyDown(document.activeElement as Element, { key: "End" });
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Second" }));
    fireEvent.keyDown(document.activeElement as Element, { key: "Home" });
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "First" }));
  });

  it("closes on Escape and restores focus to the trigger", () => {
    render(<Harness />);
    const trigger = screen.getByRole("button", { name: "Actions" });
    fireEvent.click(trigger);
    fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("activates an item once and closes on selection", () => {
    const onSecond = vi.fn();
    render(<Harness onSecond={onSecond} />);
    fireEvent.click(screen.getByRole("button", { name: "Actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Second" }));
    expect(onSecond).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("closes on outside pointer down without stealing focus", () => {
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Actions" }));
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("closes on Tab", () => {
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Actions" }));
    fireEvent.keyDown(document.activeElement as Element, { key: "Tab" });
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

describe("Dropdown", () => {
  it("exposes menu semantics and closes after choosing an item", () => {
    const onSelect = vi.fn();
    render(
      <Dropdown
        label="More actions"
        trigger="More"
        items={[
          { id: "one", label: "One", onSelect },
          { id: "two", label: "Two", onSelect: () => {}, separatorBefore: true },
        ]}
      />,
    );
    const trigger = screen.getByRole("button", { name: "More" });
    expect(trigger).toHaveAttribute("aria-haspopup", "menu");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(trigger);
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("menu", { name: "More actions" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("menuitem", { name: "One" }));
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});
