/* Motif Brand Emblem (user-provided custom SVG) + Brand.ai-inspired liquid
   metaball / cellular morphing loader for indexing & loading states. */
import { useId } from "react";

const MOTIF_PATH =
  "m532.27 13c78.07-1.91 143.61 79.23 114.43 155.45-8 20.87-20.87 39.8-38.5 53.72-9.22 7.29-22 11.51-29.58 20.53-12.21 14.49-9.08 42.08 6.78 52.56 28.98 19.13 67.05 7.15 88.43-17.97 15.57-18.3 12.78-38.92 16.74-61.07 2.59-14.6 9.08-28.75 17.08-41.11 47.66-73.68 165.62-69.15 202.94 12.39 33.68 73.57-15.8 162.85-98.39 167.66-51.79 3.02-84.7-40.34-133.28 2.65-25.25 22.35-18.9 51.99-27.47 81.43-13.86 47.54-60.27 80.65-109.07 81.56-50.88 0.92-97.09-31.17-113.2-79.6-11.16-33.51-0.57-60.36-32.66-84.7-46.86-35.56-76.84 5.04-126.01 3.93-80.71-1.85-135.21-89.68-103.43-163.2 36.81-85.24 150.72-95.83 203.76-19.93 9.83 14.07 16.2 30.64 18.96 47.55 3.16 19.13 1.74 36.7 14.5 52.76 20.47 25.82 60.87 39.8 88.8 17.76 14.57-11.5 15.23-35.93 4.3-50.13-5.47-7.09-14.78-10.94-22.21-15.61-13.75-8.57-26.25-19.98-35.42-33.36-51.53-75.22 1.11-181.08 92.5-183.27zm397.37 359.44c103.49-16.03 177.34 102.38 111.43 186.29-28.5 36.27-76.53 53.18-121.42 42.19-20.5-5.04-37.87-20.95-59.39-21.15-31.75-0.32-71.58 25.88-70.19 60.78 0.69 17.03 17.94 29.93 34.63 27.85 12.98-1.63 24.37-14.52 36.32-19.62 33.94-14.43 73.26-12.04 105.2 6.21 66.51 37.95 78.75 135.4 21.95 187.65-55.46 51.02-149.5 35.76-184.09-31.86-7.09-13.89-10.93-29.18-12.55-44.61-1.03-9.86 0.57-21.9-4.05-30.98-6.94-13.67-27.58-19.53-40.45-12.36-29.73 16.57-39.63 52.76-31.26 84.48 7.83 29.8 31.46 37.43 51.24 57.22 14.98 14.98 26.42 33.08 32.37 53.58 27.48 94.67-68.89 175.44-158.09 138.97-64.32-26.28-90.83-110.69-53.56-169.29 22.18-34.85 59.54-44.41 59.02-92.44-0.62-61.33-51.7-62.5-76.61-108.33-38.04-69.9 6.69-160.83 85.87-172.02 18.33-2.59 37.95-0.2 55.37 5.89 10.96 3.84 20.5 10.51 31.23 14.69 21.64 8.37 47.69 0.6 65.29-13.27 27.56-21.72 20.27-46.23 31.43-75.42 14.55-38.06 49.62-68.13 90.31-74.45zm-807.32 2.34c51.08-3.73 97.57 27.87 116.67 74.45 10.43 25.42 6.89 53.32 29.98 72.43 18.03 14.92 43 23.57 66.26 17.45 9.05-2.39 17.11-8.37 25.62-12.13 14.95-6.63 31.23-10.79 47.66-11.04 82.22-1.14 141.36 85.75 109.38 161.97-21.61 51.47-79.43 55.74-80.23 115.39-0.65 49.34 33.46 54.49 57.12 88.29 40.85 58.33 19.75 143.06-45.07 173.44-95.52 44.78-195.8-50.54-158.67-148.3 6.6-17.4 17.45-33.43 31.66-45.53 19.9-16.94 39.26-26.65 46.43-53.84 7.78-29.49-1.08-63.37-28.21-79.29-14.52-8.51-36.53-2.39-43.19 13.95-4.33 10.59-0.68 22.95-2.08 34.05-1.79 13.98-6.03 27.14-11.87 39.92-29.67 64.86-116.7 85.67-173.9 44.76-69.61-49.8-61.13-148.74 7.54-194.29 30.41-20.19 70.98-22.01 104.55-9.68 12.5 4.61 24.57 17.34 38.01 18.11 17.99 1.02 33.54-14.64 32.74-32.26-1.48-33.85-38.44-59.39-70.38-59.47-20.96-0.03-35.99 13.89-55.06 19.9-40.55 12.81-85.67 3.53-116.7-26.08-73.46-70.01-29.64-194.8 71.74-202.2z";

export function MotifLogo({
  size = 22,
  className = "",
}: {
  size?: number;
  className?: string;
}) {
  return (
    <svg
      className={"motif-logo " + className}
      width={size}
      height={size}
      viewBox="0 0 1080 1080"
      fill="none"
      aria-hidden="true"
    >
      <path fillRule="evenodd" fill="currentColor" d={MOTIF_PATH} />
    </svg>
  );
}

/**
 * Liquid metaball / cellular tri-lobe cluster inspired by the Brand.ai living OS
 * emblem study (Pinterest pin 569353577913600227) and Motif's 3-fold organic logo.
 * Three petal triads orbit around open negative space, stretching crisp concave
 * liquid necks via an SVG gooey threshold filter as satellites bridge and detach.
 */
export function MotifMetaballLoader({
  size = 56,
  active = true,
  paused = false,
  className = "",
  label = "Indexing",
}: {
  size?: number;
  active?: boolean;
  paused?: boolean;
  className?: string;
  label?: string;
}) {
  const uid = useId().replace(/:/g, "");
  const filterId = `motif-goo-${uid}`;
  const state = paused ? "paused" : active ? "active" : "idle";
  return (
    <span
      className={`mb-loader mb-${state} ${className}`}
      style={{ width: size, height: size }}
      role="img"
      aria-label={label}
    >
      <svg
        width={size}
        height={size}
        viewBox="0 0 120 120"
        fill="none"
        overflow="visible"
      >
        <defs>
          <filter
            id={filterId}
            x="-30%"
            y="-30%"
            width="160%"
            height="160%"
            colorInterpolationFilters="sRGB"
          >
            <feGaussianBlur in="SourceGraphic" stdDeviation="2.55" result="blur" />
            <feColorMatrix
              in="blur"
              mode="matrix"
              values="1 0 0 0 0  0 1 0 0 0  0 0 1 0 0  0 0 0 26 -11.5"
              result="goo"
            />
            <feComposite in="SourceGraphic" in2="goo" operator="atop" />
          </filter>
        </defs>
        <g className="mb-cluster" filter={`url(#${filterId})`}>
          {/* Lobe 1 (top, 0 deg) */}
          <g className="mb-lobe mb-lobe-1">
            <circle className="mb-node mb-inner" cx="60" cy="42" r="6.2" />
            <circle className="mb-node mb-outer" cx="60" cy="18" r="8.8" />
            <circle className="mb-node mb-wing-l" cx="43.5" cy="29.5" r="6.3" />
            <circle className="mb-node mb-wing-r" cx="76.5" cy="29.5" r="6.3" />
          </g>
          {/* Lobe 2 (bottom-right, 120 deg) */}
          <g className="mb-lobe mb-lobe-2" transform="rotate(120 60 60)">
            <circle className="mb-node mb-inner" cx="60" cy="42" r="6.2" />
            <circle className="mb-node mb-outer" cx="60" cy="18" r="8.8" />
            <circle className="mb-node mb-wing-l" cx="43.5" cy="29.5" r="6.3" />
            <circle className="mb-node mb-wing-r" cx="76.5" cy="29.5" r="6.3" />
          </g>
          {/* Lobe 3 (bottom-left, 240 deg) */}
          <g className="mb-lobe mb-lobe-3" transform="rotate(240 60 60)">
            <circle className="mb-node mb-inner" cx="60" cy="42" r="6.2" />
            <circle className="mb-node mb-outer" cx="60" cy="18" r="8.8" />
            <circle className="mb-node mb-wing-l" cx="43.5" cy="29.5" r="6.3" />
            <circle className="mb-node mb-wing-r" cx="76.5" cy="29.5" r="6.3" />
          </g>
        </g>
      </svg>
    </span>
  );
}
