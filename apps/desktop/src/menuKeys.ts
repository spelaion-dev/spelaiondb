// How a menu is used from the keyboard (docs/ui/components.md, "Menus"): the arrows, Home and End
// go from item to item, Escape and Tab close it and give the focus back to what opened it. Every
// menu of the app shares `moveInMenu`; the explorer's and the ER diagram's share the rest too.

import { useLayoutEffect, useRef, type KeyboardEvent, type MouseEvent, type RefObject } from "react";

/** The items of a menu that the arrows move between: its own, not those of a submenu in it. */
export function menuItems(menu: HTMLElement): HTMLButtonElement[] {
  return [...menu.querySelectorAll<HTMLButtonElement>("button")].filter((item) => !item.disabled && item.closest('[role="menu"]') === menu);
}

/** Up and Down (Home and End) move the focus among a menu's own items; true when the key is one
 *  of them. */
export function moveInMenu(menu: HTMLElement, key: string): boolean {
  if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(key)) return false;
  const items = menuItems(menu);
  const at = items.indexOf(document.activeElement as HTMLButtonElement);
  const next =
    key === "Home" ? 0
    : key === "End" ? items.length - 1
    : key === "ArrowDown" ? (at + 1) % items.length
    : (Math.max(at, 0) + items.length - 1) % items.length;
  items[next]?.focus();
  return true;
}

/**
 * The keys and the focus of a menu that opens over something: its first item takes the focus, and
 * what had it gets it back when the menu is dismissed or used. An item that opens a dialog runs
 * first, so the dialog gives the focus back to the same place when it closes.
 */
export function useMenuKeys(ref: RefObject<HTMLElement | null>, onClose: () => void) {
  const opener = useRef(document.activeElement instanceof HTMLElement ? document.activeElement : null);
  useLayoutEffect(() => {
    if (ref.current) menuItems(ref.current)[0]?.focus({ preventScroll: true });
  }, [ref]);
  const giveBack = () => {
    if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
  };
  return {
    onKeyDown: (e: KeyboardEvent) => {
      if (e.key === "Escape" || e.key === "Tab") {
        onClose();
        giveBack();
      } else if (!ref.current || !moveInMenu(ref.current, e.key)) {
        return;
      }
      e.preventDefault();
      e.stopPropagation();
    },
    onClick: (e: MouseEvent) => {
      const item = (e.target as Element).closest('[role="menuitem"]');
      if (!item || item.hasAttribute("aria-haspopup")) return;
      // Unless the item put it somewhere itself.
      if (ref.current?.contains(document.activeElement)) giveBack();
    },
  };
}
