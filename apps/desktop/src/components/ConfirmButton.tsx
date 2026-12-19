import { useState } from "react";
import { Button } from "./ui";

// Two-step destructive action: first click arms, second click confirms.
export function ConfirmButton({
  children,
  confirmLabel = "Confirm",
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
  const [armed, setArmed] = useState(false);

  if (!armed) {
    return (
      <Button variant={variant} onClick={() => setArmed(true)} disabled={disabled} title={title}>
        {children}
      </Button>
    );
  }

  return (
    <span className="confirm-group" role="group" aria-label={`${children} confirmation`}>
      <Button
        variant="danger"
        onClick={() => {
          setArmed(false);
          onConfirm();
        }}
        disabled={disabled}
      >
        {confirmLabel}
      </Button>
      <Button variant="ghost" onClick={() => setArmed(false)} disabled={disabled}>
        Cancel
      </Button>
    </span>
  );
}
