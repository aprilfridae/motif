/* Ported directly from Fridae's ui/src/chat/tab.tsx.
   Exact Bezier geometry for Fridae's curved frosted-glass side drawer pull tab. */
const K = 0.5523;

function sideTabBump(
  edgeX: number,
  fy0: number,
  fy1: number,
  tw: number,
  fr: number,
  f: number,
  X: (v: number) => number,
  Y: (v: number) => number,
) {
  const fx1 = edgeX + fr * f,
    fx2 = edgeX + (tw - fr) * f,
    fx3 = edgeX + tw * f;
  const cxA = X(edgeX + (fr - fr * K) * f),
    cxB = X(edgeX + (tw - fr + fr * K) * f);
  return (
    `C${X(edgeX)} ${Y(fy0 + fr * K)} ${cxA} ${Y(fy0 + fr)} ${X(fx1)} ${Y(fy0 + fr)}` +
    `H${X(fx2)}C${cxB} ${Y(fy0 + fr)} ${X(fx3)} ${Y(fy0 + 2 * fr - fr * K)} ${X(fx3)} ${Y(fy0 + 2 * fr)}` +
    `V${Y(fy1 - 2 * fr)}C${X(fx3)} ${Y(fy1 - 2 * fr + fr * K)} ${cxB} ${Y(fy1 - fr)} ${X(fx2)} ${Y(fy1 - fr)}` +
    `H${X(fx1)}C${cxA} ${Y(fy1 - fr)} ${X(edgeX)} ${Y(fy1 - fr * K)} ${X(edgeX)} ${Y(fy1)}`
  );
}

export function sideSlidePaths(
  dw: number,
  H: number,
  boxW: number,
  tabW: number,
  tabH: number,
) {
  const th = Math.max(32, Math.min(H, tabH)),
    tw = Math.max(10, tabW);
  const fy0 = (H - th) / 2,
    fy1 = fy0 + th,
    fr = Math.max(2, Math.min(7, tw / 2 - 0.5, th / 4));
  const X = (v: number) => +(boxW - v).toFixed(2),
    Y = (v: number) => +v.toFixed(2);
  const bump = (edgeX: number) => sideTabBump(edgeX, fy0, fy1, tw, fr, 1, X, Y);
  if (dw < 0.5) {
    return {
      fill: `M${X(0)} ${Y(fy0)}${bump(0)}L${X(0)} ${Y(fy0)}Z`,
      line: `M${X(0.5)} ${Y(fy0)}${bump(0.5)}`,
    };
  }
  const edgeLine = Math.max(0.5, dw - 0.5);
  return {
    fill: `M${X(0)} 0H${X(dw)}V${Y(fy0)}${bump(dw)}V${Y(H)}H${X(0)}Z`,
    line: `M${X(edgeLine)} 0V${Y(fy0)}${bump(edgeLine)}V${Y(H)}`,
  };
}
