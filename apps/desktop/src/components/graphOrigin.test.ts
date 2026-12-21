import { describe, expect, it } from "vitest";
import type { Relationship } from "../types";
import { relationshipOrigin } from "./graphOrigin";

const base: Relationship = {
  id: "rel-1",
  from_entity_id: "ent-a",
  to_entity_id: "ent-b",
  relation_type: "works_for",
  confidence: 0.9,
  valid_from: null,
  valid_to: null,
  source_memory_id: null,
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
  metadata: {},
};

describe("relationshipOrigin", () => {
  it("reads a recorded origin", () => {
    expect(relationshipOrigin({ ...base, metadata: { origin: "user" } })).toBe("user");
    expect(relationshipOrigin({ ...base, metadata: { origin: "suggested" } })).toBe(
      "suggested",
    );
  });

  it("labels a source-backed edge as evidence", () => {
    expect(relationshipOrigin({ ...base, source_memory_id: "mem-1" })).toBe(
      "evidence",
    );
  });

  it("never guesses an origin", () => {
    expect(relationshipOrigin(base)).toBe("unknown");
    expect(relationshipOrigin({ ...base, metadata: { origin: "maybe" } })).toBe(
      "unknown",
    );
    expect(relationshipOrigin({ ...base, metadata: null })).toBe("unknown");
    // High confidence alone is not provenance.
    expect(relationshipOrigin({ ...base, confidence: 1 })).toBe("unknown");
  });
});
