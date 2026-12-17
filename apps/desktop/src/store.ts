import { createContext, useContext, useEffect, useRef, useState } from "react";

const isTauri =
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

let dynamicBase =
  import.meta.env.VITE_API_BASE ||
  (isTauri && window.location.protocol !== "http:"
    ? "http://127.0.0.1:47291"
    : "");

export const base = () => dynamicBase;
export const url = (path: string) => dynamicBase + "/api/v1/" + path;
export const enc = encodeURIComponent;

let baseResolved = false;
async function ensureDesktopBase() {
  if (
    !isTauri ||
    baseResolved ||
    import.meta.env.VITE_API_BASE ||
    window.location.protocol === "http:"
  ) {
    return;
  }
  baseResolved = true;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const resolved = await invoke<string>("api_base");
    if (resolved) dynamicBase = resolved;
  } catch {
    // Keep default localhost:47291
  }
}

export async function api<T>(
  path: string,
  body?: unknown,
  signal?: AbortSignal,
): Promise<T> {
  await ensureDesktopBase();
  const r = await fetch(url(path), {
    signal,
    ...(body
      ? {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        }
      : {}),
  });
  if (!r.ok) {
    let msg = "Catalog request failed (" + r.status + ")";
    try {
      const data = await r.json();
      if (data?.error) msg = String(data.error);
    } catch {
      // ignore non-JSON body
    }
    throw Error(msg);
  }
  return r.json();
}
export type Meta = Record<string, unknown>;
export type Item = {
  revision_id: string;
  location_id: string;
  root_id: string;
  root_label: string;
  relpath: string;
  display_name: string;
  ext: string;
  kind: string;
  size_bytes: number;
  mtime_ns: number;
  online: boolean;
  availability: string;
  digest: string;
  why: string[];
  metadata: Meta;
  audio?: {
    sample_rate: number;
    channels: number;
    bit_depth: number;
    duration_ms: number;
    bpm?: number;
    key?: string;
    loudness_lufs?: number;
    peaks_64: number[];
    peaks_200: number[];
    acoustic_tags?: string[];
  };
  preview_url?: string;
  link_count: number;
  similarity?: number;
  matched_excerpt?: string;
};
export type Edge = {
  id: string;
  direction: string;
  verb: string;
  status: string;
  evidence: unknown;
  anchor: unknown;
  raw_ref?: string;
  peer_revision_id?: string;
  peer_location_id?: string;
  peer_display: string;
  peer_kind: string;
  peer_online: boolean;
  peer_resolved: boolean;
};
export type Detail = {
  item: Item;
  segments: { id: string; kind: string; locator: unknown; summary: string }[];
  incoming: Edge[];
  outgoing: Edge[];
  path_history: Meta[];
};
type Root = {
  id: string;
  label: string;
  mount_path: string;
  online: boolean;
  file_count: number;
  last_scan_ns: number;
  volume_token: string;
};
export type LocalSuggestion = {
  label: string;
  mount_path: string;
};
export type UpdateState = {
  current?: string;
  latest?: string | null;
  status?: string;
  progress?: number;
  notes?: string;
  error?: string;
  auto?: boolean;
  channel?: "stable" | "dev" | string;
  can_install?: boolean;
  page?: string;
  source?: string;
};
export type UiSyncState = {
  enabled?: boolean;
  is_host?: boolean;
  active?: boolean;
  status?: string;
  hash?: string;
  source?: string;
  server_url?: string;
  sync_servers?: string[];
  synced_at?: number;
  built_at?: number;
  downloaded?: number;
  error?: string;
};
export type ModelStatus = {
  id: string;
  name: string;
  description: string;
  modality: string;
  space_id: string;
  dim: number;
  status: string;
  progress: number;
  size_bytes: number;
  downloaded_bytes: number;
  error?: string | null;
  installable: boolean;
};
type Status = {
  version?: string;
  update?: UpdateState;
  ui_sync?: UiSyncState;
  models?: ModelStatus[];
  roots: Root[];
  indexing: {
    percent: number;
    scanned: number;
    total: number;
    paused: boolean;
    stages: Meta[];
    attention: Meta[];
  };
  extensions: Meta[];
};
type Results = {
  items: Item[];
  total: number;
  chips: { kind: string; label: string; raw: string }[];
  next_cursor?: string | null;
  excluded_unknown_bpm?: number;
};
export const panels = [
  "Library",
  "Audio",
  "Video",
  "3D",
  "Design",
  "Documents",
  "Links",
  "Extensions",
  "Indexing",
] as const;
export type Panel = (typeof panels)[number];
export type TopPanel = "library" | "links" | "storage" | "settings";
export function topPanelOf(panel: Panel): TopPanel {
  if (panel === "Links") return "links";
  if (panel === "Indexing") return "storage";
  if (panel === "Extensions") return "settings";
  return "library";
}
export type LinksView = "map" | "list";
export type StorageSection = "overview" | "attention";
export type SettingsSection = "general" | "readers" | "about";
export type Filters = {
  bpm_min?: string;
  bpm_max?: string;
  key?: string;
  linked?: boolean;
  tab?: string;
  similar?: string;
  folder?: string;
};
type View = {
  scope: string;
  panel: Panel;
  query: string;
  filters: Filters;
  selection: string;
  sort: string;
  grid: boolean;
  results: Results;
  resultKey: string;
};
const empty = { items: [], chips: [], total: 0 };
export function matches(i: Item, filters: Filters) {
  if (filters.linked && !i.link_count) return false;
  if (
    filters.folder &&
    !i.relpath.replaceAll("\\", "/").startsWith(filters.folder + "/")
  )
    return false;
  const t = filters.tab;
  if (!t || t === "All audio") return true;
  const label = [
    i.relpath,
    i.display_name,
    i.metadata.category,
    i.metadata.type,
    i.metadata.audio_type,
  ]
    .join(" ")
    .toLowerCase();
  return (
    t === "Loops"
      ? /loop/
      : t === "One-shots"
        ? /one[-_ ]?shot/
        : /record|take|field/
  ).test(label);
}
const initial: View = {
  panel: "Library",
  scope: "",
  query: "",
  selection: "",
  filters: {},
  grid: true,
  sort: "Modified",
  results: empty,
  resultKey: "",
};
type Snapshot = View & { scrollTop: number; playbackTime: number };
export const available = (i: Item) =>
  i.online && !["offline", "missing"].includes(i.availability);
export const isAudio = (i: Item) => !!i.audio || i.kind === "audio";
export const isVideo = (i: Item) => i.kind === "video";
export const isPdf = (i: Item) =>
  i.ext.toLowerCase().replace(/^\./, "") === "pdf";
export const audioUrl = (i: Item) => url("preview/audio/" + enc(i.revision_id));
export const videoUrl = (i: Item) => url("preview/video/" + enc(i.revision_id));
export const fileUrl = (i: Item) => url("preview/file/" + enc(i.revision_id));
export const preview = (i: Item) =>
  i.preview_url?.startsWith("/") ? base() + i.preview_url : i.preview_url;
export const describe = (value: unknown): string =>
  typeof value === "object" ? JSON.stringify(value) : String(value ?? "");
export const size = (i: Pick<Item, "size_bytes">) =>
  i.size_bytes < 1048576
    ? Math.ceil(i.size_bytes / 1024) + " KB"
    : +(i.size_bytes / 1048576).toFixed(1) + " MB";
export const clock = (s: number) => {
  if (!Number.isFinite(s) || s < 0) return "0:00";
  return Math.floor(s / 60) + ":" + String(Math.floor(s % 60)).padStart(2, "0");
};
export async function openExternally(
  item: Item,
  roots: { id: string; mount_path: string }[],
  fallbackUrl?: string,
): Promise<boolean> {
  if ("__TAURI_INTERNALS__" in window) {
    const root = roots.find((r) => r.id === item.root_id);
    if (root?.mount_path) {
      const sep = root.mount_path.includes("\\") ? "\\" : "/";
      const path =
        (root.mount_path || "") + sep + item.relpath.replaceAll("/", sep);
      try {
        const opener = await import("@tauri-apps/plugin-opener");
        await opener.openPath(path);
        return true;
      } catch {
        // fall through to URL opening
      }
    }
  }
  const src = fallbackUrl || preview(item) || fileUrl(item);
  if (!src) return false;
  if ("__TAURI_INTERNALS__" in window) {
    try {
      const { openUrl } = await import("@tauri-apps/plugin-opener");
      await openUrl(src);
      return true;
    } catch {
      // fall through to browser open
    }
  }
  window.open(src, "_blank", "noopener,noreferrer");
  return true;
}
const kinds: Partial<Record<Panel, string>> = {
  Audio: "audio",
  Video: "video",
  "3D": "3d",
  Design: "design",
  Documents: "document",
};

const LIVE_VIEW_KEY = "motif_live_view_v1";
const LIVE_HASH_KEY = "motif_ui_hash_v1";

type HotSnapshot = {
  view: Partial<View>;
  settingsSection: SettingsSection;
  storageSection: StorageSection;
};

function getMemSnapshot(): HotSnapshot | undefined {
  return (window as unknown as { __MOTIF_HOT_STATE__?: HotSnapshot })
    .__MOTIF_HOT_STATE__;
}

function setMemSnapshot(snap: HotSnapshot) {
  (window as unknown as { __MOTIF_HOT_STATE__?: HotSnapshot }).__MOTIF_HOT_STATE__ =
    snap;
}

function restoreSavedView(): View {
  try {
    const mem = getMemSnapshot();
    if (mem?.view) {
      return { ...initial, ...mem.view };
    }
    const raw = sessionStorage.getItem(LIVE_VIEW_KEY);
    if (!raw) return initial;
    sessionStorage.removeItem(LIVE_VIEW_KEY);
    const saved = JSON.parse(raw) as Partial<View>;
    return {
      ...initial,
      panel:
        saved.panel && (panels as readonly string[]).includes(saved.panel)
          ? saved.panel
          : initial.panel,
      scope: typeof saved.scope === "string" ? saved.scope : "",
      query: typeof saved.query === "string" ? saved.query : "",
      selection: typeof saved.selection === "string" ? saved.selection : "",
      sort: typeof saved.sort === "string" ? saved.sort : initial.sort,
      grid: typeof saved.grid === "boolean" ? saved.grid : initial.grid,
    };
  } catch {
    return initial;
  }
}

function hotSwapAppCss(hash: string): boolean {
  const prev = document.querySelector<HTMLLinkElement>(
    'link[rel="stylesheet"][href*="app.css"]',
  );
  if (!prev) return false;
  const baseHref = prev.href.split("?")[0];
  const next = document.createElement("link");
  next.rel = "stylesheet";
  next.href = `${baseHref}?v=${encodeURIComponent((hash || String(Date.now())).slice(0, 16))}`;
  next.onload = () => prev.remove();
  next.onerror = () => next.remove();
  prev.after(next);
  return true;
}

export function useStore() {
  const [view, set] = useState<View>(restoreSavedView),
    [history, stack] = useState<Snapshot[]>([]),
    [future, setFuture] = useState<Snapshot[]>([]);
  const { panel, query, scope, filters, selection, results, resultKey } = view;
  const [inspectorOpen, open] = useState(innerWidth >= 1120);
  const [status, setStatus] = useState<Status>(),
    [detail, inspect] = useState<Detail>();
  const [message, notify] = useState(""),
    [disconnected, disconnect] = useState(false),
    [epoch, refresh] = useState(0);
  const [loading, busy] = useState(false),
    [failure, fail] = useState("");
  const [linksView, setLinksView] = useState<LinksView>("map");
  const [linksQuery, setLinksQuery] = useState("");
  const [storageSection, setStorageSection] = useState<StorageSection>(
    () => getMemSnapshot()?.storageSection ?? "overview",
  );
  const [settingsSection, setSettingsSection] = useState<SettingsSection>(
    () => getMemSnapshot()?.settingsSection ?? "readers",
  );
  const [catalogSummary, setCatalogSummary] = useState<Item[]>([]);
  const [suggestions, setSuggestions] = useState<LocalSuggestion[]>([]);
  const [enrolling, setEnrolling] = useState("");
  const list = useRef<HTMLDivElement>(null),
    audio = useRef<HTMLAudioElement>(null);
  const perPanelScroll = useRef<Partial<Record<Panel, number>>>({}).current;
  const perRevPlaybackTime = useRef<Record<string, number>>({}).current;
  const pending = useRef<number | null>(null);
  const update = (v: Partial<View>) => set((old) => ({ ...old, ...v }));
  const reload = () => refresh((n) => n + 1);
  const viewRef = useRef(view);
  viewRef.current = view;
  const secRef = useRef({ settingsSection, storageSection });
  secRef.current = { settingsSection, storageSection };

  // Real-time SSE stream for incremental LAN UI sync:
  // 1) CSS-only edits hot-swap ONLY the stylesheet (0ms flicker, zero remount).
  // 2) Component edits dynamically import `assets/app-shell.js?v=<hash>` and
  //    re-render React in-place (preserving view, search, selection, and drawer state)
  //    without unloading the document or flashing the WebView!
  useEffect(() => {
    let es: EventSource | null = null;
    let closed = false;
    let reloadTimer: number | undefined;
    let detachTyping: (() => void) | null = null;

    const applyUpdate = (hash: string) => {
      const key = hash || String(Date.now());
      try {
        if (sessionStorage.getItem(LIVE_HASH_KEY) === key) return;
      } catch {
        // ignore storage errors
      }
      const fire = async () => {
        if (reloadTimer) clearTimeout(reloadTimer);
        if (detachTyping) {
          detachTyping();
          detachTyping = null;
        }
        const cur = viewRef.current;
        const snap = {
          panel: cur.panel,
          scope: cur.scope,
          query: cur.query,
          selection: cur.selection,
          sort: cur.sort,
          grid: cur.grid,
        };
        setMemSnapshot({
          view: snap,
          settingsSection: secRef.current.settingsSection,
          storageSection: secRef.current.storageSection,
        });
        try {
          sessionStorage.setItem(LIVE_HASH_KEY, key);
          sessionStorage.setItem(LIVE_VIEW_KEY, JSON.stringify(snap));
        } catch {
          // ignore
        }
        // Always hot-swap stylesheet first
        hotSwapAppCss(key);
        // Try true in-place React shell hot-swap before ever falling back to reload
        const swap = (
          window as unknown as {
            __MOTIF_HOT_SWAP__?: (h: string) => Promise<boolean>;
          }
        ).__MOTIF_HOT_SWAP__;
        if (swap) {
          const ok = await swap(key);
          if (ok) {
            notify("Updated Motif UI.");
            return;
          }
        }
        notify("Updated Motif UI — reloading…");
        window.setTimeout(() => window.location.reload(), 180);
      };
      const active = document.activeElement;
      const typing =
        active instanceof HTMLInputElement ||
        active instanceof HTMLTextAreaElement;
      if (!typing || !active.value.trim()) {
        void fire();
        return;
      }
      if (detachTyping) {
        detachTyping();
        detachTyping = null;
      }
      const bump = () => {
        if (reloadTimer) clearTimeout(reloadTimer);
        reloadTimer = window.setTimeout(() => void fire(), 2000);
      };
      const onBlur = () => void fire();
      active.addEventListener("input", bump);
      active.addEventListener("blur", onBlur);
      detachTyping = () => {
        active.removeEventListener("input", bump);
        active.removeEventListener("blur", onBlur);
      };
      bump();
    };

    (async () => {
      await ensureDesktopBase();
      if (closed || typeof EventSource === "undefined") return;
      es = new EventSource(url("events"));
      es.onmessage = (ev) => {
        try {
          const msg = JSON.parse(ev.data);
          if (msg.kind === "ui_updated") {
            const hash = String(msg.hash || "");
            if (msg.css_only && hotSwapAppCss(hash)) {
              notify("Updated Motif styles.");
              reload();
              return;
            }
            applyUpdate(hash);
          } else if (msg.kind === "update_status" && msg.update) {
            setStatus((prev) =>
              prev ? { ...prev, update: msg.update } : prev,
            );
          } else if (msg.kind === "model_status" && msg.models) {
            setStatus((prev) =>
              prev ? { ...prev, models: msg.models } : prev,
            );
          } else if (msg.kind === "update_restarting") {
            notify(
              `Installing Motif ${msg.version || "update"} — reopening…`,
            );
          } else if (msg.kind === "catalog_changed") {
            reload();
          }
        } catch {
          // ignore malformed SSE payload
        }
      };
    })();

    return () => {
      closed = true;
      if (reloadTimer) clearTimeout(reloadTimer);
      if (detachTyping) detachTyping();
      es?.close();
    };
  }, []);
  useEffect(() => {
    const controller = new AbortController();
    let active = false;
    async function poll() {
      if (active) return;
      active = true;
      try {
        const s = await api<Status>("status", undefined, controller.signal);
        setStatus(s);
        disconnect(false);
      } catch {
        if (!controller.signal.aborted) disconnect(true);
      } finally {
        active = false;
      }
    }
    poll();
    const id = setInterval(poll, 2500);
    return () => {
      clearInterval(id);
      controller.abort();
    };
  }, [epoch]);
  useEffect(() => {
    const c = new AbortController();
    api<Results>("search?q=&limit=100", undefined, c.signal)
      .then((r) => {
        if (!c.signal.aborted) setCatalogSummary(r.items ?? []);
      })
      .catch(() => {});
    api<{ suggestions: LocalSuggestion[] }>(
      "local/suggestions",
      undefined,
      c.signal,
    )
      .then((r) => {
        if (!c.signal.aborted) setSuggestions(r.suggestions ?? []);
      })
      .catch(() => {});
    return () => c.abort();
  }, [epoch]);
  const roots = status?.roots ?? [];
  const online = JSON.stringify(roots.map((r) => [r.id, r.online]));
  const params = new URLSearchParams({
    q: query,
    kind: kinds[panel] || "",
    root: scope,
    bpm_min: filters.bpm_min || "",
    bpm_max: filters.bpm_max || "",
    key: filters.key || "",
    limit: "100",
    cursor: "",
  });
  const path = filters.similar
    ? "audio/similar/" + enc(filters.similar) + "?limit=20"
    : "search?" + params;
  const key = path + "|" + online + "|" + epoch;
  const catalog = !["Indexing", "Extensions", "Links"].includes(panel);
  const pages = useRef<AbortController | null>(null);
  useEffect(() => {
    if (!catalog) return;
    fail("");
    if (resultKey === key) {
      busy(false);
      return;
    }
    const c = new AbortController();
    busy(true);
    api<Results>(path, undefined, c.signal)
      .then((r) => {
        if (!c.signal.aborted)
          set((old) => ({
            ...old,
            results: { ...empty, ...r, total: r.total ?? r.items.length },
            resultKey: key,
            selection:
              old.selection ||
              r.items.find((i) => matches(i, old.filters))?.revision_id ||
              "",
          }));
      })
      .catch((e) => {
        if (!c.signal.aborted) fail(e.message);
      })
      .finally(() => {
        if (!c.signal.aborted) busy(false);
      });
    return () => c.abort();
  }, [key, catalog, resultKey]);
  useEffect(
    () => () => {
      pages.current?.abort();
      pages.current = null;
    },
    [key, panel],
  );
  async function more() {
    if (!results.next_cursor || pages.current || key !== resultKey) return;
    const c = (pages.current = new AbortController());
    try {
      const r = await api<Results>(
        path + enc(results.next_cursor),
        undefined,
        c.signal,
      );
      if (!c.signal.aborted)
        set((old) => ({
          ...old,
          selection:
            old.selection ||
            r.items.find((i) => matches(i, old.filters))?.revision_id ||
            "",
          results: {
            ...results,
            items: results.items.concat(r.items),
            next_cursor: r.next_cursor,
          },
        }));
    } catch (e) {
      if (!c.signal.aborted) notify(String(e));
    } finally {
      if (pages.current === c) pages.current = null;
    }
  }
  useEffect(() => {
    inspect(undefined);
    if (!selection) return;
    const c = new AbortController();
    api<Detail>("item/" + enc(selection), undefined, c.signal)
      .then((d) => {
        if (!c.signal.aborted) inspect(d);
      })
      .catch((e) => {
        if (!c.signal.aborted) notify(e.message);
      });
    return () => c.abort();
  }, [selection, online, epoch]);
  function withStatus(i: Item) {
    return roots.some((r) => r.id === i.root_id && !r.online)
      ? { ...i, online: false, availability: "offline" }
      : i;
  }
  const info = detail?.item.revision_id === selection ? detail : undefined;
  const current =
    info?.item ?? results.items.find((i) => i.revision_id === selection);
  const item = current && withStatus(current);
  function remember() {
    const scrollTop = list.current?.scrollTop ?? 0;
    perPanelScroll[panel] = scrollTop;
    const playbackTime = audio.current?.readyState
      ? audio.current.currentTime
      : perRevPlaybackTime[selection] || 0;
    if (selection) perRevPlaybackTime[selection] = playbackTime;
    return { ...view, scrollTop, playbackTime };
  }
  function go(next: Panel, id = "", similar = "", root = scope) {
    stack([...history, remember()]);
    setFuture([]);
    pending.current = id || similar ? 0 : (perPanelScroll[next] ?? 0);
    update({
      panel: next,
      scope: root,
      selection: id,
      query: "",
      filters: similar ? { similar } : {},
      results: empty,
      resultKey: "",
    });
    if (id && next !== "Links") open(true);
  }
  function back() {
    const last = history.at(-1);
    if (!last) return;
    const currentSnap = remember();
    const { scrollTop, playbackTime, ...previous } = last;
    pending.current = scrollTop;
    perRevPlaybackTime[last.selection] = playbackTime;
    if (last.selection === selection && audio.current?.readyState) {
      audio.current.pause();
      audio.current.currentTime = playbackTime;
    }
    stack(history.slice(0, -1));
    setFuture([currentSnap, ...future]);
    set(previous);
  }
  function forward() {
    const next = future[0];
    if (!next) return;
    const currentSnap = remember();
    const { scrollTop, playbackTime, ...target } = next;
    pending.current = scrollTop;
    perRevPlaybackTime[next.selection] = playbackTime;
    if (next.selection === selection && audio.current?.readyState) {
      audio.current.pause();
      audio.current.currentTime = playbackTime;
    }
    setFuture(future.slice(1));
    stack([...history, currentSnap]);
    set(target);
  }
  function search(q: string, f: Filters = filters, root = scope) {
    remember();
    pending.current = 0;
    if (list.current) list.current.scrollTop = 0;
    update({
      query: q,
      filters: f,
      scope: root,
      selection: "",
      resultKey: "",
      ...(!catalog ? { panel: "Library" } : {}),
    });
  }
  function select(id: string) {
    if (id !== selection) remember();
    update({ selection: id });
    if (innerWidth >= 1120) open(true);
  }
  async function post(path: string, body: unknown) {
    try {
      await api(path, body);
      reload();
      return true;
    } catch (e) {
      notify(e instanceof Error ? e.message : String(e));
      return false;
    }
  }
  async function enrollFolder(mount_path: string, label?: string) {
    const clean = mount_path.trim().replace(/[\\/]+$/, "");
    if (!clean) return false;
    const derived =
      label?.trim() || clean.split(/[\\/]/).filter(Boolean).pop() || "Folder";
    const id =
      derived
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/^-|-$/g, "") +
      "-" +
      Date.now().toString(36).slice(-4);
    setEnrolling(derived);
    try {
      const res = await api<{
        ok?: boolean;
        report?: { scan?: { scanned_files?: number } };
      }>("roots/enroll", {
        id,
        label: derived,
        mount_path: clean,
      });
      const count = res.report?.scan?.scanned_files;
      notify(
        count != null
          ? `Indexed ${derived} (${count.toLocaleString()} files)`
          : `Indexed ${derived}`,
      );
      reload();
      return true;
    } catch (e) {
      notify(e instanceof Error ? e.message : String(e));
      return false;
    } finally {
      setEnrolling("");
    }
  }
  async function pickLocalFolder(): Promise<boolean> {
    if (!isTauri) return false;
    try {
      const { open: openDialog } = await import("@tauri-apps/plugin-dialog");
      const selected = await openDialog({ directory: true, multiple: false });
      if (typeof selected === "string" && selected) {
        await enrollFolder(selected);
      }
      return true;
    } catch {
      return false;
    }
  }
  async function removeFolder(id: string, label: string) {
    const ok = await post("roots/" + enc(id) + "/remove", {});
    if (ok) {
      if (scope === id) update({ scope: "" });
      notify(`Removed ${label} from catalog`);
    }
    return ok;
  }
  async function updateAction(action: string, value?: unknown) {
    try {
      const r = await api<{ ok?: boolean; update?: UpdateState }>("update", {
        action,
        ...(value !== undefined ? { value } : {}),
      });
      if (r.update) {
        setStatus((prev) => (prev ? { ...prev, update: r.update } : prev));
      }
      window.setTimeout(reload, 500);
      return true;
    } catch (e) {
      notify(e instanceof Error ? e.message : String(e));
      return false;
    }
  }
  async function uiSyncAction(action: string, value?: unknown) {
    try {
      const r = await api<{ ok?: boolean; ui_sync?: UiSyncState }>("ui-sync", {
        action,
        ...(value !== undefined ? { value } : {}),
      });
      if (r.ui_sync) {
        setStatus((prev) => (prev ? { ...prev, ui_sync: r.ui_sync } : prev));
      }
      window.setTimeout(reload, 500);
      return true;
    } catch (e) {
      notify(e instanceof Error ? e.message : String(e));
      return false;
    }
  }
  async function installModel(modelId: string) {
    try {
      const r = await api<{ ok?: boolean; models?: ModelStatus[] }>(
        "models/install",
        { model_id: modelId },
      );
      if (r.models) {
        setStatus((prev) => (prev ? { ...prev, models: r.models } : prev));
      }
      notify("Downloading neural audio model…");
      window.setTimeout(reload, 1000);
      return true;
    } catch (e) {
      notify(e instanceof Error ? e.message : String(e));
      return false;
    }
  }
  async function reindexNeural() {
    try {
      await api("models/reindex", {});
      notify("Embedding audio library with LAION CLAP…");
      window.setTimeout(reload, 1200);
      return true;
    } catch (e) {
      notify(e instanceof Error ? e.message : String(e));
      return false;
    }
  }
  async function openReleasePage() {
    const page =
      status?.update?.page || "https://github.com/aprilfridae/motif/releases";
    if (isTauri) {
      try {
        const { openUrl } = await import("@tauri-apps/plugin-opener");
        await openUrl(page);
        return;
      } catch {
        // fallback below
      }
    }
    window.open(page, "_blank", "noopener,noreferrer");
  }
  return {
    ...view,
    update,
    history,
    future,
    back,
    forward,
    go,
    search,
    select,
    inspectorOpen,
    open,
    perPanelScroll,
    perRevPlaybackTime,
    pending,
    list,
    audio,
    item,
    info,
    status,
    roots,
    withStatus,
    message,
    notify,
    disconnected,
    loading,
    failure,
    more,
    post,
    reload,
    epoch,
    catalog,
    linksView,
    setLinksView,
    linksQuery,
    setLinksQuery,
    storageSection,
    setStorageSection,
    settingsSection,
    setSettingsSection,
    catalogSummary,
    suggestions,
    enrolling,
    enrollFolder,
    pickLocalFolder,
    removeFolder,
    updateAction,
    uiSyncAction,
    installModel,
    reindexNeural,
    openReleasePage,
  };
}
export const Workspace = createContext<ReturnType<typeof useStore>>(null!);
export const useWorkspace = () => useContext(Workspace);
