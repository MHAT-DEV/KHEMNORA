import { useMemo } from "react";

export function JsonBlock({ value, maxHeight = 240 }: { value: unknown; maxHeight?: number }) {
  const text = useMemo(() => {
    try {
      const serialized = JSON.stringify(value, null, 2);
      return serialized === undefined ? String(value) : serialized;
    } catch {
      return String(value);
    }
  }, [value]);

  return (
    <pre className="json-block" style={{ maxHeight }}>
      {text}
    </pre>
  );
}
