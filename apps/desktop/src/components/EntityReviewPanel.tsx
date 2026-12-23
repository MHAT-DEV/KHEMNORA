import { useEffect, useMemo, useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";
import type {
  ConsolidationPreview,
  ConsolidationProposal,
  Entity,
  EntityAliasRecord,
  EntityCandidate,
  EntityMergeRecord,
  ConsolidationProposalStatus,
} from "../types";
import { ConfirmDialog } from "./ConfirmDialog";
import { Badge, Button, ErrorBanner, Field, Loading } from "./ui";

type PendingAction =
  | { kind: "remove-alias"; alias: string }
  | { kind: "apply"; proposal: ConsolidationProposal }
  | { kind: "revert"; proposal: ConsolidationProposal }
  | null;

function proposalTone(
  status: ConsolidationProposalStatus,
): "neutral" | "good" | "warn" | "bad" | "info" {
  switch (status) {
    case "proposed":
      return "info";
    case "approved":
      return "warn";
    case "applied":
      return "good";
    case "reverted":
      return "neutral";
    case "rejected":
    case "failed":
      return "bad";
  }
}

function shortId(id: string | null): string {
  return id ? id.slice(0, 8) : "—";
}

/**
 * Entity review over the existing core APIs: aliases, explained identity
 * candidates and a propose → approve → apply → revert merge workflow.
 *
 * Nothing is merged on similarity alone. The preview is shown before a
 * proposal exists, incompatible types are refused by core, and apply/revert
 * require a second explicit confirmation.
 */
export function EntityReviewPanel() {
  const { t, dateTime } = useI18n();
  const [entities, setEntities] = useState<Entity[] | null>(null);
  const [filter, setFilter] = useState("");
  const [selected, setSelected] = useState<Entity | null>(null);
  const [aliases, setAliases] = useState<EntityAliasRecord[] | null>(null);
  const [alias, setAlias] = useState("");
  const [language, setLanguage] = useState("");
  const [candidates, setCandidates] = useState<EntityCandidate[] | null>(null);
  const [candidateQuery, setCandidateQuery] = useState("");
  const [preview, setPreview] = useState<ConsolidationPreview | null>(null);
  const [previewPair, setPreviewPair] = useState<{ source: Entity; target: Entity } | null>(
    null,
  );
  const [rationale, setRationale] = useState("");
  const [proposals, setProposals] = useState<ConsolidationProposal[] | null>(null);
  const [history, setHistory] = useState<EntityMergeRecord[] | null>(null);
  const [pending, setPending] = useState<PendingAction>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [entityRefresh, setEntityRefresh] = useState(0);
  const [detailRefresh, setDetailRefresh] = useState(0);

  useEffect(() => {
    let live = true;
    setEntities(null);
    api
      .listEntities(200, 0)
      .then((rows) => {
        if (live) setEntities(rows);
      })
      .catch((cause) => {
        if (live) setError(String(cause));
      });
    return () => {
      live = false;
    };
  }, [entityRefresh]);

  useEffect(() => {
    if (!selected) {
      setAliases(null);
      setCandidates(null);
      setProposals(null);
      setHistory(null);
      return;
    }
    let live = true;
    setAliases(null);
    setCandidates(null);
    setProposals(null);
    setHistory(null);
    Promise.all([
      api.entityAliases(selected.id),
      api.resolveEntityCandidates(candidateQuery || selected.name, selected.entity_type, 20),
      api.consolidationProposals(null, 100),
      api.entityMergeHistory(selected.id),
    ])
      .then(([nextAliases, nextCandidates, nextProposals, nextHistory]) => {
        if (!live) return;
        setAliases(nextAliases);
        setCandidates(
          nextCandidates.filter((row) => row.entity.id !== selected.id),
        );
        setProposals(
          nextProposals.filter(
            (row) =>
              row.kind === "entity_merge" &&
              (row.target_id === selected.id || row.member_ids.includes(selected.id)),
          ),
        );
        setHistory(nextHistory);
      })
      .catch((cause) => {
        if (live) setError(String(cause));
      });
    return () => {
      live = false;
    };
  }, [selected?.id, candidateQuery, detailRefresh]);

  const visibleEntities = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    return (entities ?? []).filter(
      (entity) =>
        !needle ||
        entity.name.toLowerCase().includes(needle) ||
        entity.aliases.some((value) => value.toLowerCase().includes(needle)),
    );
  }, [entities, filter]);

  function choose(entity: Entity) {
    setSelected(entity);
    setCandidateQuery(entity.name);
    setPreview(null);
    setPreviewPair(null);
    setRationale("");
    setNotice(null);
    setError(null);
  }

  async function addAlias() {
    if (!selected || alias.trim().length === 0) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const changed = await api.addEntityAlias(
        selected.id,
        alias.trim(),
        "alias",
        language.trim() || null,
        1,
        null,
      );
      setNotice(
        changed ? t("entityReview.aliasAdded") : t("entityReview.aliasUnchanged"),
      );
      setAlias("");
      setLanguage("");
      setDetailRefresh((value) => value + 1);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  async function previewMerge(candidate: Entity) {
    if (!selected) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const next = await api.previewEntityMerge(candidate.id, selected.id);
      setPreview(next);
      setPreviewPair({ source: candidate, target: selected });
      setRationale("");
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  async function proposeMerge() {
    if (!previewPair || rationale.trim().length === 0) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const proposal = await api.proposeEntityMerge(
        previewPair.source.id,
        previewPair.target.id,
        rationale.trim(),
      );
      setProposals((rows) => [proposal, ...(rows ?? [])]);
      setPreview(null);
      setPreviewPair(null);
      setRationale("");
      setNotice(t("entityReview.proposalCreated"));
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  async function review(proposal: ConsolidationProposal, approve: boolean) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const updated = await api.reviewEntityMerge(proposal.id, approve);
      setProposals((rows) =>
        rows?.map((row) => (row.id === updated.id ? updated : row)) ?? [updated],
      );
      setNotice(t("entityReview.proposalReviewed"));
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  async function runPending() {
    if (!pending) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      if (pending.kind === "remove-alias") {
        const removed = await api.removeEntityAlias(
          selected!.id,
          pending.alias,
          true,
        );
        setNotice(
          removed ? t("entityReview.aliasRemoved") : t("entityReview.aliasMissing"),
        );
        setDetailRefresh((value) => value + 1);
      } else if (pending.kind === "apply") {
        await api.applyEntityMerge(pending.proposal.id, true);
        setNotice(t("entityReview.mergeApplied"));
        setDetailRefresh((value) => value + 1);
        setEntityRefresh((value) => value + 1);
      } else {
        await api.revertEntityMerge(pending.proposal.id, true);
        setNotice(t("entityReview.mergeReverted"));
        setDetailRefresh((value) => value + 1);
        setEntityRefresh((value) => value + 1);
      }
      setPending(null);
    } catch (cause) {
      setError(String(cause));
      setPending(null);
    } finally {
      setBusy(false);
    }
  }

  const dialogTitle = pending
    ? pending.kind === "remove-alias"
      ? t("entityReview.removeAliasTitle")
      : pending.kind === "apply"
        ? t("entityReview.applyTitle")
        : t("entityReview.revertTitle")
    : "";
  const dialogDescription = pending
    ? pending.kind === "remove-alias"
      ? t("entityReview.removeAliasDescription", { alias: pending.alias })
      : pending.kind === "apply"
        ? t("entityReview.applyDescription", {
            source: shortId(pending.proposal.member_ids[0] ?? null),
            target: shortId(pending.proposal.target_id),
          })
        : t("entityReview.revertDescription")
    : "";

  return (
    <section className="detail-section" aria-label={t("entityReview.title")}>
      <h3 className="section-title">{t("entityReview.title")}</h3>
      <p className="muted small">{t("entityReview.subtitle")}</p>
      {error ? <ErrorBanner message={error} /> : null}
      {notice ? (
        <p className="muted small" role="status">
          {notice}
        </p>
      ) : null}

      <div className="detail-stack">
        <section className="detail-section">
          <h4 className="section-title">{t("explorer.entities")}</h4>
          <input
            type="text"
            value={filter}
            placeholder={t("explorer.searchEntities")}
            aria-label={t("explorer.searchEntities")}
            onChange={(event) => setFilter(event.target.value)}
          />
          {entities === null ? (
            <Loading />
          ) : visibleEntities.length === 0 ? (
            <p className="muted small">{t("explorer.noEntities")}</p>
          ) : (
            <ul className="list">
              {visibleEntities.map((entity) => (
                <li key={entity.id}>
                  <div className="row-actions">
                    <Button
                      variant={selected?.id === entity.id ? "primary" : "ghost"}
                      onClick={() => choose(entity)}
                    >
                      {entity.name}
                    </Button>
                    <Badge tone="neutral">{entity.entity_type}</Badge>
                    <code>{shortId(entity.id)}</code>
                    <span className="muted small">
                      {t("entityReview.aliasCount", {
                        count: String(entity.aliases.length),
                      })}
                    </span>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </section>

        {!selected ? (
          <p className="muted small">{t("entityReview.selectEntity")}</p>
        ) : (
          <>
            <section className="detail-section">
              <h4 className="section-title">
                {t("entityReview.aliases")} · {selected.name}
              </h4>
              {aliases === null ? (
                <Loading />
              ) : aliases.length === 0 ? (
                <p className="muted small">{t("entityReview.noAliases")}</p>
              ) : (
                <ul className="list">
                  {aliases.map((row) => (
                    <li key={row.normalized}>
                      <div className="row-actions">
                        <span>{row.alias}</span>
                        <Badge tone="neutral">{row.kind}</Badge>
                        {row.language ? <Badge tone="info">{row.language}</Badge> : null}
                        <span className="muted small">
                          {t("common.confidence")}: {row.confidence.toFixed(3)}
                        </span>
                        <Button
                          variant="danger"
                          disabled={busy}
                          onClick={() =>
                            setPending({ kind: "remove-alias", alias: row.alias })
                          }
                        >
                          {t("entityReview.removeAlias")}
                        </Button>
                      </div>
                      {row.source_memory_id ? (
                        <p className="muted small">
                          {t("claims.provenance")}: {shortId(row.source_memory_id)}
                        </p>
                      ) : null}
                    </li>
                  ))}
                </ul>
              )}
              <div className="row-actions">
                <input
                  type="text"
                  value={alias}
                  placeholder={t("entityReview.aliasPlaceholder")}
                  aria-label={t("entityReview.aliasPlaceholder")}
                  onChange={(event) => setAlias(event.target.value)}
                />
                <input
                  type="text"
                  value={language}
                  placeholder={t("entityReview.languagePlaceholder")}
                  aria-label={t("entityReview.languagePlaceholder")}
                  onChange={(event) => setLanguage(event.target.value)}
                />
                <Button
                  disabled={busy || alias.trim().length === 0}
                  onClick={() => void addAlias()}
                >
                  {t("entityReview.addAlias")}
                </Button>
              </div>
            </section>

            <section className="detail-section">
              <h4 className="section-title">{t("entityReview.candidates")}</h4>
              <div className="row-actions">
                <input
                  type="text"
                  value={candidateQuery}
                  placeholder={t("entityReview.searchCandidates")}
                  aria-label={t("entityReview.searchCandidates")}
                  onChange={(event) => setCandidateQuery(event.target.value)}
                />
              </div>
              {candidates === null ? (
                <Loading />
              ) : candidates.length === 0 ? (
                <p className="muted small">{t("entityReview.noCandidates")}</p>
              ) : (
                <ul className="list">
                  {candidates.map((candidate) => (
                    <li key={candidate.entity.id}>
                      <div className="row-actions">
                        <span>{candidate.entity.name}</span>
                        <Badge tone="neutral">{candidate.entity.entity_type}</Badge>
                        <Badge tone="info">
                          {t(`entityReview.match.${candidate.match_kind}`)}
                        </Badge>
                        <span className="muted small">
                          {t("common.score")}: {candidate.score.toFixed(3)}
                        </span>
                        <Button
                          variant="ghost"
                          disabled={busy}
                          onClick={() => void previewMerge(candidate.entity)}
                        >
                          {t("entityReview.preview")}
                        </Button>
                        <Button
                          variant="ghost"
                          disabled={busy}
                          onClick={() => setAlias(candidate.entity.name)}
                        >
                          {t("entityReview.useAsAlias")}
                        </Button>
                      </div>
                      <p className="muted small">{candidate.reasons.join(" · ")}</p>
                      {candidate.entity.aliases.length > 0 ? (
                        <p className="muted small">
                          {t("common.aliases")}: {candidate.entity.aliases.join(", ")}
                        </p>
                      ) : null}
                    </li>
                  ))}
                </ul>
              )}
            </section>

            {preview && previewPair ? (
              <section className="detail-section">
                <h4 className="section-title">
                  {t("entityReview.mergeCandidateInto", {
                    source: previewPair.source.name,
                    target: previewPair.target.name,
                  })}
                </h4>
                <p className="muted small">
                  {t("entityReview.source")}: {previewPair.source.id} ·{" "}
                  {t("entityReview.target")}: {previewPair.target.id}
                </p>
                <div className="row-actions">
                  <Badge tone={preview.reversible ? "good" : "bad"}>
                    {preview.reversible
                      ? t("entityReview.reversible")
                      : t("entityReview.irreversible")}
                  </Badge>
                  <Badge tone="neutral">{preview.kind}</Badge>
                </div>
                <p className="muted small">{t("entityReview.effects")}:</p>
                <ul className="list">
                  {preview.effects.map((effect) => (
                    <li key={effect} className="muted small">
                      {effect}
                    </li>
                  ))}
                </ul>
                <p className="muted small">{t("entityReview.preserved")}:</p>
                <ul className="list">
                  {preview.preserved.map((item) => (
                    <li key={item} className="muted small">
                      {item}
                    </li>
                  ))}
                </ul>
                {preview.conflicts.length > 0 ? (
                  <>
                    <p className="muted small">{t("entityReview.conflicts")}:</p>
                    <ul className="list">
                      {preview.conflicts.map((conflict) => (
                        <li key={conflict}>
                          <Badge tone="bad">{conflict}</Badge>
                        </li>
                      ))}
                    </ul>
                  </>
                ) : null}
                <Field label={t("entityReview.rationale")}>
                  <input
                    type="text"
                    value={rationale}
                    placeholder={t("entityReview.rationalePlaceholder")}
                    aria-label={t("entityReview.rationale")}
                    onChange={(event) => setRationale(event.target.value)}
                  />
                </Field>
                <div className="row-actions">
                  <Button
                    disabled={
                      busy ||
                      !preview.reversible ||
                      preview.conflicts.length > 0 ||
                      rationale.trim().length === 0
                    }
                    onClick={() => void proposeMerge()}
                  >
                    {t("entityReview.propose")}
                  </Button>
                  <Button
                    variant="ghost"
                    disabled={busy}
                    onClick={() => {
                      setPreview(null);
                      setPreviewPair(null);
                    }}
                  >
                    {t("common.cancel")}
                  </Button>
                </div>
              </section>
            ) : null}

            <section className="detail-section">
              <h4 className="section-title">{t("entityReview.proposals")}</h4>
              {proposals === null ? (
                <Loading />
              ) : proposals.length === 0 ? (
                <p className="muted small">{t("entityReview.noProposals")}</p>
              ) : (
                <ul className="list">
                  {proposals.map((proposal) => (
                    <li key={proposal.id}>
                      <div className="row-actions">
                        <Badge tone={proposalTone(proposal.status)}>
                          {proposal.status}
                        </Badge>
                        <code>{shortId(proposal.member_ids[0] ?? null)}</code>
                        <span aria-hidden="true">→</span>
                        <code>{shortId(proposal.target_id)}</code>
                        {proposal.rationale ? (
                          <span className="muted small">{proposal.rationale}</span>
                        ) : null}
                      </div>
                      <p className="muted small">
                        {t("common.created")}: {dateTime(proposal.created_at)}
                        {proposal.applied_at
                          ? ` · ${t("entityReview.appliedAt")}: ${dateTime(proposal.applied_at)}`
                          : ""}
                        {proposal.reverted_at
                          ? ` · ${t("entityReview.revertedAt")}: ${dateTime(proposal.reverted_at)}`
                          : ""}
                      </p>
                      <div className="row-actions">
                        {proposal.status === "proposed" ? (
                          <>
                            <Button
                              disabled={busy}
                              onClick={() => void review(proposal, true)}
                            >
                              {t("entityReview.approve")}
                            </Button>
                            <Button
                              variant="ghost"
                              disabled={busy}
                              onClick={() => void review(proposal, false)}
                            >
                              {t("entityReview.reject")}
                            </Button>
                          </>
                        ) : null}
                        {proposal.status === "approved" ? (
                          <Button
                            variant="danger"
                            disabled={busy}
                            onClick={() => setPending({ kind: "apply", proposal })}
                          >
                            {t("entityReview.apply")}
                          </Button>
                        ) : null}
                        {proposal.status === "applied" ? (
                          <Button
                            variant="danger"
                            disabled={busy}
                            onClick={() => setPending({ kind: "revert", proposal })}
                          >
                            {t("entityReview.revert")}
                          </Button>
                        ) : null}
                      </div>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            <section className="detail-section">
              <h4 className="section-title">{t("entityReview.history")}</h4>
              {history === null ? (
                <Loading />
              ) : history.length === 0 ? (
                <p className="muted small">{t("entityReview.noHistory")}</p>
              ) : (
                <ul className="list">
                  {history.map((row) => (
                    <li key={row.history_id}>
                      <div className="row-actions">
                        <code>{shortId(row.source_id)}</code>
                        <span aria-hidden="true">→</span>
                        <code>{shortId(row.target_id)}</code>
                        <Badge tone={row.reverted_at ? "neutral" : "good"}>
                          {row.reverted_at
                            ? t("entityReview.reverted")
                            : t("entityReview.merged")}
                        </Badge>
                        <span className="muted small">{row.actor}</span>
                      </div>
                      <p className="muted small">
                        {dateTime(row.applied_at)}
                        {row.reverted_at ? ` → ${dateTime(row.reverted_at)}` : ""}
                        {row.note ? ` · ${row.note}` : ""}
                      </p>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </>
        )}
      </div>

      <ConfirmDialog
        open={pending !== null}
        title={dialogTitle}
        description={dialogDescription}
        busy={busy}
        onCancel={() => setPending(null)}
        onConfirm={() => void runPending()}
      />
    </section>
  );
}
