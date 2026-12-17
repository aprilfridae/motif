import {
  useEffect,
  useRef,
  useState,
  type RefObject,
  type SyntheticEvent,
} from "react";
import {
  ExternalLink,
  Maximize,
  Minimize,
  Pause,
  Play,
  Repeat,
  TriangleAlert,
  Volume1,
  Volume2,
  VolumeX,
  WifiOff,
} from "lucide-react";
import {
  available,
  clock,
  openExternally,
  preview,
  useWorkspace,
  videoUrl,
  type Item,
} from "./store";
import { MotifMetaballLoader } from "./fridae/MotifBrand";

const SPEEDS = [0.5, 1, 1.25, 1.5, 2] as const;

function metaString(item: Item, key: string): string {
  const v = item.metadata?.[key];
  return typeof v === "string" ? v.trim() : "";
}

function metaDuration(item: Item): number {
  const ms = Number(item.metadata?.duration_ms);
  if (!Number.isFinite(ms) || ms <= 0) return 0;
  return ms / 1000;
}

function formatRate(rate: number): string {
  return rate + "×";
}

function clampTime(value: number, max: number): number {
  if (!Number.isFinite(value)) return 0;
  if (max > 0 && Number.isFinite(max)) return Math.max(0, Math.min(value, max));
  return Math.max(0, value);
}

export function VideoPlayer({
  item,
  compact = false,
  videoRef,
  onTimeChange,
  onDurationChange,
}: {
  item: Item;
  compact?: boolean;
  videoRef?: RefObject<HTMLVideoElement | null>;
  onTimeChange?: (time: number) => void;
  onDurationChange?: (duration: number) => void;
}) {
  const { roots, notify } = useWorkspace();
  const localRef = useRef<HTMLVideoElement | null>(null);
  const video = videoRef ?? localRef;
  const rootRef = useRef<HTMLDivElement | null>(null);

  const online = available(item);
  const src = online ? preview(item) || videoUrl(item) : "";

  const [error, setError] = useState(false);
  const [loading, setLoading] = useState(!!src);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [duration, setDuration] = useState(() => metaDuration(item));
  const [buffered, setBuffered] = useState(0);
  const [muted, setMuted] = useState(false);
  const [volume, setVolume] = useState(1);
  const [rate, setRate] = useState(1);
  const [loop, setLoop] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);

  const timeCb = useRef(onTimeChange);
  timeCb.current = onTimeChange;
  const durationCb = useRef(onDurationChange);
  durationCb.current = onDurationChange;

  // Reset player state cleanly whenever the revision or source changes.
  useEffect(() => {
    const fallback = metaDuration(item);
    setError(false);
    setLoading(!!src);
    setPlaying(false);
    setTime(0);
    setDuration(fallback);
    setBuffered(0);
    setMuted(false);
    setVolume(1);
    setRate(1);
    setLoop(false);
    timeCb.current?.(0);
    if (fallback > 0) durationCb.current?.(fallback);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [item.revision_id, src]);

  useEffect(() => {
    const onChange = () =>
      setFullscreen(
        !!rootRef.current &&
          document.fullscreenElement === rootRef.current,
      );
    document.addEventListener("fullscreenchange", onChange);
    return () => document.removeEventListener("fullscreenchange", onChange);
  }, []);

  async function openSystem() {
    const ok = await openExternally(item, roots, src || preview(item));
    if (!ok) notify("Unable to open this file");
  }

  async function togglePlay() {
    const el = video.current;
    if (!el || !online || error) return;
    if (el.paused || el.ended) {
      try {
        await el.play();
      } catch (err) {
        if (
          el.error ||
          (err instanceof DOMException && err.name === "NotSupportedError")
        ) {
          setError(true);
          setLoading(false);
          setPlaying(false);
        }
      }
    } else {
      el.pause();
    }
  }

  function seekTo(value: number) {
    const el = video.current;
    const max =
      Number.isFinite(el?.duration) && (el?.duration ?? 0) > 0
        ? (el?.duration as number)
        : duration;
    const next = clampTime(value, max);
    if (el) {
      try {
        el.currentTime = next;
      } catch {
        // ignore seeking before media is ready
      }
    }
    setTime(next);
    timeCb.current?.(next);
  }

  function seekBy(delta: number) {
    const el = video.current;
    const current = el ? el.currentTime : time;
    seekTo(current + delta);
  }

  function toggleMute() {
    const el = video.current;
    if (!el) return;
    if (el.muted || el.volume === 0) {
      if (el.volume === 0) {
        el.volume = 0.5;
        setVolume(0.5);
      }
      el.muted = false;
      setMuted(false);
    } else {
      el.muted = true;
      setMuted(true);
    }
  }

  function changeVolume(value: number) {
    const el = video.current;
    const next = Math.max(0, Math.min(1, value));
    setVolume(next);
    if (!el) return;
    el.volume = next;
    if (next > 0 && el.muted) {
      el.muted = false;
      setMuted(false);
    }
  }

  function cycleRate() {
    const idx = SPEEDS.findIndex((s) => Math.abs(s - rate) < 0.001);
    const next = SPEEDS[(idx + 1) % SPEEDS.length];
    setRate(next);
    if (video.current) video.current.playbackRate = next;
  }

  function toggleLoop() {
    const next = !loop;
    setLoop(next);
    if (video.current) video.current.loop = next;
  }

  function toggleFullscreen() {
    const root = rootRef.current;
    if (!root) return;
    try {
      if (document.fullscreenElement) {
        void document.exitFullscreen?.().catch(() => {});
      } else {
        const result = root.requestFullscreen?.();
        if (result && typeof result.catch === "function")
          void result.catch(() => {});
      }
    } catch {
      // fullscreen may be unavailable in embedded webviews
    }
  }

  const actions = useRef({ togglePlay, seekBy, toggleMute, toggleFullscreen });
  actions.current = { togglePlay, seekBy, toggleMute, toggleFullscreen };

  useEffect(() => {
    if (compact) return;
    function onKey(e: KeyboardEvent) {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (document.querySelector("dialog[open]")) return;
      if (error || !online) return;
      const target = e.target as HTMLElement | null;
      if (
        target?.closest(
          "input,textarea,select,[contenteditable='true'],[contenteditable='']",
        )
      )
        return;
      const onControl = !!target?.closest(
        "button,a,[role='button'],summary",
      );
      if (e.code === "Space" || e.key === " ") {
        if (onControl) return;
        e.preventDefault();
        if (!e.repeat) void actions.current.togglePlay();
      } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
        e.preventDefault();
        const step = e.shiftKey ? 1 : 5;
        actions.current.seekBy(e.key === "ArrowRight" ? step : -step);
      } else if (e.key.toLowerCase() === "m") {
        if (e.repeat) return;
        actions.current.toggleMute();
      } else if (e.key.toLowerCase() === "f") {
        if (e.repeat) return;
        actions.current.toggleFullscreen();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [compact, error, online]);

  function handleLoadedMetadata(e: SyntheticEvent<HTMLVideoElement>) {
    const el = e.currentTarget;
    const meta = metaDuration(item);
    const d =
      Number.isFinite(el.duration) && el.duration > 0 ? el.duration : meta;
    setDuration(d);
    setLoading(false);
    durationCb.current?.(d);
    if (Number.isFinite(el.playbackRate)) el.playbackRate = rate;
    el.loop = loop;
  }

  function handleTimeUpdate(e: SyntheticEvent<HTMLVideoElement>) {
    const t = e.currentTarget.currentTime;
    setTime(t);
    timeCb.current?.(t);
  }

  function handleProgress(e: SyntheticEvent<HTMLVideoElement>) {
    const el = e.currentTarget;
    const d = el.duration;
    if (!Number.isFinite(d) || d <= 0 || !el.buffered.length) {
      setBuffered(0);
      return;
    }
    let end = 0;
    for (let i = 0; i < el.buffered.length; i++)
      end = Math.max(end, el.buffered.end(i));
    setBuffered(Math.min(1, end / d));
  }

  function handleVideoError() {
    setError(true);
    setLoading(false);
    setPlaying(false);
  }

  const resolution =
    metaString(item, "resolution") ||
    (Number.isFinite(Number(item.metadata?.width)) &&
    Number.isFinite(Number(item.metadata?.height)) &&
    Number(item.metadata?.width) > 0
      ? `${Number(item.metadata?.width)} × ${Number(item.metadata?.height)}`
      : "");
  const badge = [resolution, metaString(item, "video_codec")]
    .filter(Boolean)
    .join(" · ");
  const codecLine =
    [
      metaString(item, "video_codec"),
      metaString(item, "audio_codec"),
      metaString(item, "container"),
    ]
      .filter(Boolean)
      .join(" · ") || item.ext.toUpperCase();

  if (compact) {
    return (
      <div className="vplayer compact" ref={rootRef}>
        {!online ? (
          <div className="vplayer-compact-note">
            <WifiOff />
            <span>
              {item.availability === "missing" ? "File missing" : "Drive offline"}{" "}
              · video unavailable
            </span>
          </div>
        ) : error ? (
          <div className="vplayer-compact-note">
            <TriangleAlert />
            <span>Format not supported by the built-in player</span>
            <button type="button" className="btn" onClick={() => void openSystem()}>
              <ExternalLink />
              Open in system player
            </button>
          </div>
        ) : (
          <video
            key={item.revision_id}
            ref={video}
            src={src}
            controls
            playsInline
            preload="metadata"
            onError={handleVideoError}
            onLoadedMetadata={handleLoadedMetadata}
            onTimeUpdate={handleTimeUpdate}
            onPlay={() => setPlaying(true)}
            onPause={() => setPlaying(false)}
          />
        )}
      </div>
    );
  }

  const canUse = online && !error;

  return (
    <div className="vplayer" ref={rootRef}>
      <div className="vplayer-stage" onDoubleClick={toggleFullscreen}>
        {canUse && (
          <video
            key={item.revision_id}
            ref={video}
            src={src}
            playsInline
            preload="metadata"
            onClick={() => void togglePlay()}
            onDoubleClick={(e) => e.preventDefault()}
            onError={handleVideoError}
            onLoadedMetadata={handleLoadedMetadata}
            onDurationChange={(e) => {
              const d = e.currentTarget.duration;
              if (Number.isFinite(d) && d > 0) {
                setDuration(d);
                durationCb.current?.(d);
              }
            }}
            onTimeUpdate={handleTimeUpdate}
            onProgress={handleProgress}
            onPlay={() => {
              setPlaying(true);
              setLoading(false);
            }}
            onPlaying={() => setLoading(false)}
            onCanPlay={() => setLoading(false)}
            onPause={() => setPlaying(false)}
            onWaiting={() => setLoading(true)}
            onEnded={() => setPlaying(false)}
            onVolumeChange={(e) => {
              const el = e.currentTarget;
              setMuted(el.muted);
              setVolume(el.volume);
            }}
          />
        )}

        {canUse && !playing && !loading && (
          <button
            type="button"
            className="vplayer-bigplay"
            aria-label="Play video"
            onClick={() => void togglePlay()}
          >
            <Play />
          </button>
        )}

        {canUse && badge && <span className="vplayer-badge">{badge}</span>}

        {canUse && loading && (
          <div className="vplayer-loading" aria-label="Loading video">
            <MotifMetaballLoader size={34} active label="Loading video" />
          </div>
        )}

        {!online && (
          <div className="vplayer-overlay">
            <div className="vplayer-notice">
              <WifiOff />
              <h3>
                {item.availability === "missing"
                  ? "File missing · video unavailable"
                  : "Drive offline · video unavailable"}
              </h3>
              <p>Reconnect the drive or enroll its folder to play this video.</p>
            </div>
          </div>
        )}

        {online && error && (
          <div className="vplayer-overlay">
            <div className="vplayer-notice">
              <TriangleAlert />
              <h3>
                This video format/codec isn't supported by the built-in player
              </h3>
              <code className="vplayer-codec">{codecLine}</code>
              <p>Open this file in your system player to watch it.</p>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void openSystem()}
              >
                <ExternalLink />
                Open in system player
              </button>
            </div>
          </div>
        )}
      </div>

      <div className="vplayer-controls">
        <div className="vplayer-seek">
          <div className="vplayer-track">
            <span
              className="vplayer-buffered"
              style={{ width: `${Math.round(buffered * 1000) / 10}%` }}
            />
            <span
              className="vplayer-played"
              style={{
                width: `${duration > 0 ? Math.min(100, Math.max(0, (time / duration) * 100)) : 0}%`,
              }}
            />
          </div>
          <input
            aria-label="Seek video"
            type="range"
            min={0}
            max={duration > 0 ? duration : 0}
            step={0.01}
            value={duration > 0 ? Math.min(time, duration) : 0}
            disabled={!canUse || duration <= 0}
            onChange={(e) => seekTo(Number(e.target.value))}
          />
        </div>

        <div className="vplayer-bar">
          <button
            type="button"
            className="vplayer-btn"
            data-video-play
            aria-label={playing ? "Pause" : "Play"}
            title={playing ? "Pause (Space)" : "Play (Space)"}
            disabled={!canUse}
            onClick={() => void togglePlay()}
          >
            {playing ? <Pause /> : <Play />}
          </button>

          <span className="vplayer-time">
            {clock(time)} / {clock(duration)}
          </span>

          <span className="fill" />

          <div className="vplayer-vol">
            <button
              type="button"
              className="vplayer-btn"
              aria-label={muted || volume === 0 ? "Unmute" : "Mute"}
              title={muted || volume === 0 ? "Unmute (M)" : "Mute (M)"}
              disabled={!canUse}
              onClick={toggleMute}
            >
              {muted || volume === 0 ? (
                <VolumeX />
              ) : volume < 0.5 ? (
                <Volume1 />
              ) : (
                <Volume2 />
              )}
            </button>
            <input
              aria-label="Volume"
              type="range"
              min={0}
              max={1}
              step={0.01}
              value={muted ? 0 : volume}
              disabled={!canUse}
              onChange={(e) => changeVolume(Number(e.target.value))}
            />
          </div>

          <button
            type="button"
            className="vplayer-btn vplayer-speed"
            aria-label={`Playback speed ${formatRate(rate)}`}
            title="Playback speed"
            disabled={!canUse}
            onClick={cycleRate}
          >
            {formatRate(rate)}
          </button>

          <button
            type="button"
            className={"vplayer-btn" + (loop ? " on" : "")}
            aria-label={loop ? "Loop on" : "Loop off"}
            aria-pressed={loop}
            title="Loop"
            disabled={!canUse}
            onClick={toggleLoop}
          >
            <Repeat />
          </button>

          <button
            type="button"
            className="vplayer-btn"
            aria-label={fullscreen ? "Exit fullscreen" : "Fullscreen"}
            title={fullscreen ? "Exit fullscreen (F)" : "Fullscreen (F)"}
            onClick={toggleFullscreen}
          >
            {fullscreen ? <Minimize /> : <Maximize />}
          </button>
        </div>
      </div>
    </div>
  );
}
