import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { EmptyState, ErrorBanner, Loading } from "./ui";

describe("ui primitives", () => {
  it("announces loading and errors to assistive technology", () => {
    const { rerender } = render(<Loading label="Opening vault…" />);
    const status = screen.getByRole("status");
    expect(status).toHaveTextContent("Opening vault…");
    expect(status).toHaveAttribute("aria-live", "polite");

    rerender(<ErrorBanner message="vault not configured" />);
    expect(screen.getByRole("alert")).toHaveTextContent("vault not configured");

    rerender(<EmptyState title="Nothing here" description="Add a memory" />);
    expect(screen.getByRole("heading", { name: "Nothing here" })).toBeInTheDocument();
  });
});
