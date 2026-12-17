import { useEffect, useRef, useState } from "react";
import { SlidersHorizontal, ScanSearch } from "lucide-react";
import { audioUrl, available, clock, useWorkspace, type Item } from "./store";
import { SlideTabs } from "./fridae/SlideTabs";
import { Grow } from "./fridae/MorphPane";
import { FridaePlayButton } from "./fridae/Controls";

export function Wave({
  peaks = [],
  progress = 0,
  height = 60,
}: {
  peaks?: number[];
  progress?: number;
  height?: number;
}) {
  const max = Math.max(1, ...peaks.map(Math.abs));
  return (
    <svg
      aria-hidden="true"
      width="100%"
      height={height}
      viewBox={"0 0 " + (peaks.length || 1) + " 100"}
      preserveAspectRatio="none"
    >
      {peaks.length ? (
        peaks.map((v, i) => {
          const h = Math.max(2, (Math.abs(v) * 96) / max);
          return (
            <rect
              key={i}
              x={i}
              y={(100 - h) / 2}
              width={0.68}
              height={h}
              rx={0.3}
              fill={i < progress * peaks.length ? "#8CB9FF" : "#6b6b72"}
            />
          );
        })
      ) : (
        <path d="M0 50H1" stroke="#515154" strokeWidth={2} />
      )}
    </svg>
  );
}

export function startTime(locator: unknown, lead = 0.75): number | undefined {
  if (typeof locator === "string") {
    try {
      return startTime(JSON.parse(locator), lead);
    } catch {
      return undefined;
    }
  }
  if (!locator || typeof locator !== "object") return;
  const l = locator as Record<string, number>;
  const ms = l.start_ms ?? l.time_ms ?? l.offset_ms ?? l.start_ns / 1e6;
  if (Number.isFinite(+ms)) return Math.max(0, +ms / 1000 - lead);
}

export function AudioTools() {
  const { filters, search, query } = useWorkspace();
  const [show, set] = useState(false);
  return (
    <>
      <div className="tools">
        <SlideTabs
          label="Audio category"
          value={filters.tab || "All audio"}
          onChange={(tab) => search(query, { ...filters, tab })}
          items={["All audio", "Loops", "One-shots", "Recordings"].map(
            (tab) => ({ id: tab, label: tab }),
          )}
        />
        <span className="fill" />
        <button
          className={"btn " + (show || filters.bpm_min || filters.bpm_max || filters.key ? "sel" : "")}
          onClick={() => set(!show)}
        >
          <SlidersHorizontal />
          {[
            filters.bpm_min || filters.bpm_max
              ? [filters.bpm_min || 0, filters.bpm_max || "∞"].join("–") + " BPM"
              : "",
            filters.key || "",
          ]
            .filter(Boolean)
            .join(" · ") || "BPM / Key"}
        </button>
      </div>
      <Grow open={show}>
        <form
          className="row filter"
          key={JSON.stringify(filters)}
          onSubmit={(e) => {
            e.preventDefault();
            const values = Object.fromEntries(new FormData(e.currentTarget));
            search(query, { ...filters, ...values });
            set(false);
          }}
        >
          <input
            aria-label="Minimum BPM"
            name="bpm_min"
            type="number"
            min="1"
            defaultValue={filters.bpm_min}
            placeholder="Min BPM"
          />
          <input
            aria-label="Maximum BPM"
            name="bpm_max"
            type="number"
            min="1"
            defaultValue={filters.bpm_max}
            placeholder="Max BPM"
          />
          <input
            aria-label="Musical key"
            name="key"
            defaultValue={filters.key}
            placeholder="Key"
          />
          <button className="btn btn-primary">Apply</button>
        </form>
      </Grow>
    </>
  );
}

export function Player({ item }: { item: Item }) {
  const { audio, perRevPlaybackTime: times, go, notify } = useWorkspace();
  const id = item.revision_id,
    online = available(item);
  const [time, tick] = useState(times[id] || 0),
    [playing, set] = useState(false);
  const [length, duration] = useState((item.audio?.duration_ms || 0) / 1000);
  const tone = useRef<AudioContext | null>(null);
  function stop() {
    tone.current?.close();
    tone.current = null;
    set(false);
  }
  useEffect(() => {
    const el = audio.current;
    return () => {
      el?.pause();
      tone.current?.close();
    };
  }, [audio]);
  function synth() {
    try {
      const ctx = new AudioContext(),
        osc = ctx.createOscillator(),
        gain = ctx.createGain();
      tone.current = ctx;
      osc.frequency.value = 220;
      gain.gain.value = 0.025;
      osc.connect(gain).connect(ctx.destination);
      osc.onended = stop;
      osc.start();
      osc.stop(ctx.currentTime + 1.5);
      set(true);
    } catch {
      notify("Audio output unavailable");
    }
  }
  async function play() {
    const a = audio.current;
    if (!a) return;
    if (tone.current) return stop();
    if (!online) return synth();
    if (!a.paused) return a.pause();
    try {
      await a.play();
    } catch (e) {
      if (a !== audio.current) return;
      if (
        e instanceof DOMException &&
        ["NotFoundError", "NotReadableError"].includes(e.name)
      ) {
        notify("No output device · synthesized preview");
        synth();
      } else if (!(e instanceof DOMException && e.name === "AbortError"))
        notify("Audio preview unavailable");
    }
  }
  return (
    <div className="wavebox fr-arrive">
      <audio
        ref={audio}
        preload="metadata"
        src={online ? audioUrl(item) : undefined}
        onLoadedMetadata={({ currentTarget: a }) => {
          if (Number.isFinite(a.duration)) duration(a.duration);
          a.currentTime = times[id] || 0;
        }}
        onTimeUpdate={({ currentTarget: a }) => {
          if (a.readyState) tick((times[id] = a.currentTime));
        }}
        onPlay={() => set(true)}
        onPause={() => set(false)}
      />
      <div className="row">
        <FridaePlayButton
          dataPlay
          playing={playing}
          size="lg"
          label={playing ? "Pause" : online ? "Play" : "Synth preview"}
          onClick={play}
        />
        <b className="truncate">{item.display_name}</b>
        <small>
          {online
            ? clock(time) + " / " + clock(length)
            : "Synthetic preview only"}
        </small>
        <span className="fill" />
        <button
          className="fr-icon"
          title="Find similar"
          aria-label="Similar tracks"
          onClick={() => go("Audio", id, id)}
        >
          <ScanSearch />
        </button>
      </div>
      <div className="seek">
        <Wave
          height={85}
          peaks={item.audio?.peaks_200}
          progress={length ? time / length : 0}
        />
        <input
          aria-label="Seek"
          type="range"
          min="0"
          max={length}
          step=".001"
          disabled={!online || !length}
          value={time}
          onChange={(e) => {
            if (audio.current)
              audio.current.currentTime = times[id] = +e.target.value;
            tick(+e.target.value);
          }}
        />
      </div>
      <div className="between">
        {Array.from({ length: 6 }, (_, i) => (
          <small key={i}>{clock((i * length) / 5)}</small>
        ))}
      </div>
    </div>
  );
}
