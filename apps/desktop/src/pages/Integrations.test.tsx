import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import Integrations from "./Integrations";
import { api } from "../api";
import { LanguageProvider, LANGUAGE_STORAGE_KEY } from "../i18n";
import type {
  CliStatus,
  CliVerification,
  DiagnosticCheck,
  IssuedMcpClient,
  McpClientView,
  McpSettingsView,
  McpStatus,
  SystemDiagnostics,
} from "../types";

vi.mock("../api", () => ({
  api: {
    mcpStatus: vi.fn(),
    mcpClients: vi.fn(),
    mcpSettingsGet: vi.fn(),
    mcpSettingsSave: vi.fn(),
    mcpClientCreate: vi.fn(),
    mcpClientRotate: vi.fn(),
    mcpClientRevoke: vi.fn(),
    mcpClientSetCapabilities: vi.fn(),
    mcpClientConfig: vi.fn(),
    mcpServiceStart: vi.fn(),
    mcpServiceStop: vi.fn(),
    mcpDiagnostics: vi.fn(),
    cliStatus: vi.fn(),
    cliInstall: vi.fn(),
    cliAddToPath: vi.fn(),
    cliRemoveFromPath: vi.fn(),
    cliVerify: vi.fn(),
    systemDiagnostics: vi.fn(),
  },
}));

const apiMock = vi.mocked(api);

const client: McpClientView = {
  id: "client-1",
  name: "claude-desktop",
  capabilities: ["read", "search"],
  taskScope: null,
  createdAt: "2026-12-01T10:00:00Z",
  tokenIssuedAt: "2026-12-01T10:00:00Z",
  expiresAt: null,
  revokedAt: null,
  lastUsedAt: null,
  status: "active",
  hasAdmin: false,
};

const issued: IssuedMcpClient = {
  client,
  token: "khem_client-1_secret-once",
};

const mcpStatus: McpStatus = {
  serverName: "khemnora",
  protocolVersion: "2024-11-05",
  transport: "stdio",
  endpoint: "C:\\Program Files\\KHEMNORA\\khem.exe mcp",
  cliAvailable: true,
  cliPath: "C:\\Program Files\\KHEMNORA\\khem.exe",
  cliVersion: "khem 0.2.1",
  authRequired: true,
  tokenEnv: "KHEMNORA_MCP_TOKEN",
  tokenFileEnv: "KHEMNORA_MCP_TOKEN_FILE",
  tokenEnvPresent: false,
  toolCount: 2,
  tools: [
    {
      name: "memory_search",
      description: "Hybrid search over memories.",
      capability: "search",
    },
    {
      name: "memory_recall",
      description: "Recall one memory.",
      capability: "read",
    },
  ],
  toolsWithoutCapability: [],
  clientTotal: 1,
  clientActive: 1,
  clientRevoked: 0,
  clientExpired: 0,
  settings: { defaultCapabilities: ["read", "search"], defaultExpiryDays: null },
  settingsError: null,
  service: {
    running: false,
    pid: null,
    startedAt: null,
    transport: "stdio",
    endpoint: "C:\\Program Files\\KHEMNORA\\khem.exe mcp",
    toolCount: 0,
    error: null,
    logs: [],
  },
};

const settingsView: McpSettingsView = {
  settings: { defaultCapabilities: ["read", "search"], defaultExpiryDays: null },
  error: null,
};

const cliStatus: CliStatus = {
  found: true,
  executable: "C:\\Program Files\\KHEMNORA\\khem.exe",
  source: "bundled",
  version: "khem 0.2.1",
  versionError: null,
  candidates: [
    {
      path: "C:\\Program Files\\KHEMNORA\\khem.exe",
      source: "bundled",
      version: "khem 0.2.1",
      versionError: null,
    },
  ],
  managedDir: "C:\\Users\\me\\AppData\\Roaming\\KHEMNORA\\bin",
  managedCli: "C:\\Users\\me\\AppData\\Roaming\\KHEMNORA\\bin\\khem.exe",
  managedInstalled: false,
  managedDirInUserPath: false,
  resolvedFromPath: null,
  userPathEntries: 21,
  duplicatePathEntries: [],
  userPathError: null,
  pathBackup: null,
  verification: null,
};

const verification: CliVerification = {
  ok: true,
  command: "khem --version",
  resolvedPath: "C:\\Users\\me\\AppData\\Roaming\\KHEMNORA\\bin\\khem.exe",
  version: "khem 0.2.1",
  error: null,
  checkedAt: "2026-12-20T10:00:00Z",
};

const checks: DiagnosticCheck[] = [
  {
    id: "database_integrity",
    state: "healthy",
    summary: "Database integrity check passed.",
    detail: null,
    action: null,
  },
  {
    id: "cli_path",
    state: "warning",
    summary: "The CLI directory is not on the user PATH.",
    detail: null,
    action: "Open the CLI tab and add it to PATH.",
  },
];

const system: SystemDiagnostics = {
  generatedAt: "2026-12-20T10:00:00Z",
  app: {
    name: "KHEMNORA",
    version: "0.2.1",
    executable: "C:\\Program Files\\KHEMNORA\\khemnora-desktop.exe",
    installDir: "C:\\Program Files\\KHEMNORA",
    dataDir: "C:\\Users\\me\\AppData\\Roaming\\KHEMNORA",
    temporaryInstall: false,
  },
  checks,
  vault: null,
  cli: cliStatus,
  vaultError: null,
};

function renderPage() {
  return render(
    <LanguageProvider>
      <Integrations />
    </LanguageProvider>,
  );
}

beforeEach(() => {
  vi.resetAllMocks();
  window.localStorage.clear();
  document.documentElement.lang = "en";
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: vi.fn().mockResolvedValue(undefined) },
  });
  apiMock.mcpStatus.mockResolvedValue(mcpStatus);
  apiMock.mcpClients.mockResolvedValue([client]);
  apiMock.mcpSettingsGet.mockResolvedValue(settingsView);
  apiMock.mcpSettingsSave.mockResolvedValue(settingsView.settings);
  apiMock.mcpClientCreate.mockResolvedValue(issued);
  apiMock.mcpClientRotate.mockResolvedValue(issued);
  apiMock.mcpClientRevoke.mockResolvedValue({ ...client, status: "revoked" });
  apiMock.mcpClientSetCapabilities.mockResolvedValue(client);
  apiMock.mcpClientConfig.mockResolvedValue({
    preset: "claudeDesktop",
    transport: "stdio",
    command: mcpStatus.cliPath ?? "",
    args: ["mcp"],
    config:
      '{\n  "mcpServers": {\n    "khemnora": {\n      "command": "khem.exe",\n      "args": ["mcp"],\n      "env": { "KHEMNORA_MCP_TOKEN": "khem_client-1_secret-once" }\n    }\n  }\n}',
    warning: "This configuration contains a secret token.",
  });
  apiMock.mcpServiceStart.mockResolvedValue({
    ...mcpStatus.service,
    running: true,
    pid: 4242,
    toolCount: 22,
  });
  apiMock.mcpServiceStop.mockResolvedValue(mcpStatus.service);
  apiMock.mcpDiagnostics.mockResolvedValue(checks);
  apiMock.cliStatus.mockResolvedValue(cliStatus);
  apiMock.cliInstall.mockResolvedValue({ ...cliStatus, managedInstalled: true });
  apiMock.cliAddToPath.mockResolvedValue({
    ...cliStatus,
    managedDirInUserPath: true,
  });
  apiMock.cliRemoveFromPath.mockResolvedValue(cliStatus);
  apiMock.cliVerify.mockResolvedValue(verification);
  apiMock.systemDiagnostics.mockResolvedValue(system);
});

describe("Integrations", () => {
  it("shows MCP status, tools and clients without any token", async () => {
    renderPage();

    expect(await screen.findByText(/khemnora · 2024-11-05/)).toBeInTheDocument();
    expect(screen.getByText("memory_search")).toBeInTheDocument();
    expect(screen.getByText("claude-desktop")).toBeInTheDocument();
    expect(screen.queryByTestId("issued-token")).toBeNull();
    expect(screen.getByRole("tab", { name: "MCP" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  });

  it("shows a new token exactly once and generates config with a warning", async () => {
    renderPage();
    await screen.findByText("claude-desktop");

    fireEvent.click(screen.getByRole("button", { name: "New connection" }));
    fireEvent.change(screen.getByPlaceholderText("e.g. claude-desktop"), {
      target: { value: "cursor" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create client" }));

    expect(await screen.findByTestId("issued-token")).toHaveTextContent(
      "khem_client-1_secret-once",
    );
    expect(apiMock.mcpClientCreate).toHaveBeenCalledWith(
      "cursor",
      ["read", "search"],
      null,
      null,
    );
    expect(window.localStorage.length).toBe(0);

    fireEvent.click(
      screen.getByRole("button", { name: "Generate configuration" }),
    );
    expect(
      await screen.findByText("This configuration contains a secret token."),
    ).toBeInTheDocument();
    expect(apiMock.mcpClientConfig).toHaveBeenCalledWith(
      "claudeDesktop",
      "khem_client-1_secret-once",
    );

    fireEvent.click(screen.getByRole("button", { name: "I stored it, hide it" }));
    expect(screen.queryByTestId("issued-token")).toBeNull();
  });

  it("requires confirmation before revoking a client", async () => {
    renderPage();
    await screen.findByText("claude-desktop");

    fireEvent.click(screen.getByRole("button", { name: "Revoke client" }));
    expect(apiMock.mcpClientRevoke).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));

    await waitFor(() =>
      expect(apiMock.mcpClientRevoke).toHaveBeenCalledWith("client-1"),
    );
  });

  it("starts a supervised MCP session with a pasted token", async () => {
    renderPage();
    await screen.findByText("claude-desktop");

    fireEvent.change(screen.getByLabelText(/Client token/), {
      target: { value: "khem_client-1_secret" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Start session" }));

    await waitFor(() =>
      expect(apiMock.mcpServiceStart).toHaveBeenCalledWith(
        "khem_client-1_secret",
      ),
    );
    expect(await screen.findByText("Stop session")).toBeInTheDocument();
  });

  it("reports CLI location, PATH state and verifies a new PowerShell session", async () => {
    renderPage();
    await screen.findByText("claude-desktop");
    fireEvent.click(screen.getByRole("tab", { name: "CLI" }));

    expect((await screen.findAllByText("khem 0.2.1")).length).toBeGreaterThan(0);
    expect(screen.getByText("C:\\Users\\me\\AppData\\Roaming\\KHEMNORA\\bin")).toBeInTheDocument();
    expect(screen.getByText("Not verified in this session.")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Verify in PowerShell" }));
    expect(
      await screen.findByText(
        /New PowerShell session: C:\\Users\\me\\AppData\\Roaming\\KHEMNORA\\bin\\khem.exe/,
      ),
    ).toBeInTheDocument();
  });

  it("renders health checks with actionable severity states", async () => {
    renderPage();
    await screen.findByText("claude-desktop");
    fireEvent.click(screen.getByRole("tab", { name: "System health" }));

    expect(
      await screen.findByText("Database integrity check passed."),
    ).toBeInTheDocument();
    expect(
      screen.getByText("The CLI directory is not on the user PATH."),
    ).toBeInTheDocument();
    expect(screen.getByText("Open the CLI tab and add it to PATH.")).toBeInTheDocument();
    expect(screen.getByText("Warning: 1")).toBeInTheDocument();
    expect(screen.getByText("Healthy: 1")).toBeInTheDocument();
  });

  it("renders the new screen in Thai", async () => {
    window.localStorage.setItem(LANGUAGE_STORAGE_KEY, "th");
    renderPage();
    expect(await screen.findByRole("tab", { name: "สุขภาพระบบ" })).toBeInTheDocument();
    expect(screen.getByText("เครื่องมือที่ใช้ได้")).toBeInTheDocument();
  });
});
