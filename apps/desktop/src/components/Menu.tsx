// Shared menu surface: one implementation for menus and dropdowns.
//
// Contract: anchored in CSS pixels, portal to <body>, roving focus over
// enabled items, Escape/Tab/outside-click dismissal, and focus restored to the
// trigger for keyboard or item activation. See SHARED_INTERACTION_COMPONENTS.md.

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import {
  resolveAnchor,
  surfaceStyle,
  useAnchoredPosition,
  type AnchorInput,
  type Placement,
} from "../anchored";

interface MenuContextValue {
  /** Close the menu and return focus to the trigger. */
  close: () => void;
}

const MenuContext = createContext<MenuContextValue | null>(null);

export interface MenuProps {
  open: boolean;
  anchor: AnchorInput | null;
  onClose: () => void;
  /** Accessible name of the menu. Always localize at the call site. */
  label: string;
  placement?: Placement;
  children: ReactNode;
  className?: string;
}

export function Menu({
  open,
  anchor,
  onClose,
  label,
  placement = "bottom-start",
  children,
  className,
}: MenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const restoreRef = useRef<HTMLElement | null>(null);
  const restoreOnClose = useRef(true);
  const anchorRef = useRef(anchor);
  anchorRef.current = anchor;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const position = useAnchoredPosition(
    open,
    () => resolveAnchor(anchorRef.current),
    menuRef,
    placement,
  );

  const close = useCallback(() => {
    restoreOnClose.current = true;
    onCloseRef.current();
  }, []);

  useEffect(() => {
    if (!open) return;
    const active = document.activeElement;
    const current = anchorRef.current;
    const anchorElement =
      current && "current" in current ? current.current : null;
    restoreRef.current =
      active instanceof HTMLElement && active !== document.body ? active : anchorElement;
    const menu = menuRef.current;
    const items = () =>
      Array.from(
        menu?.querySelectorAll<HTMLElement>(
          '[role="menuitem"]:not([disabled]):not([aria-disabled="true"])',
        ) ?? [],
      );

    const first = items()[0];
    if (first) first.focus();
    else menu?.focus();

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        close();
        return;
      }
      if (event.key === "Tab") {
        event.preventDefault();
        close();
        return;
      }
      const list = items();
      if (list.length === 0) return;
      const index = list.indexOf(document.activeElement as HTMLElement);
      if (event.key === "ArrowDown") {
        event.preventDefault();
        list[(index + 1 + list.length) % list.length].focus();
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        list[(index - 1 + list.length) % list.length].focus();
      } else if (event.key === "Home") {
        event.preventDefault();
        list[0].focus();
      } else if (event.key === "End") {
        event.preventDefault();
        list[list.length - 1].focus();
      }
    };

    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (menu?.contains(target)) return;
      const current = anchorRef.current;
      const anchorElement =
        current && "current" in current ? current.current : null;
      if (anchorElement?.contains(target)) return;
      // The click itself decides where focus goes; do not steal it back.
      restoreOnClose.current = false;
      onCloseRef.current();
    };

    document.addEventListener("keydown", onKeyDown, true);
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
      document.removeEventListener("pointerdown", onPointerDown, true);
      if (restoreOnClose.current) restoreRef.current?.focus?.();
    };
  }, [open, close]);

  if (!open) return null;

  return createPortal(
    <div
      ref={menuRef}
      role="menu"
      aria-label={label}
      tabIndex={-1}
      className={`menu${className ? ` ${className}` : ""}`}
      style={surfaceStyle(position)}
    >
      <MenuContext.Provider value={{ close }}>{children}</MenuContext.Provider>
    </div>,
    document.body,
  );
}

export interface MenuItemProps {
  children: ReactNode;
  onSelect?: () => void;
  disabled?: boolean;
  icon?: ReactNode;
  shortcut?: string;
  danger?: boolean;
}

export function MenuItem({
  children,
  onSelect,
  disabled = false,
  icon,
  shortcut,
  danger = false,
}: MenuItemProps) {
  const menu = useContext(MenuContext);
  return (
    <button
      type="button"
      role="menuitem"
      tabIndex={-1}
      className={`menu-item${danger ? " is-danger" : ""}`}
      disabled={disabled}
      onClick={() => {
        onSelect?.();
        menu?.close();
      }}
    >
      {icon ? (
        <span className="menu-icon" aria-hidden="true">
          {icon}
        </span>
      ) : null}
      <span className="menu-label">{children}</span>
      {shortcut ? (
        <span className="menu-shortcut" aria-hidden="true">
          {shortcut}
        </span>
      ) : null}
    </button>
  );
}

export function MenuSeparator() {
  return <div role="separator" className="menu-separator" />;
}

export interface DropdownItem {
  id: string;
  label: string;
  onSelect: () => void;
  disabled?: boolean;
  icon?: ReactNode;
  shortcut?: string;
  danger?: boolean;
  separatorBefore?: boolean;
}

export interface DropdownProps {
  /** Accessible name of both the trigger and the menu. */
  label: string;
  trigger: ReactNode;
  items: DropdownItem[];
  placement?: Placement;
  className?: string;
}

/** A button that owns a Menu, for the common "actions" case. */
export function Dropdown({
  label,
  trigger,
  items,
  placement = "bottom-start",
  className = "button button-ghost",
}: DropdownProps) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className={className}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
      >
        {trigger}
      </button>
      <Menu
        open={open}
        anchor={triggerRef}
        onClose={() => setOpen(false)}
        label={label}
        placement={placement}
      >
        {items.map((item) => (
          <MenuFragment key={item.id} item={item} />
        ))}
      </Menu>
    </>
  );
}

function MenuFragment({ item }: { item: DropdownItem }) {
  return (
    <>
      {item.separatorBefore ? <MenuSeparator /> : null}
      <MenuItem
        onSelect={item.onSelect}
        disabled={item.disabled}
        icon={item.icon}
        shortcut={item.shortcut}
        danger={item.danger}
      >
        {item.label}
      </MenuItem>
    </>
  );
}
