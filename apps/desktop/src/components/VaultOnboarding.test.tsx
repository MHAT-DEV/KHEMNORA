import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { VaultCreation, VaultInfo, VaultLifecycleStatus } from "../types";
import { VaultOnboarding } from "./VaultOnboarding";

const apiMock = vi.hoisted(() => ({
  vaultCreateEncrypted: vi.fn(),
  vaultCreatePlaintext: vi.fn(),
  vaultConvertEncrypted: vi.fn(),
  vaultUnlock: vi.fn(),
  vaultRecover: vi.fn(),
  openVault: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const vault: VaultInfo = {
  vaultDir: "C:\\vaults\\main",
  databasePath: "C:\\vaults\\main\\khemnora.db",
  schemaVersion: 13,
  encrypted: true,
  stats: {
    memories_total: 0,
    memories_active: 0,
    memories_archived: 0,
    documents: 0,
    tags: 0,
    revisions: 0,
    audit_entries: 0,
  },
};

function status(overrides: Partial<VaultLifecycleStatus>): VaultLifecycleStatus {
  return {
    vaultDir: vault.vaultDir,
    databasePath: vault.databasePath,
    state: "uninitialized",
    databaseExists: false,
    databaseEncrypted: false,
    keyEnvelope: false,
    pendingEnvelope: false,
    auditCheckpoint: false,
    configExists: false,
    active: false,
    detail: null,
    ...overrides,
  };
}

function creation(overrides: Partial<VaultCreation>): VaultCreation {
  return {
    info: vault,
    recoveryKey: null,
    backup: null,
    preserved: null,
    warning: null,
    ...overrides,
  };
}

function renderOnboarding(
  lifecycle: VaultLifecycleStatus,
): { onOpened: ReturnType<typeof vi.fn>; onRefresh: ReturnType<typeof vi.fn> } {
  const onOpened = vi.fn();
  const onRefresh = vi.fn();
  render(
    <VaultOnboarding status={lifecycle} onOpened={onOpened} onRefresh={onRefresh} />,
  );
  return { onOpened, onRefresh };
}

describe("VaultOnboarding", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("offers encrypted creation first and requires storing the recovery key", async () => {
    apiMock.vaultCreateEncrypted.mockResolvedValue(
      creation({ recoveryKey: "AAAA-BBBB" }),
    );
    const { onOpened } = renderOnboarding(status({}));

    fireEvent.click(
      screen.getByRole("button", { name: "Create encrypted vault" }),
    );
    await waitFor(() =>
      expect(apiMock.vaultCreateEncrypted).toHaveBeenCalledWith(vault.vaultDir),
    );

    expect(await screen.findByText("AAAA-BBBB")).toBeInTheDocument();
    const continueButton = screen.getByRole("button", { name: "Continue" });
    expect(continueButton).toBeDisabled();
    fireEvent.click(
      screen.getByRole("checkbox", {
        name: "I stored the recovery key in a safe place.",
      }),
    );
    expect(continueButton).toBeEnabled();
    fireEvent.click(continueButton);
    expect(onOpened).toHaveBeenCalledWith(vault);
  });

  it("requires explicit consent before creating an unencrypted vault", async () => {
    apiMock.vaultCreatePlaintext.mockResolvedValue(creation({ recoveryKey: null }));
    renderOnboarding(status({}));

    const create = screen.getByRole("button", {
      name: "Create unencrypted vault",
    });
    expect(create).toBeDisabled();
    fireEvent.click(
      screen.getByRole("checkbox", {
        name: "I understand this vault will not be encrypted at rest.",
      }),
    );
    expect(create).toBeEnabled();
    fireEvent.click(create);
    await waitFor(() =>
      expect(apiMock.vaultCreatePlaintext).toHaveBeenCalledWith(
        vault.vaultDir,
        true,
      ),
    );
  });

  it("warns about a legacy plaintext vault and converts only after consent", async () => {
    apiMock.vaultConvertEncrypted.mockResolvedValue(
      creation({ recoveryKey: "CCCC-DDDD" }),
    );
    renderOnboarding(
      status({
        state: "plaintextLegacy",
        databaseExists: true,
        detail: "This vault is stored unencrypted.",
      }),
    );

    expect(screen.getByText("This vault is not encrypted")).toBeInTheDocument();
    const convert = screen.getByRole("button", { name: "Encrypt this vault" });
    expect(convert).toBeDisabled();
    fireEvent.click(
      screen.getByRole("checkbox", {
        name: /I understand a recovery key will be shown once/,
      }),
    );
    fireEvent.click(convert);
    await waitFor(() =>
      expect(apiMock.vaultConvertEncrypted).toHaveBeenCalledWith(
        vault.vaultDir,
        true,
      ),
    );
  });

  it("unlocks a locked encrypted vault with the recovery key", async () => {
    apiMock.vaultUnlock.mockResolvedValue(vault);
    const { onOpened } = renderOnboarding(
      status({
        state: "encrypted",
        databaseExists: true,
        databaseEncrypted: true,
        keyEnvelope: true,
      }),
    );

    fireEvent.change(screen.getByPlaceholderText(/64 hex characters/), {
      target: { value: "0011-2233" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
    await waitFor(() =>
      expect(apiMock.vaultUnlock).toHaveBeenCalledWith(
        vault.vaultDir,
        "0011-2233",
        "recovery",
      ),
    );
    expect(onOpened).toHaveBeenCalledWith(vault);
  });

  it("runs recovery for an interrupted vault and reports the action", async () => {
    apiMock.vaultRecover.mockResolvedValue({
      action: "retiredPendingEnvelope",
      detail: "The original vault is untouched.",
      status: status({ state: "plaintextLegacy", databaseExists: true }),
    });
    const { onRefresh } = renderOnboarding(
      status({
        state: "interrupted",
        pendingEnvelope: true,
        detail: "An earlier migration was interrupted.",
      }),
    );

    fireEvent.click(screen.getByRole("button", { name: "Run recovery" }));
    await waitFor(() =>
      expect(apiMock.vaultRecover).toHaveBeenCalledWith(vault.vaultDir),
    );
    expect(
      await screen.findByText(/Recovery finished: retiredPendingEnvelope/),
    ).toBeInTheDocument();
    expect(onRefresh).toHaveBeenCalled();
  });
});
