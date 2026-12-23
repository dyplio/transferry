import { type KeyboardEvent, type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

export type MenuItem =
  { label: string; shortcut?: string; danger?: boolean; disabled?: boolean; onSelect: () => void } | "separator";

interface Props {
  x: number;
  y: number;
  items: MenuItem[];
  onClose: () => void;
  /** The button that opened the menu: pressing it again toggles the menu instead of reopening it. */
  anchor?: RefObject<HTMLElement | null>;
}

const EDGE = 8;

/** A right-click menu at the pointer, kept inside the window. */
export function ContextMenu({ x, y, items, onClose, anchor }: Props) {
  const ref = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState({ left: x, top: y });

  useLayoutEffect(() => {
    const menu = ref.current;
    if (!menu) return;
    const { width, height } = menu.getBoundingClientRect();
    setPosition({
      left: Math.max(EDGE, Math.min(x, window.innerWidth - width - EDGE)),
      top: Math.max(EDGE, Math.min(y, window.innerHeight - height - EDGE)),
    });
    // The menu itself takes the focus, so no item looks chosen before the pointer or an arrow key gets there.
    menu.focus();
  }, [x, y]);

  useEffect(() => {
    const close = (event: Event) => {
      const inside = (element: HTMLElement | null | undefined) =>
        event.target instanceof Node && element?.contains(event.target);
      if (!inside(ref.current) && !inside(anchor?.current)) onClose();
    };
    window.addEventListener("pointerdown", close, true);
    window.addEventListener("blur", onClose);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("pointerdown", close, true);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose, anchor]);

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
      return;
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const buttons = [...(ref.current?.querySelectorAll<HTMLButtonElement>("[role=menuitem]:not(:disabled)") ?? [])];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const step = event.key === "ArrowDown" ? 1 : -1;
    // Nothing focused yet: ↓ starts at the first item, ↑ at the last.
    const next = index < 0 ? (step > 0 ? 0 : buttons.length - 1) : (index + step + buttons.length) % buttons.length;
    buttons[next]?.focus();
  }

  // In the body, because a frosted panel (backdrop-filter) would otherwise become the menu's frame: the menu would
  // be placed relative to the panel and covered by its neighbours.
  return createPortal(
    <div
      ref={ref}
      role="menu"
      tabIndex={-1}
      onKeyDown={onKeyDown}
      onContextMenu={(event) => event.preventDefault()}
      className="card fixed z-40 outline-none flex min-w-[200px] flex-col rounded-(--radius-group) p-1 text-[13px]"
      style={position}
    >
      {items.map((item, index) =>
        item === "separator" ? (
          // biome-ignore lint/suspicious/noArrayIndexKey: separators have nothing else to tell them apart.
          <hr key={`separator-${index}`} className="mx-2 my-1 h-px border-0 bg-(--line)" />
        ) : (
          <button
            key={item.label}
            type="button"
            role="menuitem"
            disabled={item.disabled}
            // The pointer moves the focus, so only one item is ever highlighted, as in native menus.
            onPointerMove={(event) => event.currentTarget.focus()}
            onClick={() => {
              onClose();
              item.onSelect();
            }}
            className={`flex h-7 items-center justify-between gap-6 rounded-md px-2.5 text-left outline-none enabled:focus:bg-(--selection) enabled:focus:text-(--on-selection) disabled:text-(--faint) ${
              item.danger ? "text-(--danger)" : ""
            }`}
          >
            <span>{item.label}</span>
            {item.shortcut && <span className="text-xs opacity-60">{item.shortcut}</span>}
          </button>
        ),
      )}
    </div>,
    document.body,
  );
}
