import { useId, useState, type KeyboardEvent } from "react";
import { useI18n } from "../i18n";

export function TagList({
  tags,
  onRemove,
}: {
  tags: string[];
  onRemove?: (tag: string) => void;
}) {
  const { t } = useI18n();
  if (tags.length === 0) return null;
  return (
    <span className="tag-list">
      {tags.map((tag) => (
        <span className="tag" key={tag}>
          {tag}
          {onRemove ? (
            <button
              type="button"
              className="tag-remove"
              aria-label={t("common.removeTag", { tag })}
              onClick={() => onRemove(tag)}
            >
              ×
            </button>
          ) : null}
        </span>
      ))}
    </span>
  );
}

export function TagInput({
  value,
  onChange,
  placeholder,
  id,
}: {
  value: string[];
  onChange: (tags: string[]) => void;
  placeholder?: string;
  id?: string;
}) {
  const { t } = useI18n();
  const generatedId = useId();
  const [draft, setDraft] = useState("");
  const inputId = id ?? generatedId;

  function commit() {
    const tag = draft.trim().replace(/,$/, "").trim();
    if (!tag) return;
    if (!value.includes(tag)) onChange([...value, tag]);
    setDraft("");
  }

  function handleKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "Enter" || event.key === ",") {
      event.preventDefault();
      commit();
    } else if (event.key === "Backspace" && draft === "" && value.length > 0) {
      onChange(value.slice(0, -1));
    }
  }

  return (
    <div className="tag-input">
      <TagList tags={value} onRemove={(tag) => onChange(value.filter((item) => item !== tag))} />
      <div className="tag-input-row">
        <input
          id={inputId}
          value={draft}
          placeholder={placeholder ?? t("common.addTagHint")}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={handleKeyDown}
        />
        <button type="button" className="tag-add" onClick={commit} disabled={draft.trim() === ""}>
          {t("common.add")}
        </button>
      </div>
    </div>
  );
}
