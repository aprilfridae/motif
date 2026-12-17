/* Spotlight + Live Audition Split (Option B — signed off by user)
   Built with Fridae's frosted liquid-glass shell, gliding `.slide-hi` selection
   pill, real Motif 6-petal SVG mark, grouped results, kind filter tabs, and a
   live right-hand audition + provenance preview pane. */
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import {
  AudioLines,
  Box,
  Database,
  File,
  FileMusic,
  FileText,
  Film,
  FolderPlus,
  Layers,
  LayoutGrid,
  Pause,
  Play,
  RefreshCw,
  Search,
  Settings,
  SlidersHorizontal,
  Waypoints,
} from "lucide-react";
import {
  api,
  audioUrl,
  available,
  enc,
  isAudio,
  size,
  useWorkspace,
  type Detail,
  type Edge,
  type Item,
} from "./store";
import { useNavSlide } from "./fridae/slide";
import { MotifLogo, MotifMetaballLoader } from "./fridae/MotifBrand";

const fold = (s: string) =>
  (s || "")
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase();

const MARK_STOP = new Set([
  "oh",
  "the",
  "and",
  "for",
  "that",
  "this",
  "with",
  "from",
  "where",
  "when",
  "went",
  "song",
  "songs",
  "track",
  "beat",
  "music",
  "file",
  "about",
  "like",
  "in",
  "a",
  "i",
]);

function matchSpans(text: string, query: string): [number, number][] {
  const clean = query.trim().replace(/"/g, "");
  if (!clean) return [];
  const lower = text
    .split("")
    .map((c) => fold(c).charAt(0) || c)
    .join("");
  const allTerms = fold(clean)
    .split(/\s+/)
    .filter((t) => t.length >= 2);
  const meaningful = allTerms.filter((t) => !MARK_STOP.has(t));
  const terms = meaningful.length ? meaningful : allTerms;
  const out: [number, number][] = [];
  for (const t of terms) {
    for (
      let at = lower.indexOf(t);
      at >= 0 && out.length < 30;
      at = lower.indexOf(t, at + t.length)
    ) {
      out.push([at, at + t.length]);
    }
  }
  out.sort((a, b) => a[0] - b[0]);
  const merged: [number, number][] = [];
  for (const m of out) {
    const prev = merged[merged.length - 1];
    if (prev && m[0] <= prev[1]) prev[1] = Math.max(prev[1], m[1]);
    else merged.push([...m]);
  }
  return merged;
}

function Marked({ text, q }: { text: string; q: string }) {
  const spans = matchSpans(text, q);
  if (!spans.length) return <>{text}</>;
  const out: ReactNode[] = [];
  let at = 0;
  spans.forEach(([a, b], idx) => {
    if (a > at) out.push(text.slice(at, a));
    out.push(<mark key={idx}>{text.slice(a, b)}</mark>);
    at = b;
  });
  if (at < text.length) out.push(text.slice(at));
  return <>{out}</>;
}

const pad2 = (n: number) => String(Math.max(0, Math.floor(n))).padStart(2, "0");

function formatClock(sec: number): string {
  if (!Number.isFinite(sec) || sec < 0) return "00:00";
  return `${pad2(Math.floor(sec / 60))}:${pad2(Math.floor(sec % 60))}`;
}

function formatElapsed(sec: number, longTrack: boolean): string {
  const s = Number.isFinite(sec) && sec > 0 ? sec : 0;
  return longTrack ? formatClock(s) : `${s.toFixed(2)} s`;
}

function formatDuration(sec: number): string {
  if (!Number.isFinite(sec) || sec <= 0) return "—";
  if (sec >= 60) return formatClock(sec);
  return `${sec.toFixed(2)} s`;
}

function folderOf(item: Item): string {
  const parts = item.relpath.replace(/\\/g, "/").split("/");
  parts.pop();
  const dir = parts.join(" / ");
  if (dir && item.root_label) return `${item.root_label} / ${dir}`;
  return dir || item.root_label || "";
}

function splitName(name: string): [string, string] {
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return [name, ""];
  return [name.slice(0, dot), name.slice(dot)];
}

function formatWhy(item: Item, linkCount: number): string {
  const parts: string[] = [];
  for (const raw of item.why || []) {
    if (raw.startsWith("acoustic:")) {
      const clean = raw.slice(9);
      parts.push(clean.charAt(0).toUpperCase() + clean.slice(1));
    } else if (raw.startsWith("exact:")) parts.push(`Exact match “${raw.slice(6)}”`);
    else if (raw.startsWith("phrase:")) parts.push(`Phrase “${raw.slice(7)}”`);
    else if (raw.startsWith("lyrics:")) parts.push(`Lyric match “${raw.slice(7)}”`);
    else if (raw.startsWith("metadata:")) parts.push(`Tag match “${raw.slice(9)}”`);
    else if (raw.startsWith("intent:")) parts.push(`Matched ${raw.slice(7)} intent`);
    else if (raw.startsWith("match:")) parts.push(`Matched “${raw.slice(6)}”`);
    else if (raw.startsWith("name:")) parts.push(`Filename “${raw.slice(5)}”`);
    else if (raw === "fuzzy") parts.push("Close filename match");
    else if (raw) parts.push(raw);
  }
  const uniq = Array.from(new Set(parts)).slice(0, 4);
  if (linkCount > 0) {
    uniq.push(`Linked to ${linkCount} ${linkCount === 1 ? "file" : "files"}`);
  }
  if (!uniq.length) {
    if (item.audio?.acoustic_tags?.length) {
      return `Sound character · ${item.audio.acoustic_tags.slice(0, 4).join(", ")}`;
    }
    return item.online
      ? `Indexed from ${item.root_label || "local folder"}`
      : `Offline drive · cached metadata from ${item.root_label || "archive"}`;
  }
  return uniq.join(" · ");
}

function resamplePeaks(item: Item, count = 110): number[] {
  const src = item.audio?.peaks_200?.length
    ? item.audio.peaks_200
    : item.audio?.peaks_64?.length
      ? item.audio.peaks_64
      : null;
  if (src && src.length > 0) {
    return Array.from({ length: count }, (_, i) => {
      const idx = Math.min(src.length - 1, Math.floor((i / count) * src.length));
      return Math.max(0.06, Math.min(1, src[idx] || 0.08));
    });
  }
  // Subtle deterministic fallback contour for formats without decoded WAV peaks yet
  let seed = 0;
  for (let i = 0; i < item.display_name.length; i++) {
    seed = (seed * 31 + item.display_name.charCodeAt(i)) % 997;
  }
  return Array.from({ length: count }, (_, i) => {
    const t = i / count;
    const env = Math.sin(t * Math.PI) * 0.65 + 0.35;
    const wave = 0.25 + 0.65 * Math.abs(Math.sin(seed + i * 0.47) * Math.cos(i * 0.13));
    return Math.max(0.08, Math.min(0.95, env * wave));
  });
}

function kindMeta(i: Item) {
  const ext = i.ext.toLowerCase().replace(/^\./, "");
  if (ext === "flp" || i.kind === "project")
    return { Icon: FileMusic, group: "FL Projects" as const };
  if (isAudio(i)) return { Icon: AudioLines, group: "Audio" as const };
  if (["glb", "gltf", "blend", "obj", "fbx"].includes(ext) || i.kind === "3d")
    return { Icon: Box, group: "3D" as const };
  if (["lrc", "srt", "vtt", "md", "txt"].includes(ext) || i.kind === "document")
    return { Icon: FileText, group: "Lyrics & Docs" as const };
  if (i.kind === "video") return { Icon: Film, group: "Files" as const };
  if (["image", "design"].includes(i.kind))
    return { Icon: Layers, group: "Files" as const };
  return { Icon: File, group: "Files" as const };
}

type GroupKind =
  | "Audio"
  | "FL Projects"
  | "Lyrics & Docs"
  | "3D"
  | "Files"
  | "Actions";

const FILTERS: { id: "all" | GroupKind; label: string }[] = [
  { id: "all", label: "All" },
  { id: "Audio", label: "Audio" },
  { id: "FL Projects", label: "FL Projects" },
  { id: "Lyrics & Docs", label: "Lyrics" },
  { id: "3D", label: "3D" },
  { id: "Actions", label: "Actions" },
];

type SpotlightRow = {
  key: string;
  group: GroupKind;
  title: string;
  sub: string;
  tag: string;
  excerpt?: string;
  Icon: typeof Search;
  item?: Item;
  run: () => void;
};

function startMsFromLocator(loc: unknown): number | null {
  if (!loc || typeof loc !== "object") return null;
  const v = (loc as Record<string, unknown>).start_ms;
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

const canAudition = (item?: Item): item is Item =>
  !!item && !!item.preview_url && isAudio(item) && available(item);

export function Launcher({ close }: { close: () => void }) {
  const modal = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const hiRef = useRef<HTMLSpanElement>(null);
  const waveRef = useRef<SVGSVGElement>(null);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const detailCache = useRef<Map<string, Detail>>(new Map());

  const w = useWorkspace();
  const { go, scope, epoch } = w;
  const [q, type] = useState("");
  const [items, setItems] = useState<Item[]>([]);
  const [active, focus] = useState(0);
  const [filterIdx, setFilterIdx] = useState(0);
  const [showFilters, setShowFilters] = useState(false);
  const [busy, setBusy] = useState(true);
  const [error, fail] = useState("");
  const [editing, setEditing] = useState(true);

  // Live audio transport state inside Spotlight
  const [playingId, setPlayingId] = useState("");
  const [currentTime, setCurrentTime] = useState(0);
  const [audioDuration, setAudioDuration] = useState(0);

  // Live detail (links & lyric segments) for the focused item
  const [detail, setDetail] = useState<Detail | null>(null);

  const stopAudio = useCallback(() => {
    const el = audioRef.current;
    if (el) {
      el.pause();
      el.currentTime = 0;
    }
    setPlayingId("");
    setCurrentTime(0);
  }, []);

  useEffect(() => {
    const el = modal.current!;
    const previous = document.activeElement as HTMLElement | null;
    el.showModal();
    requestAnimationFrame(() => inputRef.current?.focus());
    return () => {
      audioRef.current?.pause();
      audioRef.current = null;
      el.close();
      previous?.focus();
    };
  }, []);

  useEffect(() => {
    const c = new AbortController();
    setBusy(true);
    const t = setTimeout(
      () =>
        api<{ items: Item[] }>(
          "search?q=" + enc(q) + "&root=" + enc(scope) + "&limit=24",
          undefined,
          c.signal,
        )
          .then((r) => {
            if (!c.signal.aborted) {
              setItems(r.items);
              focus(0);
              fail("");
              setBusy(false);
            }
          })
          .catch((e) => {
            if (!c.signal.aborted) {
              fail(e.message);
              setBusy(false);
            }
          }),
      70,
    );
    return () => {
      c.abort();
      clearTimeout(t);
    };
  }, [q, scope, epoch]);

  const activeFilter = FILTERS[filterIdx]?.id ?? "all";

  const groups = useMemo(() => {
    const ql = fold(q).trim();
    const actions: SpotlightRow[] = [
      {
        key: "act:add-folder",
        group: "Actions",
        title: "Add local folder",
        sub: "Index songs, projects, or creative folders on this computer",
        tag: "ACTION",
        Icon: FolderPlus,
        run: async () => {
          close();
          const handled = await w.pickLocalFolder();
          if (!handled) go("Indexing");
        },
      },
      {
        key: "act:rescan",
        group: "Actions",
        title: "Rescan indexed folders",
        sub: "Pick up new songs, lyrics, and moved files",
        tag: "ACTION",
        Icon: RefreshCw,
        run: () => {
          void w.post("roots/scan", {});
          close();
        },
      },
      {
        key: "act:library",
        group: "Actions",
        title: "Library",
        sub: "Browse all local files",
        tag: "PANEL",
        Icon: LayoutGrid,
        run: () => {
          go("Library");
          close();
        },
      },
      {
        key: "act:links",
        group: "Actions",
        title: "Links & Provenance",
        sub: "Inspect FL Studio and 3D file relationships",
        tag: "PANEL",
        Icon: Waypoints,
        run: () => {
          go("Links");
          close();
        },
      },
      {
        key: "act:storage",
        group: "Actions",
        title: "Storage & Indexing",
        sub: "Manage drives, scan progress, and indexing",
        tag: "PANEL",
        Icon: Database,
        run: () => {
          go("Indexing");
          close();
        },
      },
      {
        key: "act:about",
        group: "Actions",
        title: "Updates & Live UI Sync",
        sub: "Check for updates or configure sync host",
        tag: "SETTINGS",
        Icon: Settings,
        run: () => {
          w.setSettingsSection("about");
          go("Extensions");
          close();
        },
      },
    ];

    const matchedActions = ql
      ? actions.filter((a) => {
          const hay = fold(a.title + " " + a.sub);
          return ql.split(/\s+/).every((tok) => hay.includes(tok));
        })
      : activeFilter === "Actions"
        ? actions
        : actions.slice(0, 2);

    const byGroup = new Map<GroupKind, SpotlightRow[]>();
    for (const item of items) {
      const { Icon, group } = kindMeta(item);
      if (activeFilter !== "all" && activeFilter !== group) continue;
      const durSec = item.audio?.duration_ms
        ? item.audio.duration_ms / 1000
        : 0;
      const bpmMeta =
        item.audio?.bpm ??
        (typeof item.metadata?.bpm === "number" ? item.metadata.bpm : undefined);
      const tag = durSec
        ? formatDuration(durSec)
        : group === "FL Projects" && bpmMeta
          ? `${Math.round(bpmMeta)} BPM`
          : item.ext.replace(/^\./, "").toUpperCase() || size(item);

      const row: SpotlightRow = {
        key: item.revision_id,
        group,
        title: item.display_name,
        sub: item.matched_excerpt || folderOf(item) || item.relpath,
        tag,
        excerpt: item.matched_excerpt,
        Icon,
        item,
        run: () => {
          go(isAudio(item) ? "Audio" : "Library", item.revision_id);
          close();
        },
      };
      const arr = byGroup.get(group) ?? [];
      arr.push(row);
      byGroup.set(group, arr);
    }

    const order: GroupKind[] = [
      "Audio",
      "FL Projects",
      "Lyrics & Docs",
      "3D",
      "Files",
    ];
    const out: { name: string; kind: GroupKind; rows: SpotlightRow[] }[] = [];
    for (const kind of order) {
      const rows = byGroup.get(kind);
      if (rows?.length) {
        out.push({
          name: ql || activeFilter !== "all" ? kind : `Recent · ${kind}`,
          kind,
          rows,
        });
      }
    }
    if (
      matchedActions.length &&
      (activeFilter === "all" || activeFilter === "Actions")
    ) {
      out.push({ name: "Actions", kind: "Actions", rows: matchedActions });
    }
    return out;
  }, [items, q, activeFilter, w, go, close]);

  const flat = useMemo(() => groups.flatMap((g) => g.rows), [groups]);
  const selIdx = Math.min(active, Math.max(0, flat.length - 1));
  const activeRow = flat[selIdx];
  const activeItem = activeRow?.item;

  // Reset audio transport when selection changes
  useEffect(() => {
    stopAudio();
    const durSec = activeItem?.audio?.duration_ms
      ? activeItem.audio.duration_ms / 1000
      : 0;
    setAudioDuration(durSec);
    setCurrentTime(0);
  }, [activeRow?.key, activeItem?.audio?.duration_ms, stopAudio]);

  // Fetch & cache item detail (links + lyric segments) for the right-hand preview pane
  useEffect(() => {
    if (!activeItem) {
      setDetail(null);
      return;
    }
    const id = activeItem.revision_id;
    const cached = detailCache.current.get(id);
    if (cached) {
      setDetail(cached);
      return;
    }
    setDetail(null);
    const c = new AbortController();
    api<Detail>("item/" + enc(id), undefined, c.signal)
      .then((d) => {
        if (!c.signal.aborted) {
          detailCache.current.set(id, d);
          setDetail(d);
        }
      })
      .catch(() => {
        // Keep preview showing search item metadata even if detail fails
      });
    return () => c.abort();
  }, [activeItem?.revision_id]);

  // Ensure audio element has listeners
  const ensureAudio = useCallback(() => {
    if (!audioRef.current) {
      const a = new Audio();
      a.preload = "metadata";
      a.addEventListener("timeupdate", () => setCurrentTime(a.currentTime));
      a.addEventListener("loadedmetadata", () => {
        if (Number.isFinite(a.duration) && a.duration > 0) {
          setAudioDuration(a.duration);
        }
      });
      a.addEventListener("ended", () => {
        setPlayingId("");
        setCurrentTime(0);
      });
      audioRef.current = a;
    }
    return audioRef.current;
  }, []);

  const toggleAudition = useCallback(
    (item?: Item, seekSec?: number) => {
      if (!canAudition(item)) return;
      const a = ensureAudio();
      const targetSrc = audioUrl(item);
      if (playingId === item.revision_id && seekSec === undefined) {
        a.pause();
        setPlayingId("");
        return;
      }
      if (!a.src.endsWith(targetSrc)) {
        a.src = targetSrc;
      }
      if (seekSec !== undefined) {
        a.currentTime = Math.max(0, seekSec);
        setCurrentTime(seekSec);
      }
      a.play().catch(() => setPlayingId(""));
      setPlayingId(item.revision_id);
    },
    [ensureAudio, playingId],
  );

  const seekAudio = useCallback(
    (sec: number) => {
      if (!canAudition(activeItem)) return;
      const dur = audioDuration || (activeItem.audio?.duration_ms ?? 0) / 1000;
      const clamped = Math.max(0, dur ? Math.min(dur, sec) : sec);
      const a = ensureAudio();
      const targetSrc = audioUrl(activeItem);
      if (!a.src.endsWith(targetSrc)) {
        a.src = targetSrc;
      }
      a.currentTime = clamped;
      setCurrentTime(clamped);
    },
    [activeItem, audioDuration, ensureAudio],
  );

  const handleWavePointer = useCallback(
    (e: ReactPointerEvent<SVGSVGElement>) => {
      const svg = waveRef.current;
      if (!svg || !activeItem) return;
      const dur = audioDuration || (activeItem.audio?.duration_ms ?? 0) / 1000;
      if (!dur) return;
      const box = svg.getBoundingClientRect();
      const ratio = Math.max(0, Math.min(1, (e.clientX - box.left) / box.width));
      seekAudio(ratio * dur);
    },
    [activeItem, audioDuration, seekAudio],
  );

  const cycleFilter = useCallback((delta: number) => {
    setFilterIdx((prev) => {
      const next = (prev + delta + FILTERS.length) % FILTERS.length;
      if (next !== 0) setShowFilters(true);
      return next;
    });
    focus(0);
    setEditing(false);
    inputRef.current?.focus();
  }, []);

  useNavSlide(
    listRef,
    hiRef,
    ".pal-row.on",
    activeRow?.key ?? null,
    q + "|" + activeFilter + "|" + flat.length,
  );

  useEffect(() => {
    modal.current
      ?.querySelector(".pal-row.on")
      ?.scrollIntoView({ block: "nearest" });
  }, [selIdx, flat.length]);

  const isSelectedAudio = !!activeItem && isAudio(activeItem);
  const canPlayActive = canAudition(activeItem);
  const isPlaying = !!activeItem && playingId === activeItem.revision_id;
  const totalDurSec =
    audioDuration ||
    (activeItem?.audio?.duration_ms ? activeItem.audio.duration_ms / 1000 : 0);
  const progressRatio =
    totalDurSec > 0 ? Math.max(0, Math.min(1, currentTime / totalDurSec)) : 0;

  const waveBars = useMemo(
    () => (activeItem && isAudio(activeItem) ? resamplePeaks(activeItem, 110) : []),
    [activeItem],
  );

  const lyricSegments = useMemo(
    () =>
      (detail?.segments || []).filter(
        (s) => s.kind === "lyrics" || s.kind === "lyric" || s.kind === "text",
      ),
    [detail],
  );

  const linkedEdges: Edge[] = useMemo(() => {
    if (!detail) return [];
    return [...(detail.incoming || []), ...(detail.outgoing || [])].slice(0, 6);
  }, [detail]);

  const firstCueSec = useMemo(() => {
    for (const seg of lyricSegments) {
      const ms = startMsFromLocator(seg.locator);
      if (ms !== null) return ms / 1000;
    }
    return null;
  }, [lyricSegments]);

  let flatCursor = -1;

  return (
    <dialog
      aria-label="Quick search"
      className="pal boxed pal-split-dialog"
      ref={modal}
      onCancel={close}
      onClick={(e) => {
        if (e.target === modal.current) close();
      }}
      onKeyDown={(e) => {
        const mod = e.metaKey || e.ctrlKey;
        if (e.key === "ArrowDown" || (e.key === "n" && e.ctrlKey)) {
          e.preventDefault();
          setEditing(false);
          if (flat.length) focus((selIdx + 1) % flat.length);
        } else if (e.key === "ArrowUp" || (e.key === "p" && e.ctrlKey)) {
          e.preventDefault();
          setEditing(false);
          if (flat.length) focus((selIdx - 1 + flat.length) % flat.length);
        } else if (e.key === "Tab") {
          e.preventDefault();
          cycleFilter(e.shiftKey ? -1 : 1);
        } else if (
          (e.key === "ArrowRight" || e.key === "ArrowLeft") &&
          canPlayActive &&
          (!editing || e.target !== inputRef.current)
        ) {
          e.preventDefault();
          const step = totalDurSec >= 60 ? 5 : 0.5;
          seekAudio(currentTime + (e.key === "ArrowRight" ? step : -step));
        } else if (mod && e.key === "Enter" && activeItem && available(activeItem)) {
          e.preventDefault();
          void w.post("reveal", { revision_id: activeItem.revision_id });
          close();
        } else if (e.key === "Enter" && activeRow) {
          if (
            e.target instanceof HTMLButtonElement &&
            e.target.closest(".pal-preview")
          ) {
            return;
          }
          e.preventDefault();
          activeRow.run();
        } else if (
          e.key === " " &&
          canPlayActive &&
          (e.shiftKey || !editing || e.target !== inputRef.current || !q.length)
        ) {
          e.preventDefault();
          if (!e.repeat) toggleAudition(activeItem);
        }
      }}
    >
      {/* Header: Search input + Filter toggle + Real Motif Logo */}
      <div className="pal-in pal-b-head">
        <span className="pal-search-ico">
          {busy ? (
            <MotifMetaballLoader size={20} active label="Searching" />
          ) : (
            <Search size={19} />
          )}
        </span>
        <input
          ref={inputRef}
          className="fill"
          aria-label="Quick search"
          placeholder="Search your library…"
          value={q}
          onClick={() => setEditing(true)}
          onChange={(e) => {
            setEditing(true);
            type(e.target.value);
            focus(0);
          }}
        />
        <button
          type="button"
          className={"pal-filter-btn" + (showFilters || filterIdx > 0 ? " on" : "")}
          aria-label="Filter by kind"
          aria-expanded={showFilters}
          title="Filter by kind (Tab)"
          onClick={() => {
            setShowFilters((s) => !s);
            inputRef.current?.focus();
          }}
        >
          <SlidersHorizontal size={16} />
        </button>
        <div className="pal-brand" aria-label="Motif">
          <MotifLogo size={18} />
          <span>motif</span>
        </div>
      </div>

      {/* Collapsible kind filter strip */}
      {(showFilters || filterIdx > 0) && (
        <div className="pal-filterbar" role="tablist" aria-label="Filter by kind">
          {FILTERS.map((f, idx) => (
            <button
              key={f.id}
              type="button"
              role="tab"
              aria-selected={idx === filterIdx}
              className={"pal-ftab" + (idx === filterIdx ? " on" : "")}
              onClick={() => {
                setFilterIdx(idx);
                focus(0);
                inputRef.current?.focus();
              }}
            >
              {f.label}
            </button>
          ))}
        </div>
      )}

      {/* Two-pane split: Results Left (56%) + Live Audition & Provenance Right (44%) */}
      <div className="pal-split">
        <div className="pal-list pal-b-list">
          <div className="pal-inner" ref={listRef}>
            <span className="slide-hi" ref={hiRef} aria-hidden="true" />
            {error && <p className="pal-none">{error}</p>}
            {groups.map((g) => (
              <div className="pal-group" key={g.name}>
                <h6>{g.name}</h6>
                {g.rows.map((row) => {
                  const idx = ++flatCursor;
                  const isSelected = idx === selIdx;
                  const Icon = row.Icon;
                  return (
                    <button
                      type="button"
                      key={row.key}
                      data-k={row.key}
                      className={"pal-row" + (isSelected ? " on sel" : "")}
                      onPointerMove={(ev) => {
                        if (
                          ev.pointerType === "mouse" &&
                          (ev.movementX || ev.movementY) &&
                          idx !== selIdx
                        ) {
                          focus(idx);
                        }
                      }}
                      onClick={() => {
                        if (idx === selIdx) row.run();
                        else {
                          focus(idx);
                          setEditing(false);
                          inputRef.current?.focus();
                        }
                      }}
                      onDoubleClick={row.run}
                    >
                      <span className="pal-b-ico">
                        <Icon size={17} />
                      </span>
                      <span className="pal-txt">
                        <b>
                          <Marked text={row.title} q={q} />
                        </b>
                        <small>
                          {row.excerpt ? (
                            <Marked text={row.excerpt} q={q} />
                          ) : (
                            row.sub
                          )}
                        </small>
                      </span>
                      <span className="pal-tag">{row.tag}</span>
                    </button>
                  );
                })}
              </div>
            ))}
            {!busy && !flat.length && !error && (
              <div className="pal-empty">
                <Search size={22} />
                <p>No matches</p>
                <small>Try a filename, BPM, folder, or press Tab to change filter.</small>
              </div>
            )}
          </div>
        </div>

        {/* Right pane: Live Audition & Provenance Preview */}
        <div className="pal-preview" aria-label="Preview">
          {!activeRow ? (
            <div className="pal-empty">
              <MotifLogo size={28} />
              <p>Select an item to preview</p>
            </div>
          ) : !activeItem ? (
            /* Action row preview */
            <div className="pal-prev-body">
              <div className="pal-prev-head">
                <span className="pal-prev-action-ico">
                  <activeRow.Icon size={20} />
                </span>
                <h3>{activeRow.title}</h3>
                <small>{activeRow.sub}</small>
              </div>
              <div className="pal-details">
                <h4>Command</h4>
                <p>Press Enter to run this action immediately in Motif.</p>
              </div>
            </div>
          ) : (
            (() => {
              const [stem, extPart] = splitName(activeItem.display_name);
              const meta = activeItem.metadata || {};
              const bpm =
                activeItem.audio?.bpm ??
                (typeof meta.bpm === "number" ? meta.bpm : undefined);
              const keyStr =
                activeItem.audio?.key ||
                (typeof meta.musical_key === "string" ? meta.musical_key : "");
              const lufs = activeItem.audio?.loudness_lufs;
              const isFlp =
                activeItem.ext.toLowerCase().replace(/^\./, "") === "flp" ||
                activeItem.kind === "project";
              const is3d = activeItem.kind === "3d";
              const channels =
                typeof meta["flp.channel_count"] === "number"
                  ? meta["flp.channel_count"]
                  : Array.isArray(meta.channels)
                    ? meta.channels.length
                    : undefined;
              const nodes = Array.isArray(meta.nodes)
                ? meta.nodes.length
                : undefined;

              return (
                <div className="pal-prev-body">
                  <div className="pal-prev-head">
                    <h3 title={activeItem.display_name}>
                      {stem}
                      {extPart && <span>{extPart}</span>}
                    </h3>
                    <small>{folderOf(activeItem) || activeItem.relpath}</small>
                  </div>

                  {/* Audio live transport + scrubbable waveform */}
                  {canPlayActive && (
                    <div className="pal-transport">
                      <button
                        type="button"
                        className="pal-play-btn"
                        aria-label={isPlaying ? "Pause" : "Play"}
                        disabled={!available(activeItem)}
                        onClick={() => toggleAudition(activeItem)}
                      >
                        {isPlaying ? (
                          <Pause size={15} fill="currentColor" />
                        ) : (
                          <Play size={15} fill="currentColor" style={{ marginLeft: 1 }} />
                        )}
                      </button>
                      <div className="pal-wave-wrap">
                        <svg
                          ref={waveRef}
                          className="pal-wave"
                          viewBox="0 0 440 84"
                          preserveAspectRatio="none"
                          role="slider"
                          tabIndex={0}
                          aria-label="Seek audio"
                          aria-valuemin={0}
                          aria-valuemax={Math.round(totalDurSec * 100) / 100}
                          aria-valuenow={Math.round(currentTime * 100) / 100}
                          onPointerDown={(e) => {
                            e.currentTarget.setPointerCapture(e.pointerId);
                            setEditing(false);
                            handleWavePointer(e);
                          }}
                          onPointerMove={(e) => {
                            if (e.currentTarget.hasPointerCapture(e.pointerId)) {
                              handleWavePointer(e);
                            }
                          }}
                        >
                          <defs>
                            <clipPath id="pal-wave-played">
                              <rect
                                x="0"
                                y="0"
                                width={progressRatio * 440}
                                height="84"
                              />
                            </clipPath>
                            <g id="pal-wave-bars">
                              {waveBars.map((v, i) => {
                                const h = Math.max(4, v * 74);
                                return (
                                  <rect
                                    key={i}
                                    x={i * 4}
                                    y={42 - h / 2}
                                    width={2.5}
                                    height={h}
                                    rx={1.25}
                                  />
                                );
                              })}
                            </g>
                          </defs>
                          <use href="#pal-wave-bars" fill="#6f6f75" />
                          <use
                            href="#pal-wave-bars"
                            fill="var(--accent)"
                            clipPath="url(#pal-wave-played)"
                          />
                          {progressRatio > 0 && (
                            <line
                              x1={progressRatio * 440}
                              y1="4"
                              x2={progressRatio * 440}
                              y2="80"
                              stroke="var(--accent)"
                              strokeWidth="1.75"
                            />
                          )}
                        </svg>
                        <div className="pal-time">
                          <span className="pal-time-now">
                            {formatElapsed(currentTime, totalDurSec >= 60)}
                          </span>
                          <span>
                            {totalDurSec
                              ? totalDurSec >= 60
                                ? formatClock(totalDurSec)
                                : formatDuration(totalDurSec)
                              : size(activeItem)}
                          </span>
                        </div>
                      </div>
                    </div>
                  )}

                  {/* Lyric excerpt preview if present */}
                  {(activeItem.matched_excerpt || lyricSegments.length > 0) && (
                    <div className="pal-verse">
                      <p>
                        <Marked
                          text={
                            activeItem.matched_excerpt ||
                            lyricSegments[0]?.summary ||
                            ""
                          }
                          q={q}
                        />
                      </p>
                      {canPlayActive && firstCueSec !== null && (
                          <button
                            type="button"
                            className="pal-cue"
                            onClick={() => toggleAudition(activeItem, firstCueSec)}
                          >
                            <Play size={11} fill="currentColor" />
                            Play from {formatClock(firstCueSec)}
                          </button>
                        )}
                    </div>
                  )}

                  {/* FL Studio project pattern art */}
                  {isFlp && (
                    <div className="pal-proj-art" aria-hidden="true">
                      {Array.from({ length: 96 }, (_, i) => (
                        <i
                          key={i}
                          style={{
                            opacity:
                              Math.sin(i * ((channels || 16) * 0.7 + 1.3)) > 0.25
                                ? 0.42
                                : 0.08,
                          }}
                        />
                      ))}
                    </div>
                  )}

                  {/* 3D isometric wireframe art */}
                  {is3d && (
                    <svg
                      className="pal-geo"
                      viewBox="0 0 240 110"
                      fill="none"
                      stroke="#8b8b90"
                      strokeWidth="1.2"
                      strokeLinejoin="round"
                      aria-hidden="true"
                    >
                      <path d="M72 22 120 6 168 22V86L120 104 72 86Z M72 22 120 38 168 22 M120 38V104" />
                      <path
                        d="M72 54 120 70 168 54"
                        opacity="0.4"
                        strokeDasharray="3 3"
                      />
                    </svg>
                  )}

                  {/* 2x2 Specs Grid */}
                  <dl className="pal-specs">
                    {isSelectedAudio ? (
                      <>
                        <div>
                          <dt>BPM</dt>
                          <dd>{bpm ? Math.round(bpm) : "—"}</dd>
                        </div>
                        <div>
                          <dt>Key</dt>
                          <dd>{keyStr || "—"}</dd>
                        </div>
                        <div>
                          <dt>Length</dt>
                          <dd>{totalDurSec ? formatDuration(totalDurSec) : "—"}</dd>
                        </div>
                        <div>
                          <dt>{lufs !== undefined ? "Loudness" : "Size"}</dt>
                          <dd>
                            {lufs !== undefined
                              ? `${lufs.toFixed(1)} LUFS`
                              : size(activeItem)}
                          </dd>
                        </div>
                      </>
                    ) : isFlp ? (
                      <>
                        <div>
                          <dt>BPM</dt>
                          <dd>{bpm ? Math.round(bpm) : "—"}</dd>
                        </div>
                        <div>
                          <dt>Linked files</dt>
                          <dd>{linkedEdges.length || activeItem.link_count || 0}</dd>
                        </div>
                        <div>
                          <dt>Size</dt>
                          <dd>{size(activeItem)}</dd>
                        </div>
                        <div>
                          <dt>Format</dt>
                          <dd>FL Studio</dd>
                        </div>
                      </>
                    ) : (
                      <>
                        <div>
                          <dt>Format</dt>
                          <dd>
                            {activeItem.ext.replace(/^\./, "").toUpperCase() ||
                              activeItem.kind}
                          </dd>
                        </div>
                        <div>
                          <dt>Size</dt>
                          <dd>{size(activeItem)}</dd>
                        </div>
                        {nodes !== undefined && (
                          <div>
                            <dt>Nodes</dt>
                            <dd>{nodes}</dd>
                          </div>
                        )}
                        <div>
                          <dt>Linked files</dt>
                          <dd>{linkedEdges.length || activeItem.link_count || 0}</dd>
                        </div>
                      </>
                    )}
                  </dl>

                  {/* Why it matched */}
                  <div className="pal-details">
                    <h4>Why it matched</h4>
                    <p>
                      {formatWhy(
                        activeItem,
                        linkedEdges.length || activeItem.link_count,
                      )}
                    </p>
                  </div>

                  {/* Acoustic tags (when audio has measured sound descriptors) */}
                  {activeItem.audio?.acoustic_tags &&
                    activeItem.audio.acoustic_tags.length > 0 && (
                      <div className="pal-links-sec">
                        <h4>Sound character</h4>
                        <div className="pal-chips">
                          {activeItem.audio.acoustic_tags.slice(0, 5).map((tag) => (
                            <button
                              key={tag}
                              type="button"
                              className="pal-chip"
                              onClick={() => {
                                type(tag);
                                focus(0);
                              }}
                            >
                              <span>{tag}</span>
                            </button>
                          ))}
                        </div>
                      </div>
                    )}

                  {/* Design color palette swatches */}
                  {Array.isArray(meta.palette) && meta.palette.length > 0 && (
                    <div className="pal-links-sec">
                      <h4>Palette</h4>
                      <div className="swatch-row">
                        {(meta.palette as string[]).slice(0, 5).map((hex) => (
                          <span key={hex} className="swatch-pill" title={hex}>
                            <i style={{ background: hex }} />
                            {hex}
                          </span>
                        ))}
                      </div>
                    </div>
                  )}

                  {/* Used in / Linked files chips */}
                  {linkedEdges.length > 0 && (
                    <div className="pal-links-sec">
                      <h4>{isFlp ? "Samples & assets" : "Used in"}</h4>
                      <div className="pal-chips">
                        {linkedEdges.map((edge) => (
                          <button
                            key={edge.id}
                            type="button"
                            className="pal-chip"
                            title={edge.peer_display}
                            onClick={() => {
                              if (edge.peer_revision_id) {
                                go("Library", edge.peer_revision_id);
                                close();
                              } else {
                                type(edge.peer_display);
                                focus(0);
                              }
                            }}
                          >
                            {edge.peer_display.toLowerCase().endsWith(".flp") ? (
                              <FileMusic size={12} />
                            ) : (
                              <AudioLines size={12} />
                            )}
                            <span>{edge.peer_display}</span>
                          </button>
                        ))}
                      </div>
                    </div>
                  )}
                </div>
              );
            })()
          )}
        </div>
      </div>

      {/* Footer */}
      <div className="pal-foot pal-b-foot">
        <span>
          <kbd>↑ ↓</kbd> Navigate
        </span>
        <button
          type="button"
          disabled={!canPlayActive}
          onClick={() => toggleAudition(activeItem)}
        >
          <kbd>Space</kbd> {isPlaying ? "Pause" : "Audition"}
        </button>
        <button type="button" onClick={() => cycleFilter(1)}>
          <kbd>Tab</kbd> Filter
        </button>
        <button
          type="button"
          className="pal-foot-right"
          disabled={!activeRow}
          onClick={() => activeRow?.run()}
        >
          <kbd>↵</kbd> Open
        </button>
        <button
          type="button"
          disabled={!activeItem || !available(activeItem)}
          onClick={() => {
            if (activeItem) {
              void w.post("reveal", { revision_id: activeItem.revision_id });
              close();
            }
          }}
        >
          <kbd>⌘↵</kbd> Reveal
        </button>
      </div>
    </dialog>
  );
}
