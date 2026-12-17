/* Ported from Fridae's ui/src/ui/MorphPane.tsx to React.
   Smooth grid-rows accordion (Grow) and height-morphing pane (MorphPane). */
import { useRef, useState, type ReactNode, type TransitionEvent } from "react";

export function Grow({
  open,
  cls = "",
  children,
}: {
  open: boolean;
  cls?: string;
  children?: ReactNode;
}) {
  const kept = useRef<ReactNode>(null);
  const [, redo] = useState(0);
  if (open) kept.current = children;
  const shut = (e: TransitionEvent<HTMLDivElement>) => {
    if (e.target === e.currentTarget && !open && kept.current) {
      kept.current = null;
      redo((n) => n + 1);
    }
  };
  return (
    <div
      className={"wg-grow" + (cls ? " " + cls : "") + (open ? " open" : "")}
      onTransitionEnd={shut}
    >
      <div className="wg-grow-in">{open ? children : kept.current}</div>
    </div>
  );
}
