/* Ported from Fridae's ui/src/ui/slide.ts to React.
   Cubic Hermite timed glide (K = 2.5) with velocity-driven liquid-glass glow (--spd)
   and early-settling height stretch for lists, sidebar nav, audio rows, and command palette. */
import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";

const still = () =>
  typeof matchMedia === "function" &&
  matchMedia("(prefers-reduced-motion: reduce)").matches;

function placeIn(row: HTMLElement, base: Element | null) {
  let t = 0,
    l = 0,
    el: HTMLElement | null = row;
  while (el && el !== base) {
    t += el.offsetTop;
    l += el.offsetLeft;
    el = el.offsetParent as HTMLElement | null;
    if (el && el !== base) {
      t += el.clientTop;
      l += el.clientLeft;
    }
  }
  return el ? { t, l } : { t: row.offsetTop, l: row.offsetLeft };
}

const K = 2.5;
type Glide = { x0: number; x1: number; v0: number; d: number };
function glideAt(g: Glide, t: number): [number, number] {
  if (!(t < g.d)) return [g.x1, 0];
  const u = t > 0 ? t / g.d : 0,
    w = 1 - u,
    D = g.d / 1000,
    e = g.x0 - g.x1,
    k = e * (1 + 2 * u) + D * g.v0 * u;
  return [g.x1 + w * w * k, (w * w * (2 * e + D * g.v0) - 2 * w * k) / D];
}

const span = (gap: number) => 220 + 0.35 * Math.min(Math.abs(gap), 400);
function launch(x: number, v: number, x1: number): Glide {
  const gap = x1 - x,
    s = Math.sign(gap);
  let d = span(gap);
  if (!s) return { x0: x, x1, v0: v, d };
  const toward = v * s,
    kick = (K * Math.abs(gap)) / (d / 1000);
  if (toward < 0) return { x0: x, x1, v0: v, d };
  if (toward > kick) {
    d = Math.max(120, ((K * Math.abs(gap)) / toward) * 1000);
    return { x0: x, x1, v0: (K * gap) / (d / 1000), d };
  }
  return { x0: x, x1, v0: s * kick, d };
}

type Grow = { h0: number; H: number; A: number; d: number };
function growAt(g: Grow, t: number) {
  if (!(t < g.d)) return g.H;
  const v = t > 0 ? t / g.d : 0,
    w = 1 - v;
  return g.H + (g.h0 - g.H) * w * w * (1 + 2 * v) + g.A * 6.75 * v * w * w;
}

function useSlideCore(
  list: RefObject<HTMLElement | null>,
  pill: RefObject<HTMLElement | null>,
  row: string,
) {
  const s = useRef({
    on: false,
    cg: { x0: 0, x1: 0, v0: 0, d: 0 } as Glide,
    ct: 0,
    hg: { h0: 0, H: 0, A: 0, d: 0 } as Grow,
    ht: 0,
    until: 0,
    raf: 0,
    lastO: "",
    lastL: "",
    lastW: "",
    lastT: "",
    lastH: "",
    lastS: "",
  });

  useEffect(() => () => cancelAnimationFrame(s.current.raf), []);

  const writePill = (
    el: HTMLElement,
    at: { t: number; l: number },
    rw: number,
    c: number,
    hh: number,
    cv: number,
  ) => {
    const h = s.current;
    if (h.lastO !== "1") {
      el.style.opacity = "1";
      h.lastO = "1";
    }
    const lf = at.l + "px";
    if (h.lastL !== lf) {
      el.style.left = lf;
      h.lastL = lf;
    }
    const wd = rw + "px";
    if (h.lastW !== wd) {
      el.style.width = wd;
      h.lastW = wd;
    }
    const tr = `translateY(${(c - hh / 2).toFixed(2)}px)`;
    if (h.lastT !== tr) {
      el.style.transform = tr;
      h.lastT = tr;
    }
    const ht = Math.max(10, hh).toFixed(2) + "px";
    if (h.lastH !== ht) {
      el.style.height = ht;
      h.lastH = ht;
    }
    const sp = Math.min(1, Math.abs(cv) / 1600).toFixed(2);
    if (h.lastS !== sp) {
      el.style.setProperty("--spd", sp);
      h.lastS = sp;
    }
  };

  const hidePill = (el: HTMLElement) => {
    const h = s.current;
    if (h.lastO !== "0") {
      el.style.opacity = "0";
      el.style.height = "0px";
      el.style.transform = "none";
    }
    h.lastO = "0";
    h.lastL = h.lastW = h.lastT = h.lastH = h.lastS = "";
    h.on = false;
  };

  const step = (now: number) => {
    const h = s.current;
    h.raf = 0;
    const el = pill.current,
      r = list.current?.querySelector<HTMLElement>(row);
    if (!el) return;
    if (!r || !r.offsetHeight) {
      hidePill(el);
      return;
    }
    const at = placeIn(r, el.offsetParent),
      H = r.offsetHeight,
      C = at.t + H / 2,
      rw = r.offsetWidth;
    if (!h.on || still()) {
      h.cg = { x0: C, x1: C, v0: 0, d: 0 };
      h.hg = { h0: H, H, A: 0, d: 0 };
      h.ct = h.ht = now;
      h.on = true;
    } else {
      const [c, cv] = glideAt(h.cg, now - h.ct),
        hh = growAt(h.hg, now - h.ht);
      if (Math.abs(C - h.cg.x1) > 0.5) {
        h.cg = launch(c, cv, C);
        h.ct = now;
        const A = Math.max(
          0,
          Math.min(0.3 * Math.abs(C - c), 2.5 * H, 120) - Math.max(0, hh - H),
        );
        h.hg = { h0: hh, H, A, d: h.cg.d * 0.62 };
        h.ht = now;
      } else {
        h.cg.x1 = C;
      }
      if (Math.abs(H - h.hg.H) > 0.5) {
        h.hg = { h0: hh, H, A: 0, d: 220 };
        h.ht = now;
      } else {
        h.hg.H = H;
      }
    }
    const [c, cv] = glideAt(h.cg, now - h.ct),
      hh = growAt(h.hg, now - h.ht);
    const moving = now - h.ct < h.cg.d || now - h.ht < h.hg.d;
    writePill(el, at, rw, c, hh, cv);
    if (moving || now < h.until) h.raf = requestAnimationFrame(step);
  };

  const syncNow = (r: HTMLElement | null) => {
    const h = s.current,
      el = pill.current;
    if (!el) return;
    if (!r || !r.offsetHeight) {
      if (h.raf) {
        cancelAnimationFrame(h.raf);
        h.raf = 0;
      }
      h.until = 0;
      hidePill(el);
      return;
    }
    const at = placeIn(r, el.offsetParent),
      H = r.offsetHeight,
      C = at.t + H / 2,
      rw = r.offsetWidth;
    const now = performance.now();
    const moving = h.on && (now - h.ct < h.cg.d || now - h.ht < h.hg.d);
    if (moving) {
      const lf = at.l + "px";
      if (h.lastL !== lf) {
        el.style.left = lf;
        h.lastL = lf;
      }
      const wd = rw + "px";
      if (h.lastW !== wd) {
        el.style.width = wd;
        h.lastW = wd;
      }
      return;
    }
    if (h.raf) {
      cancelAnimationFrame(h.raf);
      h.raf = 0;
    }
    h.until = 0;
    h.cg = { x0: C, x1: C, v0: 0, d: 0 };
    h.hg = { h0: H, H, A: 0, d: 0 };
    h.ct = h.ht = now;
    h.on = true;
    writePill(el, at, rw, C, H, 0);
  };

  const slide = (fresh: boolean) => {
    const h = s.current;
    if (fresh) {
      h.on = false;
      h.until = 0;
    } else {
      h.until = performance.now() + 450;
    }
    if (!h.raf) h.raf = requestAnimationFrame(step);
  };

  return { slide, syncNow };
}

export function useNavSlide(
  list: RefObject<HTMLElement | null>,
  pill: RefObject<HTMLElement | null>,
  row: string,
  activeKey?: string | null,
  freshKey?: unknown,
) {
  const { slide, syncNow } = useSlideCore(list, pill, row);
  const prev = useRef({
    key: null as string | null,
    top: 0,
    h: 0,
    w: 0,
    fresh: freshKey,
  });

  useEffect(() => {
    const el = list.current;
    if (!el) return;
    let lastW = el.clientWidth,
      lastH = el.scrollHeight,
      rafId = 0;
    const applyResize = (force: boolean) => {
      const cur = list.current;
      if (!cur) return;
      const cw = cur.clientWidth,
        ch = cur.scrollHeight;
      if (!force && cw === lastW && ch === lastH) return;
      lastW = cw;
      lastH = ch;
      const activeRow = cur.querySelector<HTMLElement>(row);
      if (activeRow) {
        prev.current.top = placeIn(
          activeRow,
          pill.current ? pill.current.offsetParent : cur,
        ).t;
        prev.current.h = activeRow.offsetHeight;
        prev.current.w = activeRow.offsetWidth;
      }
      syncNow(activeRow);
    };
    const snap = () => {
      cancelAnimationFrame(rafId);
      rafId = requestAnimationFrame(() => {
        rafId = 0;
        applyResize(true);
      });
    };
    const ro =
      typeof ResizeObserver === "function"
        ? new ResizeObserver(() => applyResize(false))
        : null;
    ro?.observe(el);
    window.addEventListener("resize", snap, { passive: true });
    return () => {
      cancelAnimationFrame(rafId);
      ro?.disconnect();
      window.removeEventListener("resize", snap);
    };
  }, [list, pill, row]);

  useLayoutEffect(() => {
    const el = list.current;
    if (!el) return;
    const activeRow = el.querySelector<HTMLElement>(row);
    const p = prev.current,
      freshChanged = p.fresh !== freshKey;
    if (!activeRow) {
      if (p.key !== null || freshChanged) slide(true);
      prev.current = { key: null, top: 0, h: 0, w: 0, fresh: freshKey };
      return;
    }
    const key = activeKey ?? activeRow.dataset.k ?? "__on__";
    const top = placeIn(
      activeRow,
      pill.current ? pill.current.offsetParent : el,
    ).t;
    const h = activeRow.offsetHeight,
      w = activeRow.offsetWidth;
    if (freshChanged || p.key === null) slide(true);
    else if (key !== p.key) slide(false);
    else if (
      Math.abs(w - p.w) > 0.5 &&
      Math.abs(top - p.top) <= 0.5 &&
      Math.abs(h - p.h) <= 0.5
    )
      slide(true);
    else if (Math.abs(top - p.top) > 0.5 || Math.abs(h - p.h) > 0.5)
      slide(false);
    prev.current = { key, top, h, w, fresh: freshKey };
  });

  return slide;
}
