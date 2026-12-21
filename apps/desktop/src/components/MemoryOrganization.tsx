import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import { useEventVersion } from "../events";
import { mutations } from "../mutations";
import type { Collection, MembershipView } from "../types";
import { useI18n } from "../i18n";
import { Dialog } from "./Dialog";
import { Badge, Button, EmptyState, ErrorBanner, Field, Loading } from "./ui";
import { useToast } from "./Toast";

/**
 * Where one knowledge item lives. Memberships are shown with their space and
 * collection names; changing them never changes the item.
 */
export function MemoryOrganization({
  itemKind,
  itemId,
}: {
  itemKind: "memory" | "document";
  itemId: string;
}) {
  const { t } = useI18n();
  const toast = useToast();
  const [memberships, setMemberships] = useState<MembershipView[]>([]);
  const [collections, setCollections] = useState<Collection[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [addOpen, setAddOpen] = useState(false);
  const [collectionId, setCollectionId] = useState("");
  const [primary, setPrimary] = useState(false);
  const [busy, setBusy] = useState(false);

  const version = useEventVersion({ resources: ["organization", "vault"] });

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const [nextMemberships, nextCollections] = await Promise.all([
        api.itemMemberships(itemKind, itemId),
        api.collections(null, false),
      ]);
      setMemberships(nextMemberships);
      setCollections(nextCollections);
      setError(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, [itemKind, itemId]);

  useEffect(() => {
    void load();
  }, [load, version]);

  async function add() {
    if (!collectionId) return;
    setBusy(true);
    try {
      await mutations.collectionMemberAdd(
        collectionId,
        itemKind,
        itemId,
        primary,
      );
      toast.notify({ tone: "success", message: t("org.added") });
      setAddOpen(false);
      setPrimary(false);
      await load();
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  async function remove(membership: MembershipView) {
    setBusy(true);
    try {
      await mutations.collectionMemberRemove(
        membership.collection_id,
        itemKind,
        itemId,
      );
      toast.notify({ tone: "success", message: t("org.removed") });
      await load();
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  async function makePrimary(membership: MembershipView) {
    setBusy(true);
    try {
      await mutations.collectionPrimarySet(
        itemKind,
        itemId,
        membership.collection_id,
      );
      toast.notify({ tone: "success", message: t("org.primarySet") });
      await load();
    } catch (err) {
      toast.notify({ tone: "error", message: String(err) });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="detail-section">
      <div className="section-head">
        <h3 className="section-title">{t("org.membershipTitle")}</h3>
        <div className="push-right">
          <Button variant="ghost" onClick={() => setAddOpen(true)} disabled={busy}>
            {t("org.addToCollection")}
          </Button>
        </div>
      </div>

      {loading && memberships.length === 0 ? <Loading /> : null}
      {error ? <ErrorBanner message={error} /> : null}
      {!loading && !error && memberships.length === 0 ? (
        <p className="muted">{t("org.noMemberships")}</p>
      ) : null}

      <ul className="membership-list">
        {memberships.map((membership) => (
          <li
            key={membership.collection_id}
            className="membership-item"
          >
            <div className="membership-label">
              <span>{membership.space_name}</span>
              <span className="muted"> / </span>
              <strong>{membership.collection_name}</strong>
              {membership.is_primary ? (
                <Badge tone="good">{t("org.primaryBadge")}</Badge>
              ) : null}
            </div>
            <div className="row-actions">
              {membership.is_primary ? null : (
                <Button
                  variant="ghost"
                  onClick={() => void makePrimary(membership)}
                  disabled={busy}
                >
                  {t("org.setPrimary")}
                </Button>
              )}
              <Button
                variant="ghost"
                onClick={() => void remove(membership)}
                disabled={busy}
              >
                {t("org.remove")}
              </Button>
            </div>
          </li>
        ))}
      </ul>

      <Dialog
        open={addOpen}
        title={t("org.addToCollection")}
        description={t("org.addHint")}
        onClose={() => setAddOpen(false)}
        busy={busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setAddOpen(false)} disabled={busy}>
              {t("common.cancel")}
            </Button>
            <Button onClick={() => void add()} disabled={busy || !collectionId}>
              {t("org.add")}
            </Button>
          </>
        }
      >
        <div className="form-stack">
          {collections.length === 0 ? (
            <EmptyState
              title={t("org.noCollections")}
              description={t("org.noCollectionsHint")}
            />
          ) : null}
          <Field label={t("org.pickCollection")}>
            <select
              autoFocus
              value={collectionId}
              onChange={(event) => setCollectionId(event.target.value)}
            >
              <option value="">…</option>
              {collections.map((collection) => (
                <option key={collection.id} value={collection.id}>
                  {collection.name}
                </option>
              ))}
            </select>
          </Field>
          <label className="check">
            <input
              type="checkbox"
              checked={primary}
              onChange={(event) => setPrimary(event.target.checked)}
            />
            {t("org.makePrimary")}
          </label>
        </div>
      </Dialog>
    </div>
  );
}
