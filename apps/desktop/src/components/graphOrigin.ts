import type { Relationship } from "../types";

// Provenance presentation contract: `metadata.origin` is authoritative.
// A missing origin is never guessed from confidence; a source memory is
// labelled as evidence, everything else stays unknown.

export const ORIGIN_TONE = {
  user: "good",
  agent: "info",
  system: "neutral",
  suggested: "warn",
  evidence: "info",
  unknown: "neutral",
} as const;

export type RelationshipOrigin = keyof typeof ORIGIN_TONE;

const RECORDED: RelationshipOrigin[] = ["user", "agent", "system", "suggested"];

export function relationshipOrigin(relationship: Relationship): RelationshipOrigin {
  const metadata = relationship.metadata;
  if (metadata && typeof metadata === "object" && !Array.isArray(metadata)) {
    const origin = (metadata as Record<string, unknown>).origin;
    if (
      typeof origin === "string" &&
      RECORDED.includes(origin as RelationshipOrigin)
    ) {
      return origin as RelationshipOrigin;
    }
  }
  return relationship.source_memory_id ? "evidence" : "unknown";
}
