import { useEffect, useState } from "react";
import { api } from "../api";
import { useI18n, type MessageKey } from "../i18n";
import type {
  VaultCreation,
  VaultInfo,
  VaultLifecycleStatus,
  VaultRecoveryOutcome,
} from "../types";
import { Button, ErrorBanner, Field } from "./ui";

/**
 * First-launch and recovery experience. It is the only screen shown while no
 * vault is open, so the app never falls through to an empty plaintext vault.
 */
export function VaultOnboarding({
  status,
  onOpened,
  onRefresh,
}: {
  status: VaultLifecycleStatus;
  onOpened: (info: VaultInfo) => void;
  onRefresh: () => void;
}) {
  const { t } = useI18n();
  const [path, setPath] = useState(status.vaultDir);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [creation, setCreation] = useState<VaultCreation | null>(null);
  const [recoveryAck, setRecoveryAck] = useState(false);
  const [plaintextAck, setPlaintextAck] = useState(false);
  const [convertAck, setConvertAck] = useState(false);
  const [key, setKey] = useState("");
  const [copied, setCopied] = useState(false);
  const [recovery, setRecovery] = useState<VaultRecoveryOutcome | null>(null);

  useEffect(() => {
    setPath(status.vaultDir);
  }, [status.vaultDir]);

  async function run<T>(action: () => Promise<T>): Promise<T | null> {
    setBusy(true);
    setError(null);
    try {
      return await action();
    } catch (actionError) {
      setError(String(actionError));
      return null;
    } finally {
      setBusy(false);
    }
  }

  async function createEncrypted() {
    const result = await run(() => api.vaultCreateEncrypted(path));
    if (result) {
      setRecoveryAck(false);
      setCreation(result);
    }
  }

  async function openExisting() {
    const info = await run(() => api.openVault(path));
    if (info) onOpened(info);
  }

  async function unlock(credential: "recovery" | "master") {
    const info = await run(() =>
      api.vaultUnlock(
        path,
        credential === "recovery" ? key.trim() || null : null,
        credential,
      ),
    );
    if (info) onOpened(info);
  }

  async function convert() {
    const result = await run(() => api.vaultConvertEncrypted(path, true));
    if (result) {
      setRecoveryAck(false);
      setConvertAck(false);
      setCreation(result);
    }
  }

  async function createPlaintext() {
    const result = await run(() => api.vaultCreatePlaintext(path, true));
    if (result) {
      setPlaintextAck(false);
      setCreation(result);
    }
  }

  async function recover() {
    const result = await run(() => api.vaultRecover(path));
    if (result) {
      setRecovery(result);
      onRefresh();
    }
  }

  async function copyKey(value: string) {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  }

  if (creation) {
    const keyValue = creation.recoveryKey;
    const createdInfo = creation.info;
    return (
      <div className="vault-onboarding">
        <section className="vault-onboarding-card" aria-labelledby="vault-recovery-heading">
          <h1 id="vault-recovery-heading">
            {keyValue ? t("onboarding.recoveryTitle") : t("onboarding.plaintextCreatedTitle")}
          </h1>
          {keyValue ? (
            <>
              <p className="muted">{t("onboarding.recoveryBody")}</p>
              <pre className="vault-recovery-key mono" data-testid="recovery-key">
                {keyValue}
              </pre>
              <div className="row-actions">
                <Button variant="ghost" onClick={() => void copyKey(keyValue)}>
                  {copied ? t("onboarding.copied") : t("onboarding.copy")}
                </Button>
              </div>
            </>
          ) : (
            <p className="muted">{t("onboarding.plaintextCreatedBody")}</p>
          )}
          {creation.backup ? (
            <p className="muted small">
              {t("onboarding.backupKept", { path: creation.backup })}
            </p>
          ) : null}
          {creation.preserved ? (
            <p className="muted small">
              {t("onboarding.originalKept", { path: creation.preserved })}
            </p>
          ) : null}
          {creation.warning ? (
            <div className="vault-onboarding-warning" role="alert">
              {creation.warning}
            </div>
          ) : null}
          {keyValue ? (
            <label className="checkbox">
              <input
                type="checkbox"
                checked={recoveryAck}
                onChange={(event) => setRecoveryAck(event.target.checked)}
              />
              <span>{t("onboarding.recoveryStored")}</span>
            </label>
          ) : null}
          <div className="row-actions">
            <Button
              disabled={busy || (keyValue !== null && !recoveryAck)}
              onClick={() => {
                if (createdInfo) {
                  onOpened(createdInfo);
                } else {
                  setCreation(null);
                  onRefresh();
                }
              }}
            >
              {createdInfo ? t("onboarding.continue") : t("onboarding.retry")}
            </Button>
          </div>
        </section>
      </div>
    );
  }

  const stateLabel =
    status.state === "encrypted"
      ? t("onboarding.stateEncrypted")
      : status.state === "plaintextLegacy"
        ? t("onboarding.statePlaintext")
        : status.state === "interrupted"
          ? t("onboarding.stateInterrupted")
          : status.state === "needsRecovery"
            ? t("onboarding.stateNeedsRecovery")
            : t("onboarding.stateUninitialized");

  return (
    <div className="vault-onboarding">
      <section className="vault-onboarding-card" aria-labelledby="vault-onboarding-heading">
        <header className="vault-onboarding-head">
          <div>
            <h1 id="vault-onboarding-heading">
              {status.state === "encrypted" ? t("onboarding.lockedTitle") : t("onboarding.title")}
            </h1>
            <p className="muted">{t("onboarding.subtitle")}</p>
          </div>
          <span className={`vault-state-badge state-${status.state}`}>{stateLabel}</span>
        </header>

        {error ? <ErrorBanner message={error} /> : null}

        <Field label={t("onboarding.pathLabel")} hint={t("onboarding.pathHint")}>
          <input
            className="input mono"
            value={path}
            spellCheck={false}
            onChange={(event) => setPath(event.target.value)}
          />
        </Field>

        {status.state === "uninitialized" ? (
          <>
            <div className="vault-onboarding-section">
              <h2>{t("onboarding.createEncryptedTitle")}</h2>
              <p className="muted">{t("onboarding.createEncryptedBody")}</p>
              <div className="row-actions">
                <Button disabled={busy || !path.trim()} onClick={() => void createEncrypted()}>
                  {busy ? t("onboarding.busy") : t("onboarding.createEncrypted")}
                </Button>
              </div>
            </div>
            <VaultOpenSection busy={busy} onOpen={() => void openExisting()} t={t} />
            <details className="vault-onboarding-advanced">
              <summary>{t("onboarding.plaintextAdvanced")}</summary>
              <p className="muted small">{t("onboarding.plaintextWarning")}</p>
              <label className="checkbox">
                <input
                  type="checkbox"
                  checked={plaintextAck}
                  onChange={(event) => setPlaintextAck(event.target.checked)}
                />
                <span>{t("onboarding.plaintextConfirm")}</span>
              </label>
              <div className="row-actions">
                <Button
                  variant="danger"
                  disabled={busy || !plaintextAck || !path.trim()}
                  onClick={() => void createPlaintext()}
                >
                  {t("onboarding.createPlaintext")}
                </Button>
              </div>
            </details>
          </>
        ) : null}

        {status.state === "encrypted" ? (
          <>
            <div className="vault-onboarding-section">
              <h2>{t("onboarding.lockedTitle")}</h2>
              <p className="muted">{t("onboarding.lockedBody")}</p>
              <Field label={t("onboarding.recoveryKeyLabel")}>
                <input
                  className="input mono"
                  value={key}
                  placeholder={t("onboarding.recoveryKeyPlaceholder")}
                  spellCheck={false}
                  autoComplete="off"
                  onChange={(event) => setKey(event.target.value)}
                />
              </Field>
              <div className="row-actions">
                <Button
                  disabled={busy || !key.trim()}
                  onClick={() => void unlock("recovery")}
                >
                  {t("onboarding.unlock")}
                </Button>
                <Button
                  variant="ghost"
                  disabled={busy}
                  onClick={() => void unlock("master")}
                >
                  {t("onboarding.unlockWithCredential")}
                </Button>
              </div>
            </div>
            <VaultOpenSection busy={busy} onOpen={() => void openExisting()} t={t} />
          </>
        ) : null}

        {status.state === "plaintextLegacy" ? (
          <>
            <div className="vault-onboarding-warning" role="note">
              <h2>{t("onboarding.legacyTitle")}</h2>
              <p>{t("onboarding.legacyBody")}</p>
            </div>
            <div className="row-actions">
              <Button variant="ghost" disabled={busy} onClick={() => void openExisting()}>
                {t("onboarding.openLegacy")}
              </Button>
            </div>
            <div className="vault-onboarding-section">
              <label className="checkbox">
                <input
                  type="checkbox"
                  checked={convertAck}
                  onChange={(event) => setConvertAck(event.target.checked)}
                />
                <span>{t("onboarding.convertConfirm")}</span>
              </label>
              <div className="row-actions">
                <Button disabled={busy || !convertAck} onClick={() => void convert()}>
                  {t("onboarding.convert")}
                </Button>
              </div>
            </div>
          </>
        ) : null}

        {status.state === "interrupted" || status.state === "needsRecovery" ? (
          <div className="vault-onboarding-section">
            <h2>{t("onboarding.interruptedTitle")}</h2>
            <p className="muted">{status.detail ?? t("onboarding.interruptedBody")}</p>
            <div className="row-actions">
              <Button disabled={busy} onClick={() => void recover()}>
                {t("onboarding.recover")}
              </Button>
            </div>
            {recovery ? (
              <p className="muted small" role="status">
                {t("onboarding.recoverDone")}: {recovery.action}
                {recovery.detail ? ` — ${recovery.detail}` : ""}
              </p>
            ) : null}
          </div>
        ) : null}
      </section>
    </div>
  );
}

function VaultOpenSection({
  busy,
  onOpen,
  t,
}: {
  busy: boolean;
  onOpen: () => void;
  t: (key: MessageKey) => string;
}) {
  return (
    <div className="vault-onboarding-section">
      <h2>{t("onboarding.openExistingTitle")}</h2>
      <p className="muted">{t("onboarding.openExistingBody")}</p>
      <div className="row-actions">
        <Button variant="ghost" disabled={busy} onClick={onOpen}>
          {t("onboarding.openExisting")}
        </Button>
      </div>
    </div>
  );
}
