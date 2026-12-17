import { useEffect, useState, useRef } from "react";
import {
  Blocks,
  Box,
  BookOpen,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  Eye,
  FileText,
  ArrowUpRight,
  Plug,
} from "lucide-react";
import {
  available,
  clock,
  describe,
  isPdf,
  useWorkspace,
  type Detail,
  type Item,
  type Meta,
} from "./store";
import { Preview } from "./Library";
import { startTime } from "./Audio";
import { VideoPlayer } from "./VideoPlayer";
import { PdfViewer } from "./PdfViewer";
import { SlideTabs } from "./fridae/SlideTabs";
import { Grow } from "./fridae/MorphPane";
import { FridaeSwitch } from "./fridae/Controls";
import { MotifLogo } from "./fridae/MotifBrand";

export function Extensions() {
  const w = useWorkspace();
  const { status, settingsSection, roots } = w;
  const [openIdx, setOpenIdx] = useState<number | null>(null);
  const [autoInspect, setAutoInspect] = useState(true);
  const [watchLive, setWatchLive] = useState(true);
  const [blenderReceipts, setBlenderReceipts] = useState(true);
  const [mcpBridge, setMcpBridge] = useState(true);
  const [syncFoldOpen, setSyncFoldOpen] = useState(true);
  const [serverDraft, setServerDraft] = useState<string | null>(null);

  const u = status?.update ?? {};
  const sync = status?.ui_sync ?? {};
  const ver = status?.version || u.current || "0.1.2";
  const ch = u.channel === "dev" ? "dev" : "stable";
  const effectiveServer = serverDraft ?? sync.server_url ?? "";

  const updateTexts: Record<string, string> = {
    idle: `Version ${ver}`,
    checking: "Checking for updates…",
    current: `Version ${ver} is the newest.`,
    available: `Version ${u.latest} is available.${u.can_install ? " Press Check now to download it." : " Download it from the releases page."}`,
    unavailable: `Version ${u.latest} is out, but a build for this system isn't ready yet.`,
    downloading: `Downloading version ${u.latest} (${Math.round((u.progress || 0) * 100)}%)`,
    ready: `Version ${u.latest} is downloaded and ready. Press Restart to update.`,
    error: "Could not check for updates: " + (u.error || "no connection"),
  };

  const syncDesc = sync.is_host
    ? `Hosting live UI bundle (${String(sync.hash || "").slice(0, 8) || "ready"}) for LAN & Tailscale desktop apps.`
    : sync.enabled === false
      ? "Off. Uses only the UI bundled inside this app."
      : sync.status === "syncing"
        ? "Syncing UI from host…"
        : sync.status === "offline" || sync.status === "error"
          ? `Waiting for sync host (${sync.error || "unreachable"}).`
          : sync.active && sync.hash
            ? `Live-synced UI (${String(sync.hash).slice(0, 8)})${sync.source ? ` from ${sync.source}` : ""}. Style & UI changes apply automatically.`
            : sync.source
              ? `UI matches ${sync.source}. Updates live automatically.`
              : "Apply interface updates from your host computer automatically.";

  return (
    <div className="settings fr-enter">
      {settingsSection === "readers" && (
        <>
          <div className="tools">
            <b>Readers &amp; Connections</b>
          </div>
          <div className="group">FILE READERS</div>
          {status?.extensions.map((x, i) => {
            const isOpen = openIdx === i;
            return (
              <div className="line" key={i} style={{ padding: "8px 10px" }}>
                <button
                  type="button"
                  className="nav"
                  style={{ height: "auto", padding: "6px 6px" }}
                  onClick={() => setOpenIdx(isOpen ? null : i)}
                >
                  <Blocks />
                  <span className="fill truncate">
                    <b>{describe(x.name ?? x.label ?? x.id)}</b> ·{" "}
                    <small style={{ display: "inline" }}>
                      {describe(x.version)}
                    </small>
                    <small style={{ display: "block", marginTop: 2 }}>
                      {describe(x.description ?? x.status)}
                    </small>
                  </span>
                  {isOpen ? <ChevronDown /> : <ChevronRight />}
                </button>
                <Grow open={isOpen}>
                  <div style={{ padding: "8px 10px 6px 34px" }}>
                    {Object.entries(x).map(([k, v]) => (
                      <small
                        key={k}
                        style={{ display: "block", margin: "3px 0" }}
                      >
                        {k} · {describe(v)}
                      </small>
                    ))}
                  </div>
                </Grow>
              </div>
            );
          })}

          <div className="group">NEURAL MODELS</div>
          {(status?.models ?? []).map((m) => {
            const mb = Math.round(m.size_bytes / 1048576);
            const isReady = m.status === "ready";
            const isBusy = m.status === "downloading" || m.status === "loading";
            const isPlanned = m.status === "planned" || !m.installable;
            return (
              <div className="line between" key={m.id}>
                <div className="fill">
                  <b>
                    {m.name}{" "}
                    <small style={{ display: "inline", marginLeft: 4 }}>
                      {m.dim}-d · {mb} MB
                    </small>
                  </b>
                  <small>
                    {m.error
                      ? `Error: ${m.error}`
                      : m.status === "downloading"
                        ? `Downloading (${Math.round(m.progress * 100)}%)…`
                        : m.status === "loading"
                          ? "Loading ONNX weights…"
                          : m.description}
                  </small>
                </div>
                <div className="row" style={{ gap: 8 }}>
                  {isReady ? (
                    <>
                      <small style={{ color: "#7ce0a3" }}>Active</small>
                      <button
                        type="button"
                        className="btn"
                        onClick={() => void w.reindexNeural()}
                      >
                        {m.modality === "multimodal"
                          ? "Re-index library"
                          : "Re-index audio"}
                      </button>
                    </>
                  ) : isPlanned ? (
                    <small>Planned</small>
                  ) : (
                    <button
                      type="button"
                      className="btn btn-primary"
                      disabled={isBusy}
                      onClick={() => void w.installModel(m.id)}
                    >
                      {m.status === "downloading"
                        ? `${Math.round(m.progress * 100)}%`
                        : m.status === "loading"
                          ? "Loading…"
                          : `Install (${mb} MB)`}
                    </button>
                  )}
                </div>
              </div>
            );
          })}

          <div className="group">HOST CONNECTIONS</div>
          <div className="line between">
            <Plug />
            <div className="fill">
              <b>MCP Agent Bridge</b>
              <small>Scoped read-only stdio access for Fridae &amp; tools</small>
            </div>
            <FridaeSwitch
              checked={mcpBridge}
              label={mcpBridge ? "On" : "Off"}
              onChange={setMcpBridge}
            />
          </div>
          <div className="line between">
            <Box />
            <div className="fill">
              <b>Blender Receipts</b>
              <small>Links rendered outputs back to .blend and .gltf files</small>
            </div>
            <FridaeSwitch
              checked={blenderReceipts}
              label={blenderReceipts ? "On" : "Off"}
              onChange={setBlenderReceipts}
            />
          </div>
        </>
      )}

      {settingsSection === "general" && (
        <>
          <div className="tools">
            <b>General</b>
          </div>
          <div className="group">WORKSPACE</div>
          <div className="line between">
            <div className="fill">
              <b>Auto-open Inspector</b>
              <small>Opens the side drawer when selecting a file</small>
            </div>
            <FridaeSwitch
              checked={autoInspect}
              label={autoInspect ? "On" : "Off"}
              onChange={setAutoInspect}
            />
          </div>
          <div className="line between">
            <div className="fill">
              <b>Live file watcher</b>
              <small>Tracks renames and edits with 750 ms settle debounce</small>
            </div>
            <FridaeSwitch
              checked={watchLive}
              label={watchLive ? "On" : "Off"}
              onChange={setWatchLive}
            />
          </div>

          <div className="group">SHORTCUTS</div>
          <div className="line">
            {[
              ["Quick search", ["Ctrl", "K"]],
              ["Back / Forward", ["Alt", "← / →"]],
              ["Play / Pause audio", ["Space"]],
              ["Navigate items", ["↑", "↓"]],
              ["Close drawer or palette", ["Esc"]],
            ].map(([label, keys]) => (
              <div className="kbd-row" key={label as string}>
                <span>{label as string}</span>
                <span className="kbd-keys">
                  {(keys as string[]).map((k) => (
                    <kbd key={k}>{k}</kbd>
                  ))}
                </span>
              </div>
            ))}
          </div>
        </>
      )}

      {settingsSection === "about" && (
        <>
          <div className="tools">
            <b>About &amp; Updates</b>
          </div>

          <div className="group">UPDATES</div>
          <div className="line between" id="set-version">
            <div className="row" style={{ gap: 12 }}>
              <MotifLogo size={26} />
              <div>
                <b>
                  motif <span className="ab-ver">v{ver}</span>
                </b>
                <small style={{ marginTop: 3 }}>
                  {u.status && updateTexts[u.status]
                    ? updateTexts[u.status]
                    : `Local-first creative catalog · ${roots.length} indexed ${roots.length === 1 ? "location" : "locations"}`}
                </small>
              </div>
            </div>
            <div className="row" style={{ gap: 8 }}>
              {u.status === "ready" && (
                <button
                  type="button"
                  className="btn btn-primary"
                  id="upd-install"
                  onClick={() => void w.updateAction("install")}
                >
                  Restart to update
                </button>
              )}
              {u.status === "available" && !u.can_install && u.page && (
                <button
                  type="button"
                  className="btn"
                  id="upd-page"
                  onClick={() => void w.openReleasePage()}
                >
                  Open releases page
                </button>
              )}
              <button
                type="button"
                className="btn"
                id="upd-check"
                disabled={u.status === "checking" || u.status === "downloading"}
                onClick={() => void w.updateAction("check")}
              >
                Check now
              </button>
            </div>
          </div>

          <div className="line between" id="set-auto-update">
            <div className="fill">
              <b>Update automatically</b>
              <small>Downloads verified updates in the background</small>
            </div>
            <FridaeSwitch
              checked={u.auto !== false}
              label={u.auto !== false ? "On" : "Off"}
              onChange={(on) => void w.updateAction("auto", on)}
            />
          </div>

          <div className="line" style={{ padding: "8px 10px" }}>
            <button
              type="button"
              className="nav"
              style={{ height: "auto", padding: "6px 6px" }}
              onClick={() => setSyncFoldOpen((o) => !o)}
            >
              <span className="fill">
                <b>Update channel &amp; live UI sync</b>
              </span>
              {syncFoldOpen ? <ChevronDown /> : <ChevronRight />}
            </button>
            <Grow open={syncFoldOpen}>
              <div className="about-fold-body">
                <div className="between about-subrow" id="set-update-channel">
                  <div className="fill">
                    <b>Update channel</b>
                    <small>
                      {ch === "dev"
                        ? "Pulls rolling dev builds from your host or GitHub."
                        : "Installs tagged Motif releases."}
                    </small>
                  </div>
                  <SlideTabs
                    label="Update channel"
                    value={ch}
                    onChange={(v) => {
                      if (v !== ch) void w.updateAction("channel", v);
                    }}
                    items={[
                      { id: "stable", label: "Stable" },
                      { id: "dev", label: "Dev" },
                    ]}
                  />
                </div>

                <div className="between about-subrow" id="set-ui-sync">
                  <div className="fill">
                    <b>Live UI sync</b>
                    <small>{syncDesc}</small>
                  </div>
                  <div className="row" style={{ gap: 8 }}>
                    {!sync.is_host && sync.enabled !== false && (
                      <button
                        type="button"
                        className="btn"
                        id="ui-sync-now"
                        onClick={() => void w.uiSyncAction("sync")}
                      >
                        Sync UI now
                      </button>
                    )}
                    {!sync.is_host && (
                      <FridaeSwitch
                        checked={sync.enabled !== false}
                        label={sync.enabled !== false ? "On" : "Off"}
                        onChange={(on) => void w.uiSyncAction("toggle", on)}
                      />
                    )}
                  </div>
                </div>

                {!sync.is_host && (
                  <form
                    className="row about-subrow"
                    style={{ gap: 8 }}
                    onSubmit={(e) => {
                      e.preventDefault();
                      void w.uiSyncAction("set_url", effectiveServer);
                      setServerDraft(null);
                    }}
                  >
                    <input
                      aria-label="Sync server address"
                      className="sync-url-input fill"
                      placeholder="http://your-sync-host:47291"
                      value={effectiveServer}
                      onChange={(e) => setServerDraft(e.target.value)}
                    />
                    <button type="submit" className="btn">
                      Save host
                    </button>
                  </form>
                )}
              </div>
            </Grow>
          </div>
        </>
      )}
    </div>
  );
}

const tabs: Record<string, string[]> = {
  "3D": ["Rendered", "Wireframe", "Materials"],
  Video: ["Shots", "Transcript", "On-screen text", "Timeline"],
  Design: ["Composite", "Layers", "Colors"],
  Documents: ["Page", "Text", "Outline"],
};

function Tree({ nodes, depth = 0 }: { nodes: unknown; depth?: number }) {
  if (!Array.isArray(nodes) || depth > 15) return null;
  return nodes.map((n, i) => {
    const label = (
      <>
        <Box /> {describe(n?.name ?? n?.label ?? n)}
      </>
    );
    return Array.isArray(n?.children) && n.children.length ? (
      <details key={i} open>
        <summary>{label}</summary>
        <Tree nodes={n.children} depth={depth + 1} />
      </details>
    ) : (
      <div className="nav" key={i}>
        {label}
      </div>
    );
  });
}

function Video({ tab }: { tab: string }) {
  const { item, info } = useWorkspace();
  const video = useRef<HTMLVideoElement>(null);
  const [time, tick] = useState(0);
  const initialDuration = Number(item?.metadata?.duration_ms || 0) / 1000;
  const [length, setLength] = useState(
    Number.isFinite(initialDuration) && initialDuration > 0
      ? initialDuration
      : 0,
  );
  if (!item) return null;
  const online = available(item);
  const segments =
    info?.segments.filter(
      (s) =>
        s.kind !== "name" &&
        (tab === "Timeline" ||
          (tab === "Shots"
            ? /shot|scene|clip/
            : tab === "Transcript"
              ? /speech|transcript|word/
              : /ocr|screen/
          ).test(s.kind)),
    ) ?? [];
  const tracks = [...new Set(segments.map((s) => s.kind))];
  function seek(t: number) {
    const el = video.current;
    if (!el || !online) return;
    const max =
      Number.isFinite(el.duration) && el.duration > 0
        ? el.duration
        : length || t;
    const target = Math.max(0, Math.min(t, max));
    try {
      el.currentTime = target;
    } catch {
      // ignore seeking before metadata is ready
    }
    tick(target);
    el.play().catch(() => {});
  }
  return (
    <>
      <div className="scene video-scene">
        <VideoPlayer
          item={item}
          videoRef={video}
          onTimeChange={tick}
          onDurationChange={(d) => {
            if (Number.isFinite(d) && d > 0) setLength(d);
          }}
        />
      </div>
      <div className="between">
        <small className="blue">
          {clock(time)} / {clock(length)}
        </small>
        <small>{segments.length} segments</small>
      </div>
      {tab === "Timeline" && length > 0
        ? tracks.map((track) => (
            <div key={track} className="row trackline">
              <small>{track}</small>
              <div className="fill">
                {segments
                  .filter((s) => s.kind === track)
                  .map((s) => {
                    const t = startTime(s.locator, 0);
                    if (t == null) return null;
                    const end =
                      Number((s.locator as Meta)?.end_ms) / 1000 || t + 1;
                    return (
                      <button
                        key={s.id}
                        title={s.summary}
                        disabled={!online}
                        onClick={() => seek(t)}
                        style={{
                          left: (100 * t) / length + "%",
                          width: Math.max(0.5, (100 * (end - t)) / length) + "%",
                        }}
                      >
                        {s.summary}
                      </button>
                    );
                  })}
                <i
                  style={{
                    left:
                      Math.min(100, Math.max(0, (100 * time) / length)) + "%",
                  }}
                />
              </div>
            </div>
          ))
        : segments.map((s) => {
            const t = startTime(s.locator, 0);
            return (
              <button
                className="nav"
                key={s.id}
                disabled={t == null || !online}
                onClick={() => t != null && seek(t)}
              >
                <small>{t != null && clock(t)}</small>
                <span className="fill truncate">{s.summary}</span>
                <ArrowUpRight />
              </button>
            );
          })}
    </>
  );
}

type OutlineEntry = { title: string; page: number | null; level: number };

function locatorText(locator: unknown): string {
  if (typeof locator === "string") return locator;
  if (locator && typeof locator === "object") {
    const l = locator as Record<string, unknown>;
    const p =
      typeof l.page === "number"
        ? l.page
        : typeof l.page_number === "number"
          ? l.page_number
          : typeof l.page === "string"
            ? l.page
            : null;
    if (p != null) return `page:${p}`;
  }
  return "";
}

function docLabel(locator: unknown): string {
  const raw = locatorText(locator);
  const page = raw.match(/^page:(\d+)/i);
  if (page) return `Page ${page[1]}`;
  const para = raw.match(/^para:(\d+)/i);
  if (para) return `Paragraph ${para[1]}`;
  const line = raw.match(/^line:(\d+)/i);
  if (line) return `Line ${line[1]}`;
  if (/^meta:title/i.test(raw)) return "Title";
  if (/^meta:/i.test(raw))
    return raw.replace(/^meta:/i, "").replace(/[_-]/g, " ");
  return raw ? raw.replace(/[:_]/g, " ") : "Text";
}

function locatorPage(locator: unknown): number | null {
  const raw = locatorText(locator);
  const match = raw.match(/page:(\d+)/i);
  if (match) {
    const n = Number(match[1]);
    return Number.isFinite(n) && n > 0 ? n : null;
  }
  return null;
}

function outlineFromItem(item: Item, info?: Detail): OutlineEntry[] {
  const meta = item.metadata?.outline;
  if (Array.isArray(meta) && meta.length) {
    return meta
      .filter((o): o is Record<string, unknown> => !!o && typeof o === "object")
      .map((o, i) => ({
        title:
          typeof o.title === "string" && o.title.trim()
            ? o.title.trim()
            : `Section ${i + 1}`,
        page:
          typeof o.page === "number" && Number.isFinite(o.page)
            ? o.page
            : null,
        level:
          typeof o.level === "number" && Number.isFinite(o.level)
            ? Math.max(0, o.level)
            : 0,
      }));
  }
  return (info?.segments ?? [])
    .filter((s) => s.kind === "outline")
    .map((s, i) => {
      let level = 0;
      if (
        s.locator &&
        typeof s.locator === "object" &&
        typeof (s.locator as Record<string, unknown>).level === "number"
      )
        level = Math.max(
          0,
          (s.locator as Record<string, number>).level,
        );
      return {
        title: s.summary || `Section ${i + 1}`,
        page: locatorPage(s.locator),
        level,
      };
    });
}

function DocumentsView({
  item,
  info,
  tab,
  page,
  onPageChange,
  onShowPage,
}: {
  item: Item;
  info?: Detail;
  tab: string;
  page: number;
  onPageChange: (p: number) => void;
  onShowPage: () => void;
}) {
  const { notify } = useWorkspace();
  const [filter, setFilter] = useState("");
  const [copied, setCopied] = useState(false);
  const content = (info?.segments ?? []).filter(
    (s) => s.kind !== "name" && s.kind !== "outline",
  );
  const textBlocks = content.filter((s) => s.summary && s.summary.trim());
  const outline = outlineFromItem(item, info);
  const needle = filter.trim().toLowerCase();
  const filtered = needle
    ? textBlocks.filter((s) =>
        (s.summary + " " + docLabel(s.locator)).toLowerCase().includes(needle),
      )
    : textBlocks;

  async function copyAll() {
    const text = textBlocks
      .map((s) => (isPdf(item) ? `${docLabel(s.locator)}\n${s.summary}` : s.summary))
      .join("\n\n");
    if (!text.trim()) {
      notify("Nothing to copy");
      return;
    }
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      notify("Copied document text");
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      notify("Copy unavailable in this host");
    }
  }

  if (tab === "Outline") {
    return (
      <div className="scene doc-scene">
        {outline.length ? (
          <div className="doc-outline" role="navigation" aria-label="Document outline">
            {outline.map((o, i) => (
              <button
                type="button"
                key={i}
                className="doc-outline-item"
                style={{ paddingLeft: 10 + Math.min(o.level, 6) * 16 }}
                disabled={o.page == null}
                title={o.page != null ? `Go to page ${o.page}` : o.title}
                onClick={() => {
                  if (o.page != null) onPageChange(o.page);
                  onShowPage();
                }}
              >
                <BookOpen />
                <span className="doc-outline-title">{o.title}</span>
                {o.page != null && (
                  <span className="doc-outline-page">p. {o.page}</span>
                )}
              </button>
            ))}
          </div>
        ) : (
          <div className="doc-empty">
            No outline or bookmarks in this document
          </div>
        )}
      </div>
    );
  }

  if (tab === "Text") {
    return (
      <div className="scene doc-scene">
        <div className="doc-text-view">
          <div className="doc-text-head">
            <small>
              {filtered.length} {filtered.length === 1 ? "block" : "blocks"}
              {needle && textBlocks.length !== filtered.length
                ? ` of ${textBlocks.length}`
                : ""}
            </small>
            <div className="row" style={{ gap: 8 }}>
              <input
                className="doc-filter-input"
                aria-label="Filter text"
                placeholder="Filter text…"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
              />
              <button
                type="button"
                className="btn"
                onClick={() => void copyAll()}
                disabled={!textBlocks.length}
              >
                {copied ? <Check /> : <Copy />}
                {copied ? "Copied" : "Copy text"}
              </button>
            </div>
          </div>
          {filtered.length ? (
            <div className="doc-text-body">
              <div className="doc-flow">
                {filtered.map((s) => {
                  const pageNo = isPdf(item) ? locatorPage(s.locator) : null;
                  return (
                    <div className="doc-block" key={s.id}>
                      <div className="doc-block-label between">
                        <span>{docLabel(s.locator)}</span>
                        {pageNo != null && available(item) && (
                          <button
                            type="button"
                            className="doc-page-jump"
                            onClick={() => {
                              onPageChange(pageNo);
                              onShowPage();
                            }}
                          >
                            Open page
                          </button>
                        )}
                      </div>
                      <p className="doc-block-text">{s.summary}</p>
                    </div>
                  );
                })}
              </div>
            </div>
          ) : (
            <div className="doc-empty">
              {textBlocks.length
                ? "No text matches this filter."
                : "No readable text was extracted from this document."}
            </div>
          )}
        </div>
      </div>
    );
  }

  if (isPdf(item) && available(item)) {
    return (
      <div className="scene doc-scene">
        <PdfViewer
          item={item}
          page={page}
          onPageChange={onPageChange}
        />
      </div>
    );
  }

  return (
    <div className="scene doc-scene">
      <div className="doc-text-view">
        <div className="doc-text-head">
          <div className="row" style={{ gap: 8, minWidth: 0 }}>
            <FileText />
            <b className="truncate">{item.display_name}</b>
          </div>
          <button
            type="button"
            className="btn"
            onClick={() => void copyAll()}
            disabled={!textBlocks.length}
          >
            {copied ? <Check /> : <Copy />}
            {copied ? "Copied" : "Copy"}
          </button>
        </div>
        {textBlocks.length ? (
          <div className="doc-text-body">
            <div className="doc-flow">
              {textBlocks.map((s) => (
                <div className="doc-block" key={s.id}>
                  <div className="doc-block-label">{docLabel(s.locator)}</div>
                  <p className="doc-block-text">{s.summary}</p>
                </div>
              ))}
            </div>
          </div>
        ) : (
          <div className="doc-empty">
            No readable text was extracted from this document.
          </div>
        )}
      </div>
    </div>
  );
}

export function Media() {
  const { panel, item, info } = useWorkspace();
  const [index, choose] = useState(0);
  const [docPage, setDocPage] = useState(1);
  useEffect(() => {
    setDocPage(1);
  }, [item?.revision_id]);
  const panelTabs = tabs[panel] ?? [];
  const tab = panelTabs[index] ?? panelTabs[0],
    m = item?.metadata ?? {};
  const entries =
    panel === "3D"
      ? index === 2
        ? m.materials
        : (m.scene_hierarchy ?? m.nodes)
      : panel === "Design"
        ? index === 2
          ? m.colors
          : m.layers
        : [];
  return (
    <>
      <div className="tools">
        <SlideTabs
          label={panel + " views"}
          value={tab}
          onChange={(t) => choose(Math.max(0, panelTabs.indexOf(t)))}
          items={panelTabs.map((t) => ({ id: t, label: t }))}
        />
        <span className="fill" />
        <small className="truncate">{item?.display_name}</small>
      </div>
      {item && (
        <div
          className={
            "media fr-arrive" +
            (panel === "Documents"
              ? " media-documents"
              : panel === "Video"
                ? " media-video"
                : "")
          }
        >
          {panel === "Video" ? (
            <Video key={item.revision_id} tab={tab} />
          ) : panel === "Documents" ? (
            <DocumentsView
              key={item.revision_id}
              item={item}
              info={info}
              tab={tab}
              page={docPage}
              onPageChange={setDocPage}
              onShowPage={() => choose(0)}
            />
          ) : (
            <>
              <div className="scene">
                <Preview item={item} wire={tab === "Wireframe"} />
              </div>
              {panel === "3D" ? (
                <>
                  <div className="between">
                    <b>{index === 2 ? "Materials" : "Scene hierarchy"}</b>
                    <small>
                      {describe(m.triangle_count ?? m.triangles ?? "—")}{" "}
                      triangles · Bounds {describe(m.bounds ?? "—")}
                    </small>
                  </div>
                  <Tree nodes={entries} />
                  <small>
                    Texture dependencies ·{" "}
                    {describe(
                      m.textures ??
                        m.texture_dependencies ??
                        info?.outgoing.map((e) => e.peer_display) ??
                        [],
                    )}
                  </small>
                </>
              ) : (
                Array.isArray(entries) &&
                entries.map((entry, i) => (
                  <div key={i} className="nav">
                    <Eye />
                    {describe(entry?.name ?? entry)}
                  </div>
                ))
              )}
            </>
          )}
        </div>
      )}
    </>
  );
}
