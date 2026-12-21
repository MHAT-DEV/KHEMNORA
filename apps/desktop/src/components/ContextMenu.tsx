// Right-click / keyboard context menu on any surface.
//
// Reuses the shared Menu, so placement, focus, dismissal and motion are
// identical to dropdown menus.

import { useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { pointAnchor } from "../anchored";
import { Menu, MenuItem, MenuSeparator } from "./Menu";

export interface ContextMenuEntry {
  id: string;
  label: string;
  onSelect: () => void;
  disabled?: boolean;
  danger?: boolean;
  shortcut?: string;
  icon?: ReactNode;
  separatorBefore?: boolean;
}

/** What the menu knows when it opens; enough to build entries from the target. */
export interface ContextMenuEvent {
  target: EventTarget | null;
  clientX: number;
  clientY: number;
}

export type ContextMenuEntries =
  | ContextMenuEntry[]
  | ((event: ContextMenuEvent) => ContextMenuEntry[]);

export interface ContextMenuProps {
  entries: ContextMenuEntries;
  children: ReactNode;
  /** Accessible name of the menu. Localize at the call site. */
  label?: string;
  disabled?: boolean;
  className?: string;
}

interface OpenMenu {
  point: { x: number; y: number };
  entries: ContextMenuEntry[];
}

export function ContextMenu({
  entries,
  children,
  label = "Context menu",
  disabled = false,
  className,
}: ContextMenuProps) {
  const [menu, setMenu] = useState<OpenMenu | null>(null);
  const targetRef = useRef<HTMLDivElement>(null);

  function openAt(event: ContextMenuEvent) {
    const resolved = typeof entries === "function" ? entries(event) : entries;
    if (resolved.length === 0) return;
    setMenu({ point: { x: event.clientX, y: event.clientY }, entries: resolved });
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (disabled) return;
    const keyboardMenu =
      event.key === "ContextMenu" || (event.shiftKey && event.key === "F10");
    if (!keyboardMenu) return;
    event.preventDefault();
    const rect = targetRef.current?.getBoundingClientRect();
    openAt({
      target: targetRef.current,
      clientX: (rect?.left ?? 0) + 8,
      clientY: (rect?.top ?? 0) + 8,
    });
  }

  return (
    <>
      <div
        ref={targetRef}
        className={className}
        onContextMenu={(event) => {
          if (disabled) return;
          event.preventDefault();
          openAt({
            target: event.target,
            clientX: event.clientX,
            clientY: event.clientY,
          });
        }}
        onKeyDown={onKeyDown}
      >
        {children}
      </div>
      <Menu
        open={menu !== null}
        anchor={menu ? pointAnchor(menu.point.x, menu.point.y) : null}
        onClose={() => setMenu(null)}
        label={label}
      >
        {menu?.entries.map((entry) => (
          <ContextMenuEntryView key={entry.id} entry={entry} />
        ))}
      </Menu>
    </>
  );
}

function ContextMenuEntryView({ entry }: { entry: ContextMenuEntry }) {
  return (
    <>
      {entry.separatorBefore ? <MenuSeparator /> : null}
      <MenuItem
        onSelect={entry.onSelect}
        disabled={entry.disabled}
        danger={entry.danger}
        shortcut={entry.shortcut}
        icon={entry.icon}
      >
        {entry.label}
      </MenuItem>
    </>
  );
}
