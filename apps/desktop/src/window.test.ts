import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", () => ({ api: { restartApp: vi.fn() } }));

import { api } from "./api";
import { pendingWork, restartRequest, unsavedWork } from "./window";

const apiMock = vi.mocked(api);

beforeEach(() => {
  vi.clearAllMocks();
  unsavedWork.clear();
  pendingWork.clear();
  restartRequest.cancel();
});

describe("restart coordination", () => {
  it("restarts immediately when no work is outstanding", async () => {
    restartRequest.request();

    await vi.waitFor(() =>
      expect(apiMock.restartApp).toHaveBeenCalledTimes(1),
    );
    expect(restartRequest.getSnapshot().phase).toBe("idle");
  });

  it("blocks a restart while a draft is unsaved", () => {
    unsavedWork.set("draft", "Draft memory");
    restartRequest.request();

    expect(apiMock.restartApp).not.toHaveBeenCalled();
    expect(restartRequest.getSnapshot()).toMatchObject({
      phase: "confirm",
      dirty: ["Draft memory"],
      canSave: false,
    });
  });

  it("saves dirty work before restarting", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    unsavedWork.set("draft", "Draft memory", save);
    restartRequest.request();
    expect(restartRequest.getSnapshot().canSave).toBe(true);

    await restartRequest.saveAndRestart();

    expect(save).toHaveBeenCalledTimes(1);
    expect(apiMock.restartApp).toHaveBeenCalledTimes(1);
  });

  it("keeps the app running when a save fails", async () => {
    const save = vi.fn().mockRejectedValue(new Error("disk full"));
    unsavedWork.set("draft", "Draft memory", save);
    restartRequest.request();

    await restartRequest.saveAndRestart();

    expect(apiMock.restartApp).not.toHaveBeenCalled();
    expect(restartRequest.getSnapshot()).toMatchObject({
      phase: "confirm",
      dirty: ["Draft memory"],
    });
    expect(restartRequest.getSnapshot().error).toContain("disk full");
  });

  it("cancel leaves the app running", () => {
    unsavedWork.set("draft", "Draft memory");
    restartRequest.request();

    restartRequest.cancel();

    expect(restartRequest.getSnapshot().phase).toBe("idle");
    expect(apiMock.restartApp).not.toHaveBeenCalled();
  });

  it("blocks a restart while a vault write is in flight", async () => {
    let finish!: () => void;
    const write = pendingWork.run(
      "updateMemory",
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    restartRequest.request();

    expect(apiMock.restartApp).not.toHaveBeenCalled();
    expect(restartRequest.getSnapshot().pending).toEqual(["updateMemory"]);

    await restartRequest.discardAndRestart();
    expect(apiMock.restartApp).not.toHaveBeenCalled();

    finish();
    await write;
    await restartRequest.discardAndRestart();
    await vi.waitFor(() =>
      expect(apiMock.restartApp).toHaveBeenCalledTimes(1),
    );
  });

  it("ignores duplicate restart requests", async () => {
    restartRequest.request();
    restartRequest.request();

    await vi.waitFor(() =>
      expect(apiMock.restartApp).toHaveBeenCalledTimes(1),
    );
  });

  it("keeps the failing draft registered after a partial save", async () => {
    unsavedWork.set("a", "First draft", vi.fn().mockResolvedValue(undefined));
    unsavedWork.set(
      "b",
      "Second draft",
      vi.fn().mockRejectedValue(new Error("rejected")),
    );

    await expect(unsavedWork.saveAll()).rejects.toThrow("rejected");

    expect(unsavedWork.getSnapshot()).toEqual(["Second draft"]);
  });
});
