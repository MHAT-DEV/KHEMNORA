import { act } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../api", () => ({ api: { restartApp: vi.fn() } }));

import { api } from "../api";
import { LanguageProvider } from "../i18n";
import { pendingWork, restartRequest, unsavedWork } from "../window";
import { RestartGuard } from "./RestartGuard";

const apiMock = vi.mocked(api);

beforeEach(() => {
  vi.clearAllMocks();
  unsavedWork.clear();
  pendingWork.clear();
  restartRequest.cancel();
  document.documentElement.lang = "en";
});

function renderGuard() {
  return render(
    <LanguageProvider>
      <RestartGuard />
    </LanguageProvider>,
  );
}

describe("RestartGuard", () => {
  it("lists blocked drafts and saves them before restarting", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    unsavedWork.set("draft", "Draft memory", save);
    renderGuard();

    act(() => restartRequest.request());

    expect(await screen.findByText("Draft memory")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Save and restart" }));

    await waitFor(() =>
      expect(apiMock.restartApp).toHaveBeenCalledTimes(1),
    );
    expect(save).toHaveBeenCalledTimes(1);
  });

  it("disables saving when no editor can save itself", async () => {
    unsavedWork.set("draft", "Draft memory");
    renderGuard();

    act(() => restartRequest.request());

    expect(await screen.findByText("Draft memory")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Save and restart" }),
    ).toBeDisabled();
  });

  it("cancel closes the dialog without restarting", async () => {
    unsavedWork.set("draft", "Draft memory");
    renderGuard();
    act(() => restartRequest.request());

    fireEvent.click(await screen.findByRole("button", { name: "Keep editing" }));

    await waitFor(() =>
      expect(screen.queryByText("Draft memory")).not.toBeInTheDocument(),
    );
    expect(apiMock.restartApp).not.toHaveBeenCalled();
  });
});

