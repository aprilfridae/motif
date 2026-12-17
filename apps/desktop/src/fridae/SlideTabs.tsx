/* Ported from Fridae's ui/src/ui/SlideTabs.tsx & Segmented.tsx to React.
   Reusable sliding-highlight segmented tabs (.wg-tabs / .wg-tab / .wg-tab-hi). */
import {
  useEffect,
  useLayoutEffect,
  useRef,
  type KeyboardEvent,
  type ReactNode,
} from "react";

export type SlideTabItem<T extends string = string> = {
  id: T;
  label: ReactNode;
  text?: string;
  count?: number;
  dot?: boolean;
  title?: string;
  say?: string;
};

export function SlideTabs<T extends string = string>({
  items,
  value,
  onChange,
  label,
  compact = false,
  cls = "",
}: {
  items: SlideTabItem<T>[];
  value: T | null;
  onChange: (id: T) => void;
  label?: string;
  compact?: boolean;
  cls?: string;
}) {
  const list = useRef<HTMLDivElement>(null),
    hi = useRef<HTMLSpanElement>(null);
  const placed = useRef(false),
    prevVal = useRef<T | null>(value),
    trRaf = useRef(0);

  useEffect(() => () => cancelAnimationFrame(trRaf.current), []);

  const place = (slide: boolean, scrollTab = false) => {
    const l = list.current,
      h = hi.current;
    if (!l || !h) return;
    const on = l.querySelector<HTMLElement>(".wg-tab.on");
    if (!on) {
      h.style.opacity = "0";
      h.style.width = "0px";
      return;
    }
    const tw = on.offsetWidth + "px",
      tx = `translateX(${on.offsetLeft}px)`;
    if (h.style.width !== tw || h.style.transform !== tx) {
      if (!slide) {
        h.style.transition = "none";
        cancelAnimationFrame(trRaf.current);
        trRaf.current = requestAnimationFrame(() => {
          trRaf.current = 0;
          if (hi.current) hi.current.style.transition = "";
        });
      } else if (trRaf.current) {
        cancelAnimationFrame(trRaf.current);
        trRaf.current = 0;
        h.style.transition = "";
      }
      h.style.opacity = "";
      h.style.width = tw;
      h.style.transform = tx;
    }
    placed.current = true;
    if (scrollTab && l.scrollWidth > l.clientWidth + 1) {
      const left = on.offsetLeft,
        right = left + on.offsetWidth;
      if (left < l.scrollLeft) l.scrollLeft = left;
      else if (right > l.scrollLeft + l.clientWidth)
        l.scrollLeft = right - l.clientWidth;
    }
  };

  useLayoutEffect(() => {
    const changed = prevVal.current !== value;
    prevVal.current = value;
    place(placed.current, changed);
  });

  const sig = items
    .map(
      (c) =>
        `${c.id}:${typeof c.label === "string" ? c.label : c.text || ""}:${c.count || 0}`,
    )
    .join("|");

  useEffect(() => {
    if (typeof ResizeObserver !== "function" || !list.current) return;
    let w = list.current.clientWidth;
    const ro = new ResizeObserver(() => {
      const now = list.current ? list.current.clientWidth : w;
      place(now === w);
      w = now;
    });
    ro.observe(list.current);
    list.current.querySelectorAll(".wg-tab").forEach((t) => ro.observe(t));
    return () => ro.disconnect();
  }, [sig]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const step =
      e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (!step || !items.length) return;
    e.preventDefault();
    const i = items.findIndex((c) => c.id === value);
    onChange(items[((i < 0 ? 0 : i) + step + items.length) % items.length].id);
    requestAnimationFrame(() =>
      list.current?.querySelector<HTMLElement>(".wg-tab.on")?.focus(),
    );
  };

  const hasSel = value !== null && items.some((c) => c.id === value);
  return (
    <div
      className={
        "wg-tabs" + (compact ? " compact" : "") + (cls ? " " + cls : "")
      }
      role="group"
      aria-label={label}
      ref={list}
      onKeyDown={onKeyDown}
    >
      <span className="wg-tab-hi" ref={hi} aria-hidden="true" />
      {items.map((c, idx) => {
        const on = c.id === value,
          reserve = typeof c.label === "string" ? c.label : c.text;
        return (
          <button
            type="button"
            key={c.id}
            className={"wg-tab" + (on ? " on sel" : "")}
            aria-label={c.say}
            aria-pressed={on}
            tabIndex={on || (!hasSel && idx === 0) ? 0 : -1}
            onClick={() => onChange(c.id)}
            title={c.title}
          >
            {c.dot && <span className="wg-dot" aria-hidden="true" />}
            <span className="wg-tab-name" data-t={reserve}>
              <span>{c.label}</span>
            </span>
            {c.count ? <small className="wg-tab-count">{c.count}</small> : null}
          </button>
        );
      })}
    </div>
  );
}
