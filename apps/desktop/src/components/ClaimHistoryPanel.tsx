import { useEffect, useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";
import type {
  Claim,
  ClaimConfidence,
  ClaimEvidence,
  ClaimRelationCandidate,
  ClaimStatus,
} from "../types";
import { ConfirmDialog } from "./ConfirmDialog";
import { Badge, Button, ErrorBanner, Field, Loading } from "./ui";

const STATUSES: ClaimStatus[] = [
  "asserted",
  "superseded",
  "retracted",
  "rejected",
];

function statusTone(status: ClaimStatus): "neutral" | "good" | "warn" | "bad" | "info" {
  switch (status) {
    case "asserted":
      return "good";
    case "superseded":
      return "warn";
    case "retracted":
      return "bad";
    case "rejected":
      return "neutral";
  }
}

function claimSummary(claim: Claim): string {
  const negation = claim.polarity < 0 ? "NOT " : "";
  const object = claim.object_number !== null
    ? `${claim.object_number}${claim.object_unit ? ` ${claim.object_unit}` : ""}`
    : claim.object_text;
  return `${claim.subject_text} · ${claim.predicate} · ${negation}${object}`;
}

function shortId(id: string | null): string {
  return id ? id.slice(0, 8) : "—";
}

/**
 * Browse stored claims, follow one supersession chain and undo one reviewed
 * correction. Every irreversible-looking action is confirmed, and the backend
 * still enforces the claim invariants.
 */
export function ClaimHistoryPanel() {
  const { t, dateTime } = useI18n();
  const [status, setStatus] = useState<ClaimStatus | "">("");
  const [claims, setClaims] = useState<Claim[] | null>(null);
  const [selected, setSelected] = useState<Claim | null>(null);
  const [history, setHistory] = useState<Claim[] | null>(null);
  const [evidence, setEvidence] = useState<ClaimEvidence[] | null>(null);
  const [confidence, setConfidence] = useState<ClaimConfidence | null>(null);
  const [explanation, setExplanation] = useState<ClaimRelationCandidate | null>(null);
  const [pairError, setPairError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const [confirmUndo, setConfirmUndo] = useState(false);
  const [note, setNote] = useState("");

  useEffect(() => {
    let live = true;
    setClaims(null);
    setError(null);
    api
      .listClaims(status || null, 100)
      .then((rows) => {
        if (live) setClaims(rows);
      })
      .catch((cause) => {
        if (live) setError(String(cause));
      });
    return () => {
      live = false;
    };
  }, [status, refresh]);

  useEffect(() => {
    if (!selected) {
      setHistory(null);
      setEvidence(null);
      setConfidence(null);
      setExplanation(null);
      setPairError(null);
      return;
    }
    let live = true;
    setHistory(null);
    setEvidence(null);
    setConfidence(null);
    setExplanation(null);
    setPairError(null);
    Promise.allSettled([
      api.claimHistory(selected.id),
      api.claimEvidence(selected.id),
      api.explainClaimConfidence(selected.id),
    ]).then(([historyResult, evidenceResult, confidenceResult]) => {
      if (!live) return;
      if (historyResult.status === "fulfilled") {
        const rows = historyResult.value;
        setHistory(rows);
        if (rows.length > 1) {
          const index = rows.findIndex((row) => row.id === selected.id);
          const left = index > 0 ? rows[index - 1] : rows[0];
          const right = index > 0 ? rows[index] : rows[1];
          api
            .explainClaimPair(left.id, right.id)
            .then((pair) => {
              if (live) setExplanation(pair);
            })
            .catch((cause) => {
              if (live) setPairError(String(cause));
            });
        }
      } else {
        setPairError(String(historyResult.reason));
      }
      if (evidenceResult.status === "fulfilled") {
        setEvidence(evidenceResult.value);
      } else {
        setError(String(evidenceResult.reason));
      }
      if (confidenceResult.status === "fulfilled") {
        setConfidence(confidenceResult.value);
      } else {
        setError(String(confidenceResult.reason));
      }
    });
    return () => {
      live = false;
    };
  }, [selected?.id, refresh]);

  async function undo() {
    if (!selected) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const updated = await api.undoClaimSupersession(
        selected.id,
        note.trim() || null,
        true,
      );
      setSelected(updated);
      setConfirmUndo(false);
      setNote("");
      setNotice(t("claims.undoDone"));
      setRefresh((value) => value + 1);
    } catch (cause) {
      setError(String(cause));
      setConfirmUndo(false);
    } finally {
      setBusy(false);
    }
  }

  const replacement = selected?.superseded_by
    ? history?.find((row) => row.id === selected.superseded_by)
    : undefined;
  const canUndo =
    selected?.status === "superseded" &&
    replacement !== undefined &&
    replacement.status === "asserted" &&
    replacement.tx_to === null;
  const undoBlockedByLaterChange =
    selected?.status === "superseded" && replacement !== undefined && !canUndo;

  return (
    <section className="detail-section" aria-label={t("claims.title")}>
      <h3 className="section-title">{t("claims.title")}</h3>
      <p className="muted small">{t("claims.subtitle")}</p>
      {error ? <ErrorBanner message={error} /> : null}
      {notice ? (
        <p className="muted small" role="status">
          {notice}
        </p>
      ) : null}

      <div className="row-actions">
        <label className="field-inline">
          <span className="field-label">{t("claims.filter")}</span>
          <select
            value={status}
            onChange={(event) =>
              setStatus(event.target.value as ClaimStatus | "")
            }
          >
            <option value="">{t("common.anyStatus")}</option>
            {STATUSES.map((value) => (
              <option key={value} value={value}>
                {t(`claims.status.${value}`)}
              </option>
            ))}
          </select>
        </label>
      </div>

      {claims === null ? (
        <Loading label={t("claims.loading")} />
      ) : claims.length === 0 ? (
        <p className="muted small">{t("claims.empty")}</p>
      ) : (
        <ul className="list">
          {claims.map((claim) => (
            <li key={claim.id}>
              <div className="row-actions">
                <Button
                  variant={selected?.id === claim.id ? "primary" : "ghost"}
                  onClick={() => {
                    setSelected(claim);
                    setNotice(null);
                  }}
                >
                  {claimSummary(claim)}
                </Button>
                <Badge tone={statusTone(claim.status)}>
                  {t(`claims.status.${claim.status}`)}
                </Badge>
                <code>{shortId(claim.id)}</code>
                {claim.memory_id ? <code>mem {shortId(claim.memory_id)}</code> : null}
              </div>
              <p className="muted small">
                {t("claims.validity")}: {claim.valid.from ?? t("claims.unknown")} →{" "}
                {claim.valid.to ?? t("claims.open")}
              </p>
            </li>
          ))}
        </ul>
      )}

      {!selected ? (
        <p className="muted small">{t("claims.select")}</p>
      ) : (
        <div className="detail-stack">
          <section className="detail-section">
            <h4 className="section-title">{t("claims.history")}</h4>
            <p className="muted small">
              {claimSummary(selected)} · {t("claims.current")}: {shortId(selected.id)}
            </p>
            {history === null ? (
              <Loading />
            ) : history.length === 0 ? (
              <p className="muted small">{t("claims.noHistory")}</p>
            ) : (
              <ol className="list">
                {history.map((version) => (
                  <li key={version.id}>
                    <div className="row-actions">
                      <Badge tone={statusTone(version.status)}>
                        {t(`claims.status.${version.status}`)}
                      </Badge>
                      <code>{shortId(version.id)}</code>
                      {version.id === selected.id ? (
                        <Badge tone="info">{t("claims.current")}</Badge>
                      ) : null}
                      {version.superseded_by ? (
                        <span className="muted small">
                          {t("claims.supersededBy")} {shortId(version.superseded_by)}
                        </span>
                      ) : null}
                    </div>
                    <p className="muted small">{claimSummary(version)}</p>
                    <p className="muted small">
                      {t("claims.validity")}: {version.valid.from ?? t("claims.unknown")} →{" "}
                      {version.valid.to ?? t("claims.open")} · {t("claims.transaction")}:{" "}
                      {version.tx_from} → {version.tx_to ?? t("claims.open")}
                    </p>
                    <p className="muted small">
                      {t("claims.confidence")}:{" "}
                      {version.confidence === null
                        ? t("claims.confidenceUnknown")
                        : version.confidence.toFixed(3)}
                      {version.updated_at ? ` · ${dateTime(version.updated_at)}` : ""}
                    </p>
                  </li>
                ))}
              </ol>
            )}

            <div className="row-actions">
              <Button
                variant="danger"
                disabled={!canUndo || busy}
                onClick={() => setConfirmUndo(true)}
              >
                {t("claims.undo")}
              </Button>
              {!canUndo ? (
                <span className="muted small">
                  {undoBlockedByLaterChange
                    ? t("claims.undoBlockedLater")
                    : t("claims.undoUnavailable")}
                </span>
              ) : null}
            </div>
          </section>

          <section className="detail-section">
            <h4 className="section-title">{t("claims.pairExplanation")}</h4>
            {pairError ? <ErrorBanner message={pairError} /> : null}
            {explanation ? (
              <>
                <div className="row-actions">
                  <Badge tone="info">{explanation.relation}</Badge>
                  <span className="muted small">
                    {t("claims.relation")}: {explanation.relation}
                  </span>
                  <span className="muted small">
                    {t("common.score")}: {explanation.score.toFixed(3)}
                  </span>
                </div>
                <p className="muted small">
                  {t("claims.validRelation")}: {explanation.valid_relation}
                </p>
                <div className="row-actions">
                  {[
                    ["scope", explanation.scope_compatible],
                    ["unit", explanation.unit_compatible],
                    ["polarity", explanation.polarity_compatible],
                    ["object", explanation.object_compatible],
                  ].map(([label, ok]) => (
                    <Badge key={String(label)} tone={ok ? "good" : "warn"}>
                      {String(label)}: {ok ? t("claims.compatible") : t("claims.incompatible")}
                    </Badge>
                  ))}
                </div>
                <p className="muted small">{t("claims.reasons")}:</p>
                <ul className="list">
                  {explanation.reasons.map((reason) => (
                    <li key={reason} className="muted small">
                      {reason}
                    </li>
                  ))}
                </ul>
              </>
            ) : history && history.length > 1 ? (
              <Loading />
            ) : (
              <p className="muted small">{t("claims.noPair")}</p>
            )}
          </section>

          <section className="detail-section">
            <h4 className="section-title">{t("claims.confidence")}</h4>
            {confidence ? (
              <>
                <p className="muted small">
                  {confidence.value === null
                    ? t("claims.confidenceUnknown")
                    : confidence.value.toFixed(3)}
                </p>
                {confidence.reasons.map((reason) => (
                  <p key={reason} className="muted small">
                    + {reason}
                  </p>
                ))}
                {confidence.unknowns.map((reason) => (
                  <p key={reason} className="muted small">
                    ? {reason}
                  </p>
                ))}
              </>
            ) : (
              <Loading />
            )}
          </section>

          <section className="detail-section">
            <h4 className="section-title">{t("claims.evidence")}</h4>
            {evidence === null ? (
              <Loading />
            ) : evidence.length === 0 ? (
              <p className="muted small">{t("claims.noEvidence")}</p>
            ) : (
              <ul className="list">
                {evidence.map((row) => (
                  <li key={row.id}>
                    <p className="small">
                      {row.quote ?? t("claims.noQuotation")}
                    </p>
                    <p className="muted small">
                      {row.locator ?? "—"} · {row.document_id ?? "—"} ·{" "}
                      {t("common.confidence")}:{" "}
                      {row.source_reliability === null
                        ? t("claims.confidenceUnknown")
                        : row.source_reliability.toFixed(3)}{" "}
                      ({row.reliability_basis})
                    </p>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </div>
      )}

      <ConfirmDialog
        open={confirmUndo}
        title={t("claims.undoTitle")}
        description={t("claims.undoDescription")}
        confirmLabel={t("claims.undo")}
        busy={busy}
        onCancel={() => setConfirmUndo(false)}
        onConfirm={() => void undo()}
      >
        <Field label={t("claims.undoNote")}>
          <textarea
            value={note}
            rows={2}
            onChange={(event) => setNote(event.target.value)}
          />
        </Field>
      </ConfirmDialog>
    </section>
  );
}
