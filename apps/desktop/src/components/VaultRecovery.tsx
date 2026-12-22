import { useI18n } from "../i18n";
import { Button } from "./ui";

/**
 * Full-workspace state for an unopenable vault. It replaces the navigation and
 * pages, which would all fail without a vault, with one clear explanation and a
 * retry. The raw error stays behind a disclosure so it is available without
 * being the first thing a user reads.
 */
export function VaultRecovery({
  error,
  retrying,
  onRetry,
}: {
  error: string;
  retrying: boolean;
  onRetry: () => void;
}) {
  const { t } = useI18n();
  return (
    <div className="vault-recovery">
      <section className="vault-recovery-card" role="alert">
        <div className="vault-recovery-mark" aria-hidden="true">
          !
        </div>
        <h1>{t("shell.vaultUnavailable")}</h1>
        <p className="muted">{t("shell.recoveryDescription")}</p>
        <p className="muted small">{t("shell.recoveryHint")}</p>
        <details className="vault-recovery-details">
          <summary>{t("shell.recoveryDetails")}</summary>
          <pre className="mono small">{error}</pre>
        </details>
        <div className="row-actions">
          <Button onClick={onRetry} disabled={retrying}>
            {retrying ? t("shell.retrying") : t("shell.retry")}
          </Button>
        </div>
      </section>
    </div>
  );
}
