// Shared loader for the organization tree. One fetch serves the navigator and
// the collection contents page; live events reload both consistently.

import { useCallback, useEffect, useState } from "react";
import { api } from "./api";
import { useEventVersion } from "./events";
import type { Collection, Space } from "./types";

export interface OrganizationData {
  spaces: Space[];
  collections: Collection[];
  loading: boolean;
  error: string | null;
  reload: () => Promise<void>;
}

export function useOrganizationData(): OrganizationData {
  const [spaces, setSpaces] = useState<Space[]>([]);
  const [collections, setCollections] = useState<Collection[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const version = useEventVersion({ resources: ["organization", "vault"] });

  const reload = useCallback(async () => {
    setLoading(true);
    try {
      const [nextSpaces, nextCollections] = await Promise.all([
        api.spaces(false),
        api.collections(null, false),
      ]);
      setSpaces(nextSpaces);
      setCollections(nextCollections);
      setError(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload, version]);

  return { spaces, collections, loading, error, reload };
}
