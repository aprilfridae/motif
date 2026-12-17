/* Spotlight-style Quick Search (Cmd/Ctrl+K) built with Fridae's exact Palette
   surface, gliding `.slide-hi` liquid-glass highlight, underlined match marks,
   grouped results (Songs & Audio, Projects & 3D, Files & Lyrics, Actions),
   and Spacebar inline audio audition without leaving Spotlight. */
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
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
  type Item,
} from "./store";
import { useNavSlide } from "./fridae/slide";
import { MotifMetaballLoader } from "./fridae/MotifBrand";

const fold = (s: string) =>
  (s || "")
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase();

const MARK_STOP = new Set([
  "oh", "the", "and", "for", "that", "this", "with", "from", "where", "when",
  "went", "song", "songs", "track", "beat", "music", "file", "about", "like",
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

function kindMeta(i: Item) {
  const ext = i.ext.toLowerCase().replace(/^\./, "");
  if (ext === "flp" || i.kind === "project")
    return { Icon: FileMusic, cls: "k-project", group: "Projects & 3D" };
  if (isAudio(i))
    return { Icon: AudioLines, cls: "k-audio", group: "Songs & Audio" };
  if (["glb", "gltf", "blend"].includes(ext) || i.kind === "3d")
    return { Icon: Box, cls: "k-3d", group: "Projects & 3D" };
  if (i.kind === "video")
    return { Icon: Film, cls: "k-video", group: "Files & Media" };
  if (["image", "design"].includes(i.kind))
    return { Icon: Layers, cls: "k-design", group: "Files & Media" };
  if (i.kind === "document")
    return { Icon: FileText, cls: "k-document", group: "Lyrics & Docs" };
  return { Icon: File, cls: "k-document", group: "Files & Media" };
}

type SpotlightRow = {
  key: string;
  group: string;
  title: string;
  sub: string;
  where?: string;
  excerpt?: string;
  cls: string;
  Icon: typeof Search;
  item?: Item;
  run: () => void;
};

export function Launcher({ close }: { close: () => void }) {
  const modal = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const hiRef = useRef<HTMLSpanElement>(null);
  const previewAudio = useRef<HTMLAudioElement | null>(null);

  const w = useWorkspace();
  const { go, scope } = w;
  const [q, type] = useState("");
  const [items, set] = useState<Item[]>([]);
  const [active, focus] = useState(0);
  const [busy, setBusy] = useState(true);
  const [error, fail] = useState("");
  const [playingId, setPlayingId] = useState("");

  useEffect(() => {
    const el = modal.current!;
    const previous = document.activeElement as HTMLElement | null;
    el.showModal();
    requestAnimationFrame(() => inputRef.current?.focus());
    return () => {
      previewAudio.current?.pause();
      previewAudio.current = null;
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
          "search?q=" + enc(q) + "&root=" + enc(scope) + "&limit=18",
          undefined,
          c.signal,
        )
          .then((r) => {
            if (!c.signal.aborted) {
              set(r.items);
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
      80,
    );
    return () => {
      c.abort();
      clearTimeout(t);
    };
  }, [q, scope]);

  function toggleAudition(item: Item) {
    if (!isAudio(item) || !available(item)) return;
    if (playingId === item.revision_id) {
      previewAudio.current?.pause();
      setPlayingId("");
      return;
    }
    if (!previewAudio.current) {
      previewAudio.current = new Audio();
      previewAudio.current.addEventListener("ended", () => setPlayingId(""));
    }
    previewAudio.current.src = audioUrl(item);
    previewAudio.current.play().catch(() => setPlayingId(""));
    setPlayingId(item.revision_id);
  }

  const groups = useMemo(() => {
    const ql = fold(q).trim();
    const actions: SpotlightRow[] = [
      {
        key: "act:add-folder",
        group: "Actions",
        title: "Add local folder",
        sub: "Index songs, projects, or creative folders on this computer",
        cls: "k-action",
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
        cls: "k-action",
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
        cls: "k-action",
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
        cls: "k-action",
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
        cls: "k-action",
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
        cls: "k-action",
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
      : actions.slice(0, 3);

    const byGroup = new Map<string, SpotlightRow[]>();
    for (const item of items) {
      const { Icon, cls, group } = kindMeta(item);
      const metaParts = [
        item.audio?.bpm ? `${Math.round(item.audio.bpm)} BPM` : "",
        item.audio?.key || "",
        item.metadata?.artist ? String(item.metadata.artist) : "",
        size(item),
      ].filter(Boolean);
      const row: SpotlightRow = {
        key: item.revision_id,
        group,
        title: item.display_name,
        sub: metaParts.join(" · ") || item.relpath,
        where: item.root_label,
        excerpt: item.matched_excerpt,
        cls,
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

    const order = [
      "Songs & Audio",
      "Projects & 3D",
      "Lyrics & Docs",
      "Files & Media",
    ];
    const out: { name: string; rows: SpotlightRow[] }[] = [];
    for (const name of order) {
      const rows = byGroup.get(name);
      if (rows?.length) out.push({ name, rows });
    }
    if (matchedActions.length) {
      out.push({ name: "Actions", rows: matchedActions });
    }
    return out;
  }, [items, q, w, go, close]);

  const flat = useMemo(() => groups.flatMap((g) => g.rows), [groups]);
  const selIdx = Math.min(active, Math.max(0, flat.length - 1));
  const activeRow = flat[selIdx];

  useNavSlide(
    listRef,
    hiRef,
    ".pal-row.on",
    activeRow?.key ?? null,
    q + "|" + flat.length,
  );

  useEffect(() => {
    modal.current
      ?.querySelector(".pal-row.on")
      ?.scrollIntoView({ block: "nearest" });
  }, [selIdx, flat.length]);

  let flatCursor = -1;

  return (
    <dialog
      aria-label="Quick search"
      className="pal boxed"
      ref={modal}
      onCancel={close}
      onClick={(e) => {
        if (e.target === modal.current) close();
      }}
      onKeyDown={(e) => {
        if (e.key === "ArrowDown" || (e.key === "n" && e.ctrlKey)) {
          e.preventDefault();
          if (flat.length) focus((selIdx + 1) % flat.length);
        } else if (e.key === "ArrowUp" || (e.key === "p" && e.ctrlKey)) {
          e.preventDefault();
          if (flat.length) focus((selIdx - 1 + flat.length) % flat.length);
        } else if (e.key === "Enter" && activeRow) {
          e.preventDefault();
          activeRow.run();
        } else if (
          e.key === " " &&
          activeRow?.item &&
          isAudio(activeRow.item) &&
          !(e.target instanceof HTMLInputElement && q.length > 0)
        ) {
          e.preventDefault();
          toggleAudition(activeRow.item);
        }
      }}
    >
      <div className="pal-in">
        {busy ? (
          <MotifMetaballLoader size={20} active label="Searching" />
        ) : (
          <Search />
        )}
        <input
          ref={inputRef}
          className="fill"
          aria-label="Quick search"
          placeholder='Search songs, lyrics ("the song where…"), projects, or actions…'
          value={q}
          onChange={(e) => {
            type(e.target.value);
            focus(0);
          }}
        />
        <button type="button" onClick={close} aria-label="Close quick search">
          <kbd>Esc</kbd>
        </button>
      </div>

      <div className="pal-list">
        <div className="pal-inner" ref={listRef}>
          <span className="slide-hi" ref={hiRef} aria-hidden="true" />
          {error && <p className="pal-none">{error}</p>}
          {groups.map((g) => (
            <div className="pal-group" key={g.name}>
              <h6>{g.name}</h6>
              {g.rows.map((row) => {
                const idx = ++flatCursor;
                const isSelected = idx === selIdx;
                const isPlaying =
                  !!row.item && playingId === row.item.revision_id;
                const Icon = row.Icon;
                return (
                  <button
                    type="button"
                    key={row.key}
                    data-k={row.key}
                    className={
                      "pal-row" + (isSelected ? " on sel" : "")
                    }
                    onMouseEnter={() => {
                      if (idx !== selIdx) focus(idx);
                    }}
                    onClick={row.run}
                  >
                    <span className={"pal-ico " + row.cls}>
                      <Icon />
                    </span>
                    <span className="pal-txt">
                      <b>
                        <Marked text={row.title} q={q} />
                      </b>
                      {row.excerpt ? (
                        <small className="pal-said">
                          <Marked text={row.excerpt} q={q} />
                        </small>
                      ) : (
                        <small>{row.sub}</small>
                      )}
                    </span>
                    {row.where && <span className="pal-where">{row.where}</span>}
                    {row.item && isAudio(row.item) && available(row.item) && (
                      <span
                        role="button"
                        tabIndex={-1}
                        aria-label={isPlaying ? "Pause preview" : "Preview audio"}
                        className={"pal-play" + (isPlaying ? " playing" : "")}
                        onClick={(ev) => {
                          ev.stopPropagation();
                          toggleAudition(row.item!);
                        }}
                      >
                        {isPlaying ? <Pause /> : <Play />}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          ))}
          {!busy && !flat.length && !error && (
            <p className="pal-none">
              Nothing matched “{q}”. Try a song name, lyric phrase, BPM, or
              folder name.
            </p>
          )}
        </div>
      </div>

      <div className="pal-foot">
        <span>
          <kbd>↑</kbd>
          <kbd>↓</kbd> Navigate
        </span>
        <span>
          <kbd>Enter</kbd> Open
        </span>
        <span>
          <kbd>Space</kbd> Audition audio
        </span>
        <span style={{ marginLeft: "auto" }}>
          <kbd>Esc</kbd> Close
        </span>
      </div>
    </dialog>
  );
}
