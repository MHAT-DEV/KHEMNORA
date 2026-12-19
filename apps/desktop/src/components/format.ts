// Small formatting helpers shared by pages. Keep them pure and
// locale-independent so tests stay deterministic.

export function formatDate(value: string | null | undefined): string {
  if (!value) return "—";
  return value.replace("T", " ").replace(/Z$/, "").slice(0, 19);
}

export function shortId(value: string): string {
  return value.length > 12 ? `${value.slice(0, 8)}…` : value;
}

export function clamp(value: number, min: number, max: number): number {
  if (Number.isNaN(value)) return min;
  return Math.min(max, Math.max(min, value));
}

export function parseScore(value: string, fallback: number): number {
  if (value.trim() === "") return fallback;
  const parsed = Number(value);
  return Number.isFinite(parsed) ? clamp(parsed, 0, 1) : fallback;
}
