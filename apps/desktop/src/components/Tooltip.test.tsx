import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Tooltip } from "./Tooltip";

describe("Tooltip", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("waits for the hover delay, then describes the trigger", () => {
    render(
      <Tooltip label="Minimize window">
        <button type="button">Minimize</button>
      </Tooltip>,
    );
    const trigger = screen.getByRole("button", { name: "Minimize" });
    fireEvent.mouseEnter(trigger);
    expect(screen.queryByRole("tooltip")).toBeNull();

    act(() => vi.advanceTimersByTime(400));
    const tooltip = screen.getByRole("tooltip");
    expect(tooltip).toHaveTextContent("Minimize window");
    expect(trigger).toHaveAttribute("aria-describedby", tooltip.id);

    fireEvent.mouseLeave(trigger);
    expect(screen.queryByRole("tooltip")).toBeNull();
    expect(trigger).not.toHaveAttribute("aria-describedby");
  });

  it("shows immediately on keyboard focus and hides on blur", () => {
    render(
      <Tooltip label="Search">
        <button type="button">Search</button>
      </Tooltip>,
    );
    const trigger = screen.getByRole("button", { name: "Search" });
    fireEvent.focus(trigger);
    act(() => vi.advanceTimersByTime(0));
    expect(screen.getByRole("tooltip")).toHaveTextContent("Search");
    fireEvent.blur(trigger);
    expect(screen.queryByRole("tooltip")).toBeNull();
  });

  it("dismisses with Escape", () => {
    render(
      <Tooltip label="Close">
        <button type="button">Close</button>
      </Tooltip>,
    );
    fireEvent.focus(screen.getByRole("button", { name: "Close" }));
    act(() => vi.advanceTimersByTime(0));
    expect(screen.getByRole("tooltip")).toBeInTheDocument();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("tooltip")).toBeNull();
  });

  it("preserves the trigger's own handlers", () => {
    const onClick = vi.fn();
    const onFocus = vi.fn();
    render(
      <Tooltip label="Hint">
        <button type="button" onClick={onClick} onFocus={onFocus}>
          Press
        </button>
      </Tooltip>,
    );
    const trigger = screen.getByRole("button", { name: "Press" });
    fireEvent.click(trigger);
    fireEvent.focus(trigger);
    expect(onClick).toHaveBeenCalledTimes(1);
    expect(onFocus).toHaveBeenCalledTimes(1);
  });

  it("cancels a pending tooltip when the pointer leaves early", () => {
    render(
      <Tooltip label="Hint">
        <button type="button">Early</button>
      </Tooltip>,
    );
    const trigger = screen.getByRole("button", { name: "Early" });
    fireEvent.mouseEnter(trigger);
    act(() => vi.advanceTimersByTime(100));
    fireEvent.mouseLeave(trigger);
    act(() => vi.advanceTimersByTime(400));
    expect(screen.queryByRole("tooltip")).toBeNull();
  });
});
