import type { MemoryKind, VerificationStatus } from "../types";

export type Tone = "neutral" | "good" | "warn" | "bad" | "info";

export function kindTone(kind: MemoryKind): Tone {
  switch (kind) {
    case "episodic":
      return "info";
    case "semantic":
      return "good";
    case "procedural":
      return "warn";
    case "project":
      return "info";
    case "strategic":
      return "good";
    case "working":
      return "neutral";
  }
}

export function verificationTone(status: VerificationStatus): Tone {
  switch (status) {
    case "verified":
    case "user_provided":
      return "good";
    case "ai_generated":
      return "info";
    case "inference":
      return "warn";
    case "conflicting":
    case "outdated":
      return "bad";
    case "unverified":
      return "neutral";
  }
}
