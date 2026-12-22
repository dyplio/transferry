import type { KeyboardEvent, PointerEvent } from "react";

interface Props {
  /** `vertical` sits between side-by-side panes and is dragged sideways. */
  orientation: "vertical" | "horizontal";
  label: string;
  value: number;
  min: number;
  max: number;
  /** How much `value` changes per pixel dragged right or down, read when a drag starts. */
  perPixel: () => number;
  /** Change per arrow key press. */
  step: number;
  /** `by` tells a drag from a key press, for a caller that snaps between sizes. */
  onChange: (value: number, by: "drag" | "key") => void;
  /** On double-click, back to the default size. */
  onReset?: () => void;
  /** `none` for a handle that draws its own line around the controls on top of it; `line` for a thin divider. */
  look?: "handle" | "line" | "none";
  className?: string;
}

/** A drag handle that resizes the panes next to it, also usable with the arrow keys. */
export function Splitter({
  orientation,
  label,
  value,
  min,
  max,
  perPixel,
  step,
  onChange,
  onReset,
  look = "handle",
  className = "",
}: Props) {
  const vertical = orientation === "vertical";
  const clamp = (next: number) => Math.min(max, Math.max(min, next));

  function onPointerDown(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0) return;
    event.preventDefault();
    const handle = event.currentTarget;
    handle.setPointerCapture(event.pointerId);
    const start = vertical ? event.clientX : event.clientY;
    const startValue = value;
    const factor = perPixel();
    document.body.style.cursor = vertical ? "col-resize" : "row-resize";

    const move = (moveEvent: globalThis.PointerEvent) => {
      const position = vertical ? moveEvent.clientX : moveEvent.clientY;
      onChange(clamp(startValue + (position - start) * factor), "drag");
    };
    const stop = () => {
      document.body.style.cursor = "";
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", stop);
      handle.removeEventListener("pointercancel", stop);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", stop);
    handle.addEventListener("pointercancel", stop);
  }

  function onKeyDown(event: KeyboardEvent) {
    const [decrease, increase] = vertical ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
    const next =
      event.key === decrease
        ? value - step
        : event.key === increase
          ? value + step
          : event.key === "Home"
            ? min
            : event.key === "End"
              ? max
              : null;
    if (next === null) return;
    event.preventDefault();
    onChange(clamp(next), "key");
  }

  return (
    // biome-ignore lint/a11y/useSemanticElements: an <hr> cannot be focused and dragged; a focusable separator is the ARIA pattern for this.
    <div
      role="separator"
      aria-label={label}
      aria-orientation={orientation}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={Math.round(value)}
      tabIndex={0}
      onPointerDown={onPointerDown}
      onKeyDown={onKeyDown}
      onDoubleClick={onReset}
      className={`group flex shrink-0 touch-none items-center justify-center outline-none ${
        vertical ? "cursor-col-resize" : "cursor-row-resize"
      } ${className}`}
    >
      {look === "handle" && (
        <span
          aria-hidden="true"
          className={`rounded-full bg-(--faint)/50 transition-colors group-hover:bg-(--accent)/60 group-focus-visible:bg-(--accent) group-active:bg-(--accent) ${
            vertical ? "h-10 w-1" : "h-1 w-10"
          }`}
        />
      )}
      {look === "line" && (
        <span
          aria-hidden="true"
          className="h-3.5 w-px bg-(--line) transition-colors group-hover:bg-(--accent)/60 group-focus-visible:bg-(--accent) group-active:bg-(--accent)"
        />
      )}
    </div>
  );
}
