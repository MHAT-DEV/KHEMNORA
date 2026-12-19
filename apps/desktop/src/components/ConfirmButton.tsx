import { useState } from "react";
import { useI18n } from "../i18n";
import { Button } from "./ui";

// Two-step destructive action: first click arms, second click confirms.
export function ConfirmButton({
  children,
  confirmLabel,
  onConfirm,
  disabled,
  variant = "danger",
  title,
}: {
  children: string;
  confirmLabel?: string;
  onConfirm: () => void;
  disabled?: boolean;
  variant?: "primary" | "ghost" | "danger";
  title?: string;
}) {
  const { t } = useI18n();
  const [armed, setArmed] = useState(false);

  if (!armed) {
    return (
      <Button
        variant={variant}
        onClick={() => setArmed(true)}
        disabled={disabled}
        title={title}
      >
        {children}
      </Button>
    );
  }

  return (
    <span
      className="confirm-group"
      role="group"
      aria-label={t("common.confirmation", { action: children })}
    >
      <Button
        variant="danger"
        onClick={() => {
          setArmed(false);
          onConfirm();
        }}
        disabled={disabled}
      >
        {confirmLabel ?? t("common.confirm")}
      </Button>
      <Button variant="ghost" onClick={() => setArmed(false)} disabled={disabled}>
        {t("common.cancel")}
      </Button>
    </span>
  );
}
