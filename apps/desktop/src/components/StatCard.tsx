import type { ReactNode } from "react";

export type StatTone = "default" | "good" | "warn" | "bad" | "info";

export function StatCard({
  label,
  value,
  hint,
  tone = "default",
}: {
  label: string;
  value: ReactNode;
  hint?: string;
  tone?: StatTone;
}) {
  return (
    <div className={`stat-card${tone === "default" ? "" : ` stat-card-${tone}`}`}>
      <div className="stat-value">{value}</div>
      <div className="stat-label">{label}</div>
      {hint ? <div className="stat-hint">{hint}</div> : null}
    </div>
  );
}
