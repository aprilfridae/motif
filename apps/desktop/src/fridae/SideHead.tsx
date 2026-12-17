/* Ported 1:1 from Fridae's ui/src/sidebar/SideHead.tsx to React.
   Motif logo and name centered between Back and Forward navigation buttons,
   over Fridae's subtle seeded twinkling night-sky accent gradient. */
import { MotifLogo, MotifMetaballLoader } from "./MotifBrand";

function field(seed: number, n: number, big: number) {
  let s = seed;
  const r = () => (s = (s * 16807) % 2147483647) / 2147483647;
  const out: string[] = [];
  for (let i = 0; i < n; i++) {
    const x = Math.round(r() * 480),
      y = Math.round(Math.pow(r(), 1.2) * 44),
      a = (0.35 + r() * 0.65).toFixed(2);
    out.push(
      `${x}px ${y}px 0 ${i < big ? "0.5px" : "0"} color-mix(in srgb, var(--sky-star) ${Math.round(+a * 100)}%, transparent)`,
    );
  }
  return out.join(",");
}

const LAYERS = [field(7, 34, 3), field(101, 28, 2), field(4099, 12, 4)];

function Sky() {
  return (
    <div className="sky" aria-hidden="true">
      {LAYERS.map((shadow, i) => (
        <i key={i} className={"sky-s sky-s" + i} style={{ boxShadow: shadow }} />
      ))}
    </div>
  );
}

const Arrow = (d: string) => (
  <svg
    width="15"
    height="15"
    viewBox="0 0 16 16"
    fill="none"
    stroke="currentColor"
    strokeWidth="1.5"
    strokeLinecap="round"
    strokeLinejoin="round"
    aria-hidden="true"
  >
    <path d={d} />
  </svg>
);

export function SideHead({
  canBack,
  canForward,
  onBack,
  onForward,
  busy = false,
  paused = false,
  onBrandClick,
}: {
  canBack: boolean;
  canForward: boolean;
  onBack: () => void;
  onForward: () => void;
  busy?: boolean;
  paused?: boolean;
  onBrandClick?: () => void;
}) {
  return (
    <div className="side-head-wrap">
      <div className="side-top">
        <Sky />
        <button
          type="button"
          className="fr-icon sh-btn"
          aria-label="Back"
          title="Back (Alt+←)"
          disabled={!canBack}
          onClick={onBack}
        >
          {Arrow("M13 8H3.5M7.5 4 3.5 8l4 4")}
        </button>
        <button
          type="button"
          className="brand"
          onClick={onBrandClick}
          title="Motif Library"
        >
          {busy ? (
            <MotifMetaballLoader
              size={22}
              active
              paused={paused}
              label="Motif indexing"
            />
          ) : (
            <MotifLogo size={21} />
          )}
          <span>motif</span>
        </button>
        <button
          type="button"
          className="fr-icon sh-btn"
          aria-label="Forward"
          title="Forward (Alt+→)"
          disabled={!canForward}
          onClick={onForward}
        >
          {Arrow("M3 8h9.5M8.5 4l4 4-4 4")}
        </button>
      </div>
    </div>
  );
}
