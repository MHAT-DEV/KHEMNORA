import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ToastProvider, useToast, type ToastInput } from "./Toast";

function Trigger({ input }: { input: ToastInput }) {
  const toast = useToast();
  return (
    <button type="button" onClick={() => toast.notify(input)}>
      notify
    </button>
  );
}

function renderToast(input: ToastInput) {
  return render(
    <ToastProvider>
      <Trigger input={input} />
    </ToastProvider>,
  );
}

describe("Toast", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("announces a message and dismisses it automatically", () => {
    renderToast({ tone: "success", message: "Saved." });
    fireEvent.click(screen.getByRole("button", { name: "notify" }));

    const toast = screen.getByTestId("toast");
    expect(toast).toHaveTextContent("Saved.");
    expect(toast).toHaveAttribute("role", "status");

    act(() => {
      vi.advanceTimersByTime(4_000);
    });
    expect(screen.queryByTestId("toast")).toBeNull();
  });

  it("keeps persistent warnings until the user dismisses them", () => {
    renderToast({
      tone: "warning",
      message: "Store the credential now.",
      persist: true,
    });
    fireEvent.click(screen.getByRole("button", { name: "notify" }));

    act(() => {
      vi.advanceTimersByTime(120_000);
    });
    expect(screen.getByTestId("toast")).toHaveTextContent(
      "Store the credential now.",
    );

    fireEvent.click(screen.getByRole("button", { name: "Dismiss notification" }));
    expect(screen.queryByTestId("toast")).toBeNull();
  });

  it("uses the alert role for errors and runs an action", () => {
    const onClick = vi.fn();
    renderToast({
      tone: "error",
      message: "Update failed.",
      action: { label: "Retry", onClick },
    });
    fireEvent.click(screen.getByRole("button", { name: "notify" }));

    expect(screen.getByTestId("toast")).toHaveAttribute("role", "alert");
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(onClick).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("toast")).toBeNull();
  });

  it("caps the number of visible toasts", () => {
    renderToast({ message: "first" });
    const button = screen.getByRole("button", { name: "notify" });
    for (let index = 0; index < 7; index += 1) fireEvent.click(button);

    expect(screen.getAllByTestId("toast")).toHaveLength(5);
  });
});
