import { clamp } from "./format";

export function ScoreBar({
  value,
  max = 1,
  label,
}: {
  value: number;
  max?: number;
  label?: string;
}) {
  const ratio = max <= 0 ? 0 : clamp(value / max, 0, 1);
  return (
    <div className="score">
      {label ? <span className="score-label">{label}</span> : null}
      <div
        className="score-track"
        role="meter"
        aria-valuemin={0}
        aria-valuemax={max}
        aria-valuenow={clamp(value, 0, max)}
        aria-label={label ?? "Score"}
      >
        <div className="score-fill" style={{ width: `${(ratio * 100).toFixed(1)}%` }} />
      </div>
      <span className="score-value mono">{value.toFixed(2)}</span>
    </div>
  );
}
