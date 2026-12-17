/* Ported Fridae micro-interaction primitives:
   - FridaePlayButton: clip-path polygon morphing Play <-> Pause (260ms var(--ease))
   - FridaeSendButton: starry radial-dot shimmer send button (.send > .stars)
   - FridaeSwitch: tactile pill switch with scale-on-press knob (.switch) */
import { ArrowUp } from "lucide-react";

export function FridaePlayButton({
  playing,
  disabled,
  label,
  onClick,
  size = "lg",
  dataPlay = false,
}: {
  playing: boolean;
  disabled?: boolean;
  label: string;
  onClick: () => void;
  size?: "sm" | "lg";
  dataPlay?: boolean;
}) {
  return (
    <button
      type="button"
      data-play={dataPlay ? "" : undefined}
      className={
        "run-play" + (playing ? " going" : "") + (size === "lg" ? " lg" : "")
      }
      aria-label={label}
      disabled={disabled}
      onClick={onClick}
    >
      <span className="rp-ico" aria-hidden="true">
        <i />
        <i />
      </span>
    </button>
  );
}

export function FridaeSendButton({
  disabled,
  label = "Search",
}: {
  disabled?: boolean;
  label?: string;
}) {
  return (
    <button
      type="submit"
      aria-label={label}
      className="send fr-send"
      disabled={disabled}
    >
      <span className="stars" aria-hidden="true" />
      <ArrowUp />
    </button>
  );
}

export function FridaeSwitch({
  checked,
  label,
  disabled,
  onChange,
}: {
  checked: boolean;
  label: string;
  disabled?: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      className="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span className="sw-track">
        <span className="knob" />
      </span>
      <span>{label}</span>
    </button>
  );
}
