import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "../api";
import { mutations } from "../mutations";
import { useEventVersion } from "../events";
import { ConfirmButton } from "../components/ConfirmButton";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { Dialog } from "../components/Dialog";
import { Notice } from "../components/Notice";
import { useToast } from "../components/Toast";
import {
  Badge,
  Button,
  Card,
  EmptyState,
  ErrorBanner,
  Field,
  Loading,
  PageHeader,
} from "../components/ui";
import { useI18n } from "../i18n";
import type {
  CliStatus,
  CliVerification,
  DiagnosticCheck,
  DiagnosticState,
  GeneratedConfig,
  IssuedMcpClient,
  McpCapability,
  McpClientView,
  McpServiceView,
  McpSettings,
  McpStatus,
  SystemDiagnostics,
} from "../types";
import "./workspace.css";

type Tab = "mcp" | "cli" | "health";

const CAPABILITIES: McpCapability[] = [
  "read",
  "search",
  "create",
  "update",
  "delete",
  "admin",
];

const PRESETS: Record<string, McpCapability[]> = {
  read: ["read", "search"],
  knowledge: ["read", "search", "create", "update"],
  full: [...CAPABILITIES],
};

const TONE: Record<DiagnosticState, "good" | "warn" | "bad" | "neutral"> = {
  healthy: "good",
  warning: "warn",
  failed: "bad",
  unavailable: "neutral",
};

const STATE_KEY = {
  healthy: "health.state.healthy",
  warning: "health.state.warning",
  failed: "health.state.failed",
  unavailable: "health.state.unavailable",
} as const;

async function copyText(value: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(value);
    return true;
  } catch {
    return false;
  }
}

function CheckList({ checks }: { checks: DiagnosticCheck[] }) {
  const { t } = useI18n();
  if (checks.length === 0) {
    return <p className="muted">{t("mcp.diagnostics.empty")}</p>;
  }
  return (
    <ul className="check-list">
      {checks.map((check) => (
        <li key={check.id} className={`check-item check-${check.state}`}>
          <div className="check-head">
            <Badge tone={TONE[check.state]}>{t(STATE_KEY[check.state])}</Badge>
            <span className="check-id mono-small">{check.id}</span>
          </div>
          <p>{check.summary}</p>
          {check.detail ? <p className="muted small">{check.detail}</p> : null}
          {check.action ? <p className="muted small">{check.action}</p> : null}
        </li>
      ))}
    </ul>
  );
}

function CapabilityPicker({
  selected,
  onChange,
  disabled,
}: {
  selected: McpCapability[];
  onChange: (value: McpCapability[]) => void;
  disabled?: boolean;
}) {
  function toggle(capability: McpCapability) {
    onChange(
      selected.includes(capability)
        ? selected.filter((item) => item !== capability)
        : [...selected, capability],
    );
  }
  return (
    <div className="pill-row">
      {CAPABILITIES.map((capability) => (
        <label key={capability} className="check">
          <input
            type="checkbox"
            checked={selected.includes(capability)}
            onChange={() => toggle(capability)}
            disabled={disabled}
          />
          <span className="mono-small">{capability}</span>
        </label>
      ))}
    </div>
  );
}

function ServiceCard({
  service,
  token,
  setToken,
  busy,
  onStart,
  onStop,
}: {
  service: McpServiceView;
  token: string;
  setToken: (value: string) => void;
  busy: boolean;
  onStart: () => void;
  onStop: () => void;
}) {
  const { t, dateTime } = useI18n();
  return (
    <Card
      title={t("mcp.service.title")}
      actions={
        <Badge tone={service.running ? "good" : "neutral"}>
          {service.running ? t("mcp.service.running") : t("mcp.service.stopped")}
        </Badge>
      }
    >
      <p className="muted">{t("mcp.service.description")}</p>
      <dl className="kv">
        <dt>{t("mcp.status.transport")}</dt>
        <dd className="mono-small">{service.transport}</dd>
        <dt>{t("mcp.status.endpoint")}</dt>
        <dd className="mono-small">{service.endpoint ?? "-"}</dd>
        {service.pid ? (
          <>
            <dt>{t("mcp.service.pid")}</dt>
            <dd className="mono-small">{service.pid}</dd>
          </>
        ) : null}
        {service.startedAt ? (
          <>
            <dt>{t("mcp.clients.created")}</dt>
            <dd>{dateTime(service.startedAt)}</dd>
          </>
        ) : null}
      </dl>
      {service.error ? <ErrorBanner message={service.error} /> : null}
      {service.running ? (
        <div className="row-actions">
          <Button variant="danger" onClick={onStop} disabled={busy}>
            {t("mcp.service.stop")}
          </Button>
        </div>
      ) : (
        <div className="stack-tight">
          <Field label={t("mcp.service.tokenLabel")} hint={t("mcp.service.tokenHint")}>
            <input
              type="password"
              autoComplete="off"
              value={token}
              onChange={(event) => setToken(event.target.value)}
            />
          </Field>
          <p className="muted small">{t("mcp.service.noToken")}</p>
          <div className="row-actions">
            <Button onClick={onStart} disabled={busy || token.trim().length === 0}>
              {t("mcp.service.start")}
            </Button>
          </div>
        </div>
      )}
      <details className="section-block">
        <summary>{t("mcp.service.logs")}</summary>
        {service.logs.length === 0 ? (
          <p className="muted small">{t("mcp.service.noLogs")}</p>
        ) : (
          <pre className="detail-pre">{service.logs.join("\n")}</pre>
        )}
      </details>
    </Card>
  );
}

/**
 * One-time credential view. Rendered inside the dialog that created or
 * rotated the credential so the secret never moves to another part of the page.
 */
function TokenPanel({
  issued,
  onClose,
}: {
  issued: IssuedMcpClient;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const toast = useToast();
  const [preset, setPreset] = useState<"claudeDesktop" | "vscode">("claudeDesktop");
  const [generated, setGenerated] = useState<GeneratedConfig | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function copy(value: string) {
    const ok = await copyText(value);
    toast.notify({
      tone: ok ? "success" : "error",
      message: ok ? t("common.copied") : t("common.copyFailed"),
    });
  }

  async function generate() {
    setBusy(true);
    setError(null);
    setGenerated(null);
    try {
      setGenerated(await api.mcpClientConfig(preset, issued.token));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="token-once">
      <div className="inline-warning" role="alert">
        {t("mcp.token.oneTime")}
      </div>
      <Field label={t("mcp.token.label")}>
        <code className="token-value" data-testid="issued-token">
          {issued.token}
        </code>
      </Field>
      <div className="row-actions">
        <Button variant="ghost" onClick={() => void copy(issued.token)}>
          {t("mcp.token.copy")}
        </Button>
        <Button variant="ghost" onClick={onClose}>
          {t("mcp.token.close")}
        </Button>
      </div>

      <div className="section-block">
        <h3 className="section-title">{t("mcp.token.configTitle")}</h3>
        <p className="muted">{t("mcp.token.configDescription")}</p>
        <div className="filter-row">
          <Field label={t("mcp.token.preset")}>
            <select
              value={preset}
              onChange={(event) => {
                setPreset(event.target.value as "claudeDesktop" | "vscode");
                setGenerated(null);
              }}
            >
              <option value="claudeDesktop">{t("mcp.token.presetClaude")}</option>
              <option value="vscode">{t("mcp.token.presetVsCode")}</option>
            </select>
          </Field>
          <div className="pill-row push-right">
            <Button onClick={() => void generate()} disabled={busy}>
              {t("mcp.token.generate")}
            </Button>
          </div>
        </div>
        {error ? <ErrorBanner message={error} /> : null}
        {generated ? (
          <>
            <Notice tone="bad">{generated.warning}</Notice>
            <pre className="json-block detail-pre">{generated.config}</pre>
            <div className="row-actions">
              <Button variant="ghost" onClick={() => void copy(generated.config)}>
                {t("integrations.copy")}
              </Button>
            </div>
            <p className="muted small">{t("mcp.token.regenerateHint")}</p>
          </>
        ) : null}
      </div>
    </div>
  );
}

function McpPanel({ goCli }: { goCli: () => void }) {
  const { t, dateTime } = useI18n();
  const toast = useToast();
  const [status, setStatus] = useState<McpStatus | null>(null);
  const [clients, setClients] = useState<McpClientView[]>([]);
  const [settings, setSettings] = useState<McpSettings | null>(null);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const [diagnostics, setDiagnostics] = useState<DiagnosticCheck[] | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [serviceToken, setServiceToken] = useState("");

  // Credential workflow: the secret stays in the dialog that created it.
  const [createOpen, setCreateOpen] = useState(false);
  const [issued, setIssued] = useState<IssuedMcpClient | null>(null);
  const [issuedMode, setIssuedMode] = useState<"created" | "rotated">("created");
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [capabilities, setCapabilities] = useState<McpCapability[]>([
    "read",
    "search",
  ]);
  const [expiryDays, setExpiryDays] = useState("");
  const [taskScope, setTaskScope] = useState("");
  const [editing, setEditing] = useState<McpClientView | null>(null);
  const [editCapabilities, setEditCapabilities] = useState<McpCapability[]>([]);
  const [pendingAction, setPendingAction] = useState<
    { kind: "rotate" | "revoke"; client: McpClientView } | null
  >(null);

  const version = useEventVersion({ resources: ["mcp", "cli", "vault"] });

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [nextStatus, nextClients, nextSettings] = await Promise.all([
        api.mcpStatus(),
        api.mcpClients(),
        api.mcpSettingsGet(),
      ]);
      setStatus(nextStatus);
      setClients(nextClients);
      setSettings(nextSettings.settings);
      setSettingsError(nextSettings.error);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, version]);

  useEffect(() => {
    if (!settings) return;
    setCapabilities(settings.defaultCapabilities);
  }, [settings]);

  function closeCreate() {
    if (busy) return;
    setCreateOpen(false);
    setIssued(null);
    setDialogError(null);
    setName("");
    setTaskScope("");
    setExpiryDays("");
  }

  async function createClient() {
    if (name.trim().length === 0) {
      setDialogError(t("common.requiredFields"));
      return;
    }
    if (capabilities.length === 0) {
      setDialogError(t("mcp.create.noCapabilities"));
      return;
    }
    const days = Number.parseInt(expiryDays, 10);
    const expiresAt =
      Number.isFinite(days) && days > 0
        ? new Date(Date.now() + days * 86_400_000).toISOString()
        : null;
    setBusy(true);
    setDialogError(null);
    try {
      const result = await mutations.createMcpClient(
        name.trim(),
        capabilities,
        expiresAt,
        taskScope.trim() || null,
      );
      setIssued(result);
      setIssuedMode("created");
      await load();
    } catch (err) {
      // The dialog keeps every entered value.
      setDialogError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function rotate(client: McpClientView) {
    setBusy(true);
    setDialogError(null);
    try {
      const result = await mutations.rotateMcpClient(client.id);
      setPendingAction(null);
      setIssued(result);
      setIssuedMode("rotated");
      await load();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function revoke(client: McpClientView) {
    setBusy(true);
    setError(null);
    try {
      await mutations.revokeMcpClient(client.id);
      setPendingAction(null);
      toast.notify({ tone: "success", message: t("mcp.clients.revokedToast") });
      await load();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function saveCapabilities() {
    if (!editing) return;
    setBusy(true);
    setDialogError(null);
    try {
      await mutations.setMcpCapabilities(editing.id, editCapabilities);
      setEditing(null);
      toast.notify({ tone: "success", message: t("mcp.clients.capabilitySaved") });
      await load();
    } catch (err) {
      setDialogError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function saveSettings() {
    if (!settings) return;
    setBusy(true);
    setError(null);
    try {
      setSettings(await api.mcpSettingsSave(settings));
      toast.notify({ tone: "success", message: t("mcp.settings.saved") });
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function startService() {
    setBusy(true);
    setError(null);
    try {
      const service = await api.mcpServiceStart(serviceToken);
      setServiceToken("");
      setStatus((current) => (current ? { ...current, service } : current));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function stopService() {
    setBusy(true);
    setError(null);
    try {
      const service = await api.mcpServiceStop();
      setStatus((current) => (current ? { ...current, service } : current));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function runDiagnostics() {
    setBusy(true);
    setError(null);
    try {
      setDiagnostics(await api.mcpDiagnostics());
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  const unmapped = status?.toolsWithoutCapability ?? [];

  return (
    <>
      {loading ? <Loading /> : null}
      {error ? <ErrorBanner message={error} /> : null}

      {status ? (
        <>
          <Card
            title={t("mcp.title")}
            actions={
              <Badge tone={status.authRequired ? "good" : "warn"}>
                {status.authRequired
                  ? t("mcp.status.authRequired")
                  : t("mcp.status.cliMissing")}
              </Badge>
            }
          >
            <p className="muted">{t("mcp.subtitle")}</p>
            <dl className="kv">
              <dt>{t("mcp.status.server")}</dt>
              <dd className="mono-small">
                {status.serverName} · {status.protocolVersion}
              </dd>
              <dt>{t("mcp.status.transport")}</dt>
              <dd className="mono-small">{status.transport}</dd>
              <dt>{t("mcp.status.endpoint")}</dt>
              <dd className="mono-small">{status.endpoint ?? "-"}</dd>
              <dt>{t("mcp.status.cli")}</dt>
              <dd className="mono-small">
                {status.cliAvailable ? (
                  <>
                    {status.cliPath}
                    {status.cliVersion ? ` · ${status.cliVersion}` : ""}
                  </>
                ) : (
                  <span className="tone-bad">{t("mcp.status.cliMissing")}</span>
                )}
              </dd>
              <dt>{t("mcp.status.tools")}</dt>
              <dd>{status.toolCount}</dd>
              <dt>{t("mcp.status.clients")}</dt>
              <dd>
                {t("mcp.status.clientSummary", {
                  active: status.clientActive,
                  revoked: status.clientRevoked,
                  expired: status.clientExpired,
                  total: status.clientTotal,
                })}
              </dd>
              <dt>{t("mcp.status.tokenEnv")}</dt>
              <dd className="mono-small">
                {status.tokenEnv}:{" "}
                {status.tokenEnvPresent
                  ? t("mcp.status.tokenEnvSet")
                  : t("mcp.status.tokenEnvUnset")}
              </dd>
            </dl>
            {!status.cliAvailable ? (
              <div className="row-actions">
                <Notice tone="bad">{t("mcp.status.cliMissing")}</Notice>
                <Button variant="ghost" onClick={goCli}>
                  {t("integrations.tab.cli")}
                </Button>
              </div>
            ) : null}
          </Card>

          <ServiceCard
            service={status.service}
            token={serviceToken}
            setToken={setServiceToken}
            busy={busy}
            onStart={() => void startService()}
            onStop={() => void stopService()}
          />

          <Card
            title={t("mcp.clients.title")}
            actions={
              <Button
                onClick={() => {
                  setIssued(null);
                  setDialogError(null);
                  setCreateOpen(true);
                }}
              >
                {t("mcp.clients.newClient")}
              </Button>
            }
          >
            <p className="muted">{t("mcp.clients.description")}</p>
            {clients.length === 0 ? (
              <EmptyState title={t("mcp.clients.empty")} />
            ) : (
              <ul className="entity-list">
                {clients.map((client) => (
                  <li key={client.id} className="entity-item">
                    <div className="check-head">
                      <strong>{client.name}</strong>
                      <Badge
                        tone={
                          client.status === "active"
                            ? "good"
                            : client.status === "expired"
                              ? "warn"
                              : "neutral"
                        }
                      >
                        {client.status === "active"
                          ? t("mcp.clients.active")
                          : client.status === "expired"
                            ? t("mcp.clients.expired")
                            : t("mcp.clients.revoked")}
                      </Badge>
                      {client.hasAdmin ? (
                        <Badge tone="warn">{t("mcp.clients.adminBadge")}</Badge>
                      ) : null}
                    </div>
                    <p className="mono-small">
                      {client.capabilities.join(", ") || "-"}
                    </p>
                    <p className="muted small">
                      {t("mcp.clients.created")}: {dateTime(client.createdAt)} ·{" "}
                      {t("mcp.clients.lastUsed")}:{" "}
                      {client.lastUsedAt
                        ? dateTime(client.lastUsedAt)
                        : t("mcp.clients.never")}{" "}
                      · {t("mcp.clients.expires")}:{" "}
                      {client.expiresAt
                        ? dateTime(client.expiresAt)
                        : t("mcp.clients.never")}
                    </p>
                    {client.status === "active" ? (
                      <div className="row-actions">
                        <Button
                          variant="ghost"
                          onClick={() => {
                            setDialogError(null);
                            setEditing(client);
                            setEditCapabilities(client.capabilities);
                          }}
                          disabled={busy}
                        >
                          {t("mcp.clients.editCapabilities")}
                        </Button>
                        <Button
                          variant="ghost"
                          onClick={() => setPendingAction({ kind: "rotate", client })}
                          disabled={busy}
                        >
                          {t("mcp.clients.rotate")}
                        </Button>
                        <Button
                          variant="ghost"
                          onClick={() => setPendingAction({ kind: "revoke", client })}
                          disabled={busy}
                        >
                          {t("mcp.clients.revoke")}
                        </Button>
                      </div>
                    ) : null}
                  </li>
                ))}
              </ul>
            )}
          </Card>

          <Card title={t("mcp.tools.title")}>
            <p className="muted">{t("mcp.tools.description")}</p>
            {unmapped.length > 0 ? (
              <Notice tone="bad">
                {t("mcp.tools.unmappedWarning", { count: unmapped.length })}
              </Notice>
            ) : null}
            <ul className="entity-list">
              {status.tools.map((tool) => (
                <li key={tool.name} className="entity-item">
                  <div className="check-head">
                    <strong className="mono-small">{tool.name}</strong>
                    <Badge tone={tool.capability ? "info" : "bad"}>
                      {tool.capability ?? t("mcp.tools.noCapability")}
                    </Badge>
                  </div>
                  <p className="muted small">{tool.description}</p>
                </li>
              ))}
            </ul>
          </Card>

          <Card title={t("mcp.settings.title")}>
            <p className="muted">{t("mcp.settings.description")}</p>
            {settingsError ? <ErrorBanner message={settingsError} /> : null}
            {settings ? (
              <>
                <CapabilityPicker
                  selected={settings.defaultCapabilities}
                  onChange={(value) =>
                    setSettings({ ...settings, defaultCapabilities: value })
                  }
                  disabled={busy}
                />
                <Field label={t("mcp.settings.expiryDays")}>
                  <input
                    className="number-input"
                    inputMode="numeric"
                    value={settings.defaultExpiryDays ?? ""}
                    onChange={(event) => {
                      const parsed = Number.parseInt(event.target.value, 10);
                      setSettings({
                        ...settings,
                        defaultExpiryDays: Number.isFinite(parsed) ? parsed : null,
                      });
                    }}
                  />
                </Field>
                <div className="row-actions">
                  <Button onClick={() => void saveSettings()} disabled={busy}>
                    {t("mcp.settings.save")}
                  </Button>
                </div>
              </>
            ) : null}
          </Card>

          <Card
            title={t("mcp.diagnostics.title")}
            actions={
              <Button
                variant="ghost"
                onClick={() => void runDiagnostics()}
                disabled={busy}
              >
                {t("mcp.diagnostics.run")}
              </Button>
            }
          >
            <p className="muted">{t("mcp.diagnostics.description")}</p>
            {diagnostics ? <CheckList checks={diagnostics} /> : null}
          </Card>
        </>
      ) : null}

      {/* Create credential: form, then the one-time secret in the same dialog. */}
      <Dialog
        open={createOpen}
        title={
          issued && issuedMode === "created"
            ? t("mcp.token.dialogTitle")
            : t("mcp.clients.createTitle")
        }
        description={
          issued && issuedMode === "created"
            ? t("mcp.token.title", { name: issued.client.name })
            : t("mcp.clients.createDescription")
        }
        onClose={closeCreate}
        busy={busy}
        size="large"
        footer={
          issued && issuedMode === "created" ? undefined : (
            <>
              <Button variant="ghost" onClick={closeCreate} disabled={busy}>
                {t("common.cancel")}
              </Button>
              <button
                type="submit"
                form="mcp-create-form"
                className="button button-primary"
                disabled={busy || name.trim().length === 0}
              >
                {t("mcp.create.submit")}
              </button>
            </>
          )
        }
      >
        {issued && issuedMode === "created" ? (
          <TokenPanel issued={issued} onClose={closeCreate} />
        ) : (
          <form
            id="mcp-create-form"
            className="form-stack"
            onSubmit={(event) => {
              event.preventDefault();
              void createClient();
            }}
          >
            {dialogError ? <ErrorBanner message={dialogError} /> : null}
            <Field label={t("mcp.create.name")}>
              <input
                autoFocus
                value={name}
                placeholder={t("mcp.create.namePlaceholder")}
                onChange={(event) => setName(event.target.value)}
              />
            </Field>
            <div className="form-row">
              <Field
                label={t("mcp.create.expiryDays")}
                hint={t("mcp.create.expiryHint")}
              >
                <input
                  className="number-input"
                  inputMode="numeric"
                  value={expiryDays}
                  onChange={(event) => setExpiryDays(event.target.value)}
                />
              </Field>
              <Field
                label={t("mcp.create.taskScope")}
                hint={t("mcp.create.taskScopeHint")}
              >
                <input
                  value={taskScope}
                  onChange={(event) => setTaskScope(event.target.value)}
                />
              </Field>
            </div>
            <div className="stack-tight">
              <span className="field-label">{t("mcp.create.capabilities")}</span>
              <div className="pill-row">
                <Button variant="ghost" onClick={() => setCapabilities(PRESETS.read)}>
                  {t("mcp.create.presetRead")}
                </Button>
                <Button
                  variant="ghost"
                  onClick={() => setCapabilities(PRESETS.knowledge)}
                >
                  {t("mcp.create.presetKnowledge")}
                </Button>
                <Button variant="ghost" onClick={() => setCapabilities(PRESETS.full)}>
                  {t("mcp.create.presetFull")}
                </Button>
              </div>
              <CapabilityPicker
                selected={capabilities}
                onChange={setCapabilities}
                disabled={busy}
              />
              {capabilities.includes("admin") ? (
                <Notice tone="bad">{t("mcp.create.adminWarning")}</Notice>
              ) : null}
            </div>
          </form>
        )}
      </Dialog>

      {/* Rotated credential: a new secret, shown once. */}
      <Dialog
        open={issued !== null && issuedMode === "rotated"}
        title={t("mcp.token.dialogTitle")}
        description={issued ? t("mcp.token.title", { name: issued.client.name }) : undefined}
        onClose={() => setIssued(null)}
        size="large"
      >
        {issued ? (
          <TokenPanel issued={issued} onClose={() => setIssued(null)} />
        ) : null}
      </Dialog>

      {/* Edit permissions. */}
      <Dialog
        open={editing !== null}
        title={t("mcp.clients.editTitle")}
        description={t("mcp.clients.editDescription")}
        onClose={() => setEditing(null)}
        busy={busy}
        footer={
          <>
            <Button
              variant="ghost"
              onClick={() => setEditing(null)}
              disabled={busy}
            >
              {t("common.cancel")}
            </Button>
            {editing &&
            editCapabilities.includes("admin") &&
            !editing.hasAdmin ? (
              <ConfirmButton
                onConfirm={() => void saveCapabilities()}
                disabled={busy}
              >
                {t("mcp.clients.saveCapabilities")}
              </ConfirmButton>
            ) : (
              <Button onClick={() => void saveCapabilities()} disabled={busy}>
                {t("mcp.clients.saveCapabilities")}
              </Button>
            )}
          </>
        }
      >
        {dialogError ? <ErrorBanner message={dialogError} /> : null}
        <CapabilityPicker
          selected={editCapabilities}
          onChange={setEditCapabilities}
          disabled={busy}
        />
        {editCapabilities.includes("admin") && !editing?.hasAdmin ? (
          <Notice tone="bad">{t("mcp.create.adminWarning")}</Notice>
        ) : null}
      </Dialog>

      <ConfirmDialog
        open={pendingAction?.kind === "rotate"}
        title={t("mcp.clients.rotateTitle")}
        description={t("mcp.clients.rotateDescription")}
        busy={busy}
        onCancel={() => setPendingAction(null)}
        onConfirm={() => {
          if (pendingAction) void rotate(pendingAction.client);
        }}
      />

      <ConfirmDialog
        open={pendingAction?.kind === "revoke"}
        title={t("mcp.clients.revokeTitle")}
        description={t("mcp.clients.revokeDescription")}
        busy={busy}
        onCancel={() => setPendingAction(null)}
        onConfirm={() => {
          if (pendingAction) void revoke(pendingAction.client);
        }}
      />
    </>
  );
}

function CliPanel() {
  const { t, dateTime } = useI18n();
  const toast = useToast();
  const [status, setStatus] = useState<CliStatus | null>(null);
  const [verification, setVerification] = useState<CliVerification | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const version = useEventVersion({ resources: ["cli", "vault"] });

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setStatus(await api.cliStatus());
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, version]);

  async function run(action: () => Promise<CliStatus>) {
    setBusy(true);
    setError(null);
    try {
      setStatus(await action());
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function verify() {
    setBusy(true);
    setError(null);
    try {
      const result = await api.cliVerify();
      setVerification(result);
      toast.notify({
        tone: result.ok ? "success" : "error",
        message: result.ok
          ? t("cli.verify.ok", {
              path: result.resolvedPath ?? "-",
              version: result.version ?? "-",
            })
          : t("cli.verify.failed", { error: result.error ?? "-" }),
      });
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  const yesNo = (value: boolean) =>
    value ? t("cli.status.yes") : t("cli.status.no");

  return (
    <>
      {loading ? <Loading /> : null}
      {error ? <ErrorBanner message={error} /> : null}

      {status ? (
        <>
          <Card title={t("cli.title")}>
            <p className="muted">{t("cli.subtitle")}</p>
            {!status.found ? (
              <Notice tone="bad">{t("cli.status.notFound")}</Notice>
            ) : null}
            {status.userPathError ? (
              <ErrorBanner
                message={t("cli.status.pathError", {
                  error: status.userPathError,
                })}
              />
            ) : null}
            <dl className="kv">
              <dt>{t("cli.status.found")}</dt>
              <dd className="mono-small">{status.executable ?? "-"}</dd>
              <dt>{t("cli.status.version")}</dt>
              <dd>{status.version ?? status.versionError ?? "-"}</dd>
              <dt>{t("cli.status.source")}</dt>
              <dd className="mono-small">{status.source ?? "-"}</dd>
              <dt>{t("cli.status.managedDir")}</dt>
              <dd className="mono-small">{status.managedDir}</dd>
              <dt>{t("cli.status.managedInstalled")}</dt>
              <dd>{yesNo(status.managedInstalled)}</dd>
              <dt>{t("cli.status.inPath")}</dt>
              <dd>{yesNo(status.managedDirInUserPath)}</dd>
              <dt>{t("cli.status.resolvedPath")}</dt>
              <dd className="mono-small">{status.resolvedFromPath ?? "-"}</dd>
              <dt>{t("cli.status.pathEntries")}</dt>
              <dd>{status.userPathEntries}</dd>
              <dt>{t("cli.status.duplicates")}</dt>
              <dd className="mono-small">
                {status.duplicatePathEntries.length > 0
                  ? status.duplicatePathEntries.join("; ")
                  : t("common.none")}
              </dd>
            </dl>
            {status.pathBackup ? (
              <p className="muted small">
                {t("cli.action.backup", {
                  date: dateTime(status.pathBackup.createdAt),
                })}
              </p>
            ) : null}
            <div className="pill-row">
              {status.managedInstalled ? (
                <ConfirmButton
                  onConfirm={() => void run(() => api.cliInstall(null, true))}
                  disabled={busy || !status.found}
                >
                  {t("cli.action.reinstall")}
                </ConfirmButton>
              ) : (
                <Button
                  onClick={() => void run(() => api.cliInstall(null, false))}
                  disabled={busy || !status.found}
                >
                  {t("cli.action.install")}
                </Button>
              )}
              {status.managedDirInUserPath ? (
                <ConfirmButton
                  onConfirm={() => void run(() => api.cliRemoveFromPath())}
                  disabled={busy}
                >
                  {t("cli.action.removePath")}
                </ConfirmButton>
              ) : (
                <Button
                  onClick={() => void run(() => api.cliAddToPath())}
                  disabled={busy || !status.managedInstalled}
                >
                  {t("cli.action.addPath")}
                </Button>
              )}
              <Button variant="ghost" onClick={() => void verify()} disabled={busy}>
                {t("cli.action.verify")}
              </Button>
            </div>
            <p className="muted small">{t("cli.action.installHint")}</p>
            <p className="muted small">{t("cli.action.pathHint")}</p>
          </Card>

          <Card title={t("cli.candidates.title")}>
            {status.candidates.length === 0 ? (
              <EmptyState title={t("cli.status.notFound")} />
            ) : (
              <ul className="entity-list">
                {status.candidates.map((candidate) => (
                  <li key={candidate.path} className="entity-item">
                    <div className="check-head">
                      <strong className="mono-small">{candidate.path}</strong>
                      <Badge tone="neutral">{candidate.source}</Badge>
                      {candidate.version ? (
                        <Badge tone="good">{candidate.version}</Badge>
                      ) : (
                        <Badge tone="bad">{candidate.versionError}</Badge>
                      )}
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </Card>

          <Card title={t("cli.action.verify")}>
            {verification ? (
              verification.ok ? (
                <Notice tone="good">
                  {t("cli.verify.ok", {
                    path: verification.resolvedPath ?? "-",
                    version: verification.version ?? "-",
                  })}
                </Notice>
              ) : (
                <Notice tone="bad">
                  {t("cli.verify.failed", {
                    error: verification.error ?? "-",
                  })}
                </Notice>
              )
            ) : (
              <p className="muted">{t("cli.verify.never")}</p>
            )}
          </Card>
        </>
      ) : null}
    </>
  );
}

export function HealthPanel() {
  const { t, dateTime } = useI18n();
  const [data, setData] = useState<SystemDiagnostics | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setData(await api.systemDiagnostics());
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const counts = useMemo(() => {
    const result: Record<DiagnosticState, number> = {
      healthy: 0,
      warning: 0,
      failed: 0,
      unavailable: 0,
    };
    for (const check of data?.checks ?? []) result[check.state] += 1;
    return result;
  }, [data]);

  return (
    <>
      {loading ? <Loading /> : null}
      {error ? <ErrorBanner message={error} /> : null}
      {data ? (
        <>
          <Card
            title={t("health.title")}
            actions={
              <Button variant="ghost" onClick={() => void load()} disabled={loading}>
                {t("health.refresh")}
              </Button>
            }
          >
            <p className="muted">{t("health.subtitle")}</p>
            <div className="pill-row">
              <Badge tone="good">
                {t("health.state.healthy")}: {counts.healthy}
              </Badge>
              <Badge tone="warn">
                {t("health.state.warning")}: {counts.warning}
              </Badge>
              <Badge tone="bad">
                {t("health.state.failed")}: {counts.failed}
              </Badge>
              <Badge tone="neutral">
                {t("health.state.unavailable")}: {counts.unavailable}
              </Badge>
              <span className="muted small">
                {t("health.generated", { date: dateTime(data.generatedAt) })}
              </span>
            </div>
          </Card>

          <Card title={t("health.app.title")}>
            <dl className="kv">
              <dt>{t("health.version")}</dt>
              <dd>v{data.app.version}</dd>
              <dt>{t("health.executable")}</dt>
              <dd className="mono-small">{data.app.executable}</dd>
              <dt>{t("health.installDir")}</dt>
              <dd className="mono-small">{data.app.installDir}</dd>
              <dt>{t("health.dataDir")}</dt>
              <dd className="mono-small">{data.app.dataDir}</dd>
            </dl>
            {data.app.temporaryInstall ? (
              <Notice tone="bad">{t("health.tempWarning")}</Notice>
            ) : null}
            {data.vaultError ? (
              <Notice tone="bad">
                {t("health.vaultError", { error: data.vaultError })}
              </Notice>
            ) : null}
          </Card>

          <Card title={t("health.title")}>
            {data.checks.length === 0 ? (
              <p className="muted">{t("health.empty")}</p>
            ) : (
              <CheckList checks={data.checks} />
            )}
          </Card>
        </>
      ) : null}
    </>
  );
}

export default function Integrations({ embedded = false }: { embedded?: boolean }) {
  const { t } = useI18n();
  const [tab, setTab] = useState<Tab>("mcp");
  const tabs: { id: Tab; label: string }[] = [
    { id: "mcp", label: t("integrations.tab.mcp") },
    { id: "cli", label: t("integrations.tab.cli") },
    { id: "health", label: t("integrations.tab.health") },
  ];
  return (
    <>
      {embedded ? null : (
        <PageHeader
          title={t("integrations.title")}
          subtitle={t("integrations.subtitle")}
        />
      )}
      <div className="tabs" role="tablist" aria-label={t("integrations.title")}>
        {tabs.map((item) => (
          <button
            key={item.id}
            type="button"
            role="tab"
            aria-selected={tab === item.id}
            className={`tab${tab === item.id ? " active" : ""}`}
            onClick={() => setTab(item.id)}
          >
            {item.label}
          </button>
        ))}
      </div>
      {tab === "mcp" ? <McpPanel goCli={() => setTab("cli")} /> : null}
      {tab === "cli" ? <CliPanel /> : null}
      {tab === "health" ? <HealthPanel /> : null}
    </>
  );
}
