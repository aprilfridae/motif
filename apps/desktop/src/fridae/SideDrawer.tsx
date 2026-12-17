/* Ported from Fridae's ui/src/ui/SideDrawer.tsx to React.
   Curved frosted-glass right-edge sliding drawer with pull tab & badge counter. */
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { sideSlidePaths } from "./tab";

const TAB_BASE_W = 16,
  TAB_SIDE_H = 84,
  SLIDE_OPEN_MS = 260,
  SLIDE_CLOSE_MS = 220;
const easeSlide = (u: number) =>
  u >= 1 ? 1 : u <= 0 ? 0 : 1 - Math.pow(1 - u, 2.1);
const prefersReducedMotion = () =>
  typeof matchMedia === "function" &&
  matchMedia("(prefers-reduced-motion: reduce)").matches;

export function SideDrawer({
  open,
  onToggle,
  width = 304,
  badge = 0,
  label = "Inspector",
  children,
}: {
  open: boolean;
  onToggle: (next: boolean) => void;
  width?: number;
  badge?: number;
  label?: string;
  children: ReactNode;
}) {
  const [narrow, setNarrow] = useState(false);
  const live = useRef({ open, narrow, width });
  live.current = { open, narrow, width };

  const asideRef = useRef<HTMLDivElement>(null),
    glassRef = useRef<HTMLDivElement>(null);
  const edgeRef = useRef<SVGSVGElement>(null),
    pathRef = useRef<SVGPathElement>(null);
  const clipRef = useRef<HTMLDivElement>(null),
    panelRef = useRef<HTMLDivElement>(null);
  const tabRef = useRef<HTMLButtonElement>(null),
    chevRef = useRef<SVGSVGElement>(null),
    badgeRef = useRef<HTMLSpanElement>(null);

  const metricsRef = useRef({
    x: open ? width : 0,
    tabW: TAB_BASE_W,
    open,
    panelW: width,
    H: 500,
    boxW: width + 52,
  });
  const boxDimRef = useRef({ w: 0, h: 0 });
  const spring = useRef({
    x: open ? width : 0,
    tw: TAB_BASE_W,
    fromX: open ? width : 0,
    fromTw: TAB_BASE_W,
    toX: open ? width : 0,
    toTw: TAB_BASE_W,
    t0: 0,
    dur: SLIDE_OPEN_MS,
    raf: 0,
    running: false,
    ready: false,
    open,
  });

  const want = () => {
    const aside = asideRef.current,
      host = aside?.parentElement;
    const H = Math.max(
      TAB_SIDE_H,
      aside?.clientHeight || host?.clientHeight || 500,
    );
    const panelW = live.current.narrow
      ? Math.max(256, Math.min(310, Math.round((host?.clientWidth || 900) * 0.44)))
      : live.current.width;
    const isOpen = live.current.open,
      u = badgeRef.current;
    const badgeW =
      !isOpen && u && !u.hidden
        ? Math.max(
            16,
            Math.ceil(
              Math.max(u.offsetWidth, u.scrollWidth) ||
                (u.textContent || "").length * 7 + 6,
            ),
          )
        : 0;
    const tabW = badgeW ? Math.max(24, badgeW + 8) : TAB_BASE_W;
    const boxW = Math.ceil(panelW + Math.max(tabW, TAB_BASE_W, 48) + 4);
    return (metricsRef.current = {
      x: isOpen ? panelW : 0,
      tabW,
      open: isOpen,
      panelW,
      H,
      boxW,
    });
  };

  const draw = (t = metricsRef.current) => {
    const board = asideRef.current;
    if (!board) return;
    const s = spring.current;
    board.style.setProperty("--bd-w", t.panelW + "px");
    const dw = Math.max(0, Math.min(t.panelW, s.x)),
      tw = Math.max(TAB_BASE_W, s.tw);
    const k = t.panelW > 0 ? Math.max(0, Math.min(1, dw / t.panelW)) : 0;
    const boxW = Math.max(t.boxW, Math.ceil(dw + tw + 4));
    const p = sideSlidePaths(dw, t.H, boxW, tw, TAB_SIDE_H),
      cut = `path('${p.fill}')`;
    const dimsChanged =
      boxDimRef.current.w !== boxW || boxDimRef.current.h !== t.H;

    board.style.width = dw.toFixed(2) + "px";
    for (const el of [glassRef.current, clipRef.current]) {
      if (!el) continue;
      if (dimsChanged) el.style.width = boxW + "px";
      el.style.clipPath = cut;
      (el.style as CSSStyleDeclaration & { webkitClipPath?: string }).webkitClipPath =
        cut;
    }
    if (edgeRef.current && pathRef.current) {
      if (dimsChanged) {
        edgeRef.current.setAttribute("width", String(boxW));
        edgeRef.current.setAttribute("height", String(t.H));
        edgeRef.current.setAttribute("viewBox", `0 0 ${boxW} ${t.H}`);
      }
      pathRef.current.setAttribute("d", p.line);
    }
    if (dimsChanged) boxDimRef.current = { w: boxW, h: t.H };

    const panel = panelRef.current;
    if (panel) {
      Object.assign(panel.style, {
        right: "0",
        transform: `translate3d(${Math.max(0, t.panelW - dw).toFixed(2)}px, 0, 0)`,
        opacity: dw <= 0.25 ? "0" : dw >= 12 ? "1" : (dw / 12).toFixed(3),
        pointerEvents: t.open && k > 0.25 ? "auto" : "none",
      });
    }
    const tab = tabRef.current;
    if (tab) {
      const th = Math.min(t.H, TAB_SIDE_H);
      Object.assign(tab.style, {
        right: dw.toFixed(2) + "px",
        top: ((t.H - th) / 2).toFixed(2) + "px",
        width: tw.toFixed(2) + "px",
        height: th + "px",
      });
    }
    if (chevRef.current)
      chevRef.current.style.transform = `rotate(${(k * 180).toFixed(1)}deg)`;
    if (badgeRef.current)
      badgeRef.current.style.opacity = String(Math.max(0, 1 - k * 3));
  };

  const sync = (animate: boolean) => {
    const board = asideRef.current,
      s = spring.current;
    if (!board) return;
    const t = want();
    board.style.setProperty("--bd-w", t.panelW + "px");
    const flipped = t.open !== s.open;
    if (flipped) s.open = t.open;
    if (!animate && s.running && !flipped) {
      s.toX = t.x;
      s.toTw = t.tabW;
      return;
    }
    if (!animate || !s.ready || prefersReducedMotion()) {
      cancelAnimationFrame(s.raf);
      Object.assign(s, {
        running: false,
        x: t.x,
        tw: t.tabW,
        fromX: t.x,
        fromTw: t.tabW,
        toX: t.x,
        toTw: t.tabW,
        ready: true,
      });
      draw(t);
      return;
    }
    const frac = t.panelW > 0 ? Math.abs(t.x - s.x) / t.panelW : 1;
    Object.assign(s, {
      fromX: s.x,
      fromTw: s.tw,
      toX: t.x,
      toTw: t.tabW,
      t0: performance.now(),
      dur: Math.max(
        110,
        Math.round(
          (t.open ? SLIDE_OPEN_MS : SLIDE_CLOSE_MS) * Math.max(0.4, frac),
        ),
      ),
    });
    if (s.running) return;
    s.running = true;
    const step = (now: number) => {
      s.raf = 0;
      const u = Math.max(0, Math.min(1, (now - s.t0) / Math.max(1, s.dur))),
        e = easeSlide(u),
        done = u >= 1;
      s.x = done ? s.toX : s.fromX + (s.toX - s.fromX) * e;
      s.tw = done ? s.toTw : s.fromTw + (s.toTw - s.fromTw) * e;
      draw(metricsRef.current);
      if (!done) s.raf = requestAnimationFrame(step);
      else s.running = false;
    };
    s.raf = requestAnimationFrame(step);
  };

  const showBadge = badge > 0 && !open,
    badgeText = badge > 99 ? "99+" : badge > 0 ? String(badge) : "";

  useLayoutEffect(() => {
    sync(spring.current.ready);
  }, [open, narrow, width, showBadge, badgeText]);

  useEffect(() => {
    const host = asideRef.current?.parentElement;
    if (!host) return;
    const check = () => {
      const w = host.offsetWidth,
        n = w > 0 && w < 860;
      if (n !== live.current.narrow) {
        live.current.narrow = n;
        setNarrow(n);
      } else if (spring.current.ready) {
        sync(false);
      }
    };
    const ro = new ResizeObserver(check);
    ro.observe(host);
    check();
    return () => {
      ro.disconnect();
      cancelAnimationFrame(spring.current.raf);
      spring.current.running = false;
      spring.current.ready = false;
    };
  }, []);

  return (
    <div
      ref={asideRef}
      className={
        "board sd-slide" + (narrow ? " narrow" : "") + (!open ? " shut" : "")
      }
      data-drawer={label}
    >
      <div className="bd-glass" ref={glassRef} aria-hidden="true" />
      <svg className="bd-edge" ref={edgeRef} aria-hidden="true">
        <path ref={pathRef} />
      </svg>
      <button
        type="button"
        className="bd-rail sd-tab"
        ref={tabRef}
        aria-expanded={open}
        aria-label={`Toggle ${label.toLowerCase()}`}
        title={open ? `Hide ${label}` : `Show ${label}`}
        onClick={() => onToggle(!open)}
      >
        <svg
          ref={chevRef}
          width="9"
          height="9"
          viewBox="0 0 9 9"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M5.5 2 3 4.5 5.5 7" />
        </svg>
        <span className="bd-unread" ref={badgeRef} hidden={!showBadge}>
          {badgeText}
        </span>
      </button>
      <div className="bd-clip" ref={clipRef}>
        <div className="bd-panel sd-panel" ref={panelRef}>
          {children}
        </div>
      </div>
    </div>
  );
}
