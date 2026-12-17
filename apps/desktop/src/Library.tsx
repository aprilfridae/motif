import { useLayoutEffect, useRef, useState, useEffect } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  ArrowDownWideNarrow,
  LayoutGrid,
  List,
  FileText,
  Film,
  Layers,
  AudioLines,
  FileMusic,
  Play,
  Box,
  FolderPlus,
} from "lucide-react";
import { AudioTools, Player, Wave } from "./Audio";
import {
  matches,
  useWorkspace,
  available,
  preview,
  isAudio,
  isPdf,
  isVideo,
  videoUrl,
  size,
  clock,
  type Item,
} from "./store";
import { Media } from "./Panels";
import { SlideTabs } from "./fridae/SlideTabs";
import { Grow } from "./fridae/MorphPane";
import { MotifLogo, MotifMetaballLoader } from "./fridae/MotifBrand";

export function Preview({
  item,
  wire = false,
}: {
  item: Item;
  wire?: boolean;
}) {
  const src = preview(item),
    [broken, set] = useState("");
  const [videoBroken, setVideoBroken] = useState(false);
  const ext = item.ext.toLowerCase().replace(/^\./, "");
  const model = ["glb", "gltf", "blend"].includes(ext) || item.kind === "3d";
  const video = isVideo(item);
  const pdf = isPdf(item);
  const Icon =
    ext === "flp"
      ? FileMusic
      : model
        ? Box
        : isAudio(item)
          ? AudioLines
          : video
            ? Film
            : ["image", "design"].includes(item.kind)
              ? Layers
              : FileText;
  useEffect(() => {
    set("");
    setVideoBroken(false);
  }, [item.revision_id]);
  const meta = item.metadata ?? {};
  const videoSrc = video ? preview(item) || videoUrl(item) : "";
  const durationMs = Number(meta.duration_ms);
  const pageCount = Number(meta.page_count);
  const stamp = video
    ? Number.isFinite(durationMs) && durationMs > 0
      ? clock(durationMs / 1000)
      : ext.toUpperCase() || "MP4"
    : pdf
      ? Number.isFinite(pageCount) && pageCount > 0
        ? `${pageCount}p`
        : "PDF"
      : item.audio
        ? clock(item.audio.duration_ms / 1000)
        : model
          ? "3D · " + ext.toUpperCase()
          : ext.toUpperCase();
  return (
    <div className="img">
      {video ? (
        videoSrc && available(item) && !videoBroken ? (
          <>
            <video
              className="thumb-video"
              muted
              preload="metadata"
              playsInline
              src={videoSrc + "#t=0.5"}
              onError={() => setVideoBroken(true)}
              onLoadedMetadata={(e) => {
                try {
                  e.currentTarget.currentTime = 0.5;
                } catch {
                  // ignore seek errors on very short clips
                }
              }}
            />
            <span className="play-stamp" aria-hidden="true">
              <Play />
            </span>
          </>
        ) : (
          <Film className="art" />
        )
      ) : pdf ? (
        <div className="doc-card-thumb" aria-hidden="true">
          <div className="doc-card-sheet">
            <span className="doc-card-label">PDF</span>
            <i />
            <i />
            <i />
            <i />
          </div>
        </div>
      ) : item.audio ? (
        <Wave peaks={item.audio.peaks_64} />
      ) : src && src !== broken && !wire && !isAudio(item) ? (
        <img src={src} alt="" onError={() => set(src)} />
      ) : model ? (
        <svg
          width="135"
          height="120"
          viewBox="-70 -65 140 130"
          fill="none"
          stroke="#a2a2a8"
          strokeWidth=".8"
        >
          {Array.from({ length: 17 }, (_, i) => (
            <ellipse
              key={i}
              rx="53"
              ry="22"
              transform={"rotate(" + (i * 8 - 65) + ") skewX(22)"}
            />
          ))}
        </svg>
      ) : (
        <Icon className="art" />
      )}
      <span className="stamp">{stamp}</span>
      {!available(item) && (
        <small className="offline">
          {item.availability === "missing" ? "Missing" : "Offline"}
        </small>
      )}
    </div>
  );
}

export function Library() {
  const w = useWorkspace();
  const {
    panel,
    results,
    selection,
    select,
    item,
    list,
    filters,
    search,
    query,
  } = w;
  const audio = panel === "Audio",
    library = panel === "Library",
    grid = library && w.grid;
  const [width, resize] = useState(850);
  const [playing, requestPlay] = useState("");
  const [showPathInput, setShowPathInput] = useState(false);
  const [manualPath, setManualPath] = useState("");
  const items = results.items
    .map(w.withStatus)
    .filter((i) => matches(i, filters));
  if (
    item &&
    selection &&
    !items.some((i) => i.revision_id === selection) &&
    !filters.similar &&
    !w.loading &&
    w.resultKey
  )
    items.unshift(item);
  if (library && !filters.similar && (!query || w.sort !== "Modified"))
    items.sort((a, b) =>
      w.sort === "Name"
        ? a.display_name.localeCompare(b.display_name)
        : w.sort === "Size"
          ? b.size_bytes - a.size_bytes
          : b.mtime_ns - a.mtime_ns,
    );
  const cols = grid ? Math.max(1, Math.floor((width + 15) / 270)) : 1;
  const rows = Math.ceil(items.length / cols),
    height = grid ? 232 : 53;
  const virtual = useVirtualizer({
    count: rows,
    getScrollElement: () => list.current,
    estimateSize: () => height,
    overscan: 4,
  });
  const visible = virtual.getVirtualItems();
  const last = visible.at(-1)?.index ?? -1;
  useLayoutEffect(() => {
    const observer = new ResizeObserver(([e]) => resize(e.contentRect.width));
    if (list.current) {
      resize(list.current.clientWidth);
      observer.observe(list.current);
    }
    return () => observer.disconnect();
  }, [list]);
  useLayoutEffect(() => {
    virtual.measure();
  }, [height, cols, virtual]);
  useLayoutEffect(() => {
    if (
      !list.current ||
      w.pending.current === null ||
      !w.resultKey ||
      width !== list.current.clientWidth
    )
      return;
    list.current.scrollTop = w.pending.current;
    w.pending.current = null;
  }, [results, width, w.resultKey, panel]);
  useEffect(() => {
    if (last >= rows - 3 && results.next_cursor) void w.more();
  }, [last, rows, results.next_cursor]);
  useEffect(() => {
    if (playing && playing === selection) {
      document.querySelector<HTMLButtonElement>("[data-play]")?.click();
      requestPlay("");
    }
  }, [playing, selection]);
  useEffect(() => {
    function key(e: KeyboardEvent) {
      if (
        e.altKey ||
        e.ctrlKey ||
        e.metaKey ||
        e.defaultPrevented ||
        document.querySelector("dialog[open]") ||
        (e.target as Element)?.closest(
          "input,textarea,select,button:not([data-result])",
        )
      )
        return;
      if (e.code === "Space" && item && isAudio(item)) {
        e.preventDefault();
        if (!e.repeat)
          document.querySelector<HTMLButtonElement>("[data-play]")?.click();
      }
      if (e.code === "Space" && item && isVideo(item)) {
        e.preventDefault();
        if (!e.repeat)
          document
            .querySelector<HTMLButtonElement>("[data-video-play]")
            ?.click();
      }
      if (!["ArrowDown", "ArrowUp"].includes(e.key) || !items.length) return;
      e.preventDefault();
      const index = Math.max(
        0,
        Math.min(
          items.length - 1,
          items.findIndex((i) => i.revision_id === selection) +
            (e.key === "ArrowDown" ? cols : -cols),
        ),
      );
      select(items[index].revision_id);
      virtual.scrollToIndex(Math.floor(index / cols), { align: "auto" });
      requestAnimationFrame(() =>
        list.current
          ?.querySelector<HTMLButtonElement>("[aria-pressed=true]")
          ?.focus({ preventScroll: true }),
      );
    }
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });

  function result(i: Item) {
    const id = i.revision_id,
      chosen = id === selection;
    const caption = i.audio
      ? [
          i.ext.toUpperCase(),
          i.audio.sample_rate / 1000 + " kHz",
          i.audio.bpm && i.audio.bpm + " BPM",
        ]
          .filter(Boolean)
          .join(" · ")
      : i.kind + " · " + size(i);
    return (
      <button
        data-result
        data-testid={"item-" + id}
        key={id}
        aria-pressed={chosen}
        className={
          (grid ? "tile" : audio ? "track" : "track simple") +
          (chosen ? " sel" : "")
        }
        draggable={available(i)}
        onDragStart={(e) => {
          if (!available(i)) return e.preventDefault();
          e.dataTransfer.setData("text/plain", i.root_label + "/" + i.relpath);
          e.dataTransfer.setData("application/x-motif-revision", id);
        }}
        onClick={() => {
          select(id);
          if (innerWidth < 1120 && !audio) w.open(true);
        }}
        onDoubleClick={() => {
          if (isAudio(i)) requestPlay(id);
          else w.open(true);
        }}
      >
        {grid ? (
          <Preview item={i} />
        ) : audio ? (
          <Play onClick={() => requestPlay(id)} />
        ) : (
          <FileText />
        )}
        <span className="truncate">
          <b>{i.display_name}</b>
          <small>
            {!grid && !available(i)
              ? (i.availability === "missing" ? "Missing" : "Offline") + " · "
              : ""}
            {caption}
            {i.similarity != null
              ? " · " + Math.round(i.similarity * 100) + "%"
              : ""}
          </small>
        </span>
        {!grid && (
          <>
            {i.audio ? (
              <Wave
                peaks={i.audio.peaks_64}
                height={26}
                progress={
                  chosen
                    ? ((w.perRevPlaybackTime[id] || 0) * 1000) /
                      i.audio.duration_ms
                    : 0
                }
              />
            ) : (
              <small className="truncate">{i.relpath}</small>
            )}
            {audio ? (
              <>
                <span>{i.audio?.bpm || "—"}</span>
                <span>{i.audio?.key || "—"}</span>
                <span>{i.audio ? clock(i.audio.duration_ms / 1000) : "—"}</span>
              </>
            ) : (
              <small className="truncate">{i.root_label}</small>
            )}
          </>
        )}
      </button>
    );
  }

  return (
    <>
      {library ? (
        <div className="tools">
          <b>{w.roots.find((r) => r.id === w.scope)?.label || "All files"}</b>
          <small>{results.total.toLocaleString()} files</small>
          <span className="fill" />
          <label className="btn">
            <ArrowDownWideNarrow />
            <select
              aria-label="Sort"
              value={w.sort}
              onChange={(e) => w.update({ sort: e.target.value })}
            >
              {["Modified", "Name", "Size"].map((s) => (
                <option key={s}>{s}</option>
              ))}
            </select>
          </label>
          <SlideTabs
            compact
            label="View mode"
            value={grid ? "grid" : "list"}
            onChange={(v) => w.update({ grid: v === "grid" })}
            items={[
              { id: "grid", label: <LayoutGrid />, say: "Grid", title: "Grid" },
              { id: "list", label: <List />, say: "List", title: "List" },
            ]}
          />
        </div>
      ) : audio ? (
        <AudioTools />
      ) : (
        <Media />
      )}
      {item && isAudio(item) && (
        <Player key={selection + available(item)} item={item} />
      )}
      {filters.similar && (
        <button className="btn" onClick={w.back}>
          Similar tracks · Back to results
        </button>
      )}
      {audio && (
        <div className="track label">
          <span />
          Name<span>Waveform</span>
          <span>BPM</span>
          <span>Key</span>
          <span>Length</span>
        </div>
      )}
      <div className="results fr-arrive" data-testid="results" ref={list}>
        {w.failure ? (
          <button className="btn" onClick={w.reload}>
            {w.failure} · Retry
          </button>
        ) : w.enrolling ? (
          <div className="loading-stage">
            <MotifMetaballLoader
              size={58}
              active
              label={"Indexing " + w.enrolling}
            />
            <span>Indexing {w.enrolling}…</span>
          </div>
        ) : w.status && !w.roots.length ? (
          <div className="onboard">
            <div className="onboard-mark">
              <MotifLogo size={40} />
            </div>
            <h2>Index your local files</h2>
            <p>
              Everything stays on this computer. Pick any local folder to index
              audio, FL Studio projects, 3D models, images, and documents.
            </p>
            <div className="row onboard-actions">
              <button
                className="btn btn-primary"
                onClick={async () => {
                  const handled = await w.pickLocalFolder();
                  if (!handled) setShowPathInput((v) => !v);
                }}
              >
                <FolderPlus />
                Choose folder…
              </button>
            </div>
            <Grow open={showPathInput}>
              <form
                className="row filter onboard-form"
                onSubmit={async (e) => {
                  e.preventDefault();
                  const ok = await w.enrollFolder(manualPath);
                  if (ok) {
                    setManualPath("");
                    setShowPathInput(false);
                  }
                }}
              >
                <input
                  className="fill"
                  aria-label="Local folder path"
                  placeholder="/Users/you/Music or C:\Users\you\Documents\Image-Line"
                  value={manualPath}
                  onChange={(e) => setManualPath(e.target.value)}
                />
                <button className="btn btn-primary" type="submit">
                  Index
                </button>
              </form>
            </Grow>
            {w.suggestions.length > 0 && (
              <div className="onboard-picks">
                <small>Detected on this computer</small>
                <div className="onboard-chips">
                  {w.suggestions.map((s) => (
                    <button
                      key={s.mount_path}
                      className="btn"
                      title={s.mount_path}
                      onClick={() => void w.enrollFolder(s.mount_path, s.label)}
                    >
                      <FolderPlus />
                      {s.label}
                    </button>
                  ))}
                </div>
              </div>
            )}
          </div>
        ) : (
          !items.length &&
          (w.loading ? (
            <div className="loading-stage">
              <MotifMetaballLoader size={52} active label="Searching catalog" />
              <span>Searching catalog…</span>
            </div>
          ) : (
            <div className="empty">
              <span>No matching files</span>
              <button className="btn" onClick={() => search("", {}, "")}>
                Clear search
              </button>
            </div>
          ))
        )}
        <div style={{ height: virtual.getTotalSize(), position: "relative" }}>
          {visible.map((row) => (
            <div
              key={row.key.toString()}
              className="vrow"
              style={{
                transform: "translateY(" + row.start + "px)",
                gridTemplateColumns: "repeat(" + cols + ", minmax(0,1fr))",
              }}
            >
              {items
                .slice(row.index * cols, (row.index + 1) * cols)
                .map(result)}
            </div>
          ))}
        </div>
        {results.next_cursor && (
          <button className="btn" onClick={w.more}>
            Load more
          </button>
        )}
      </div>
    </>
  );
}
