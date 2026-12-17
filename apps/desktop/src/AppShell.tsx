import { useState, useEffect, useRef } from "react";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  AudioLines,
  Blocks,
  Box,
  ChevronDown,
  ChevronRight,
  Database,
  File,
  FileText,
  Film,
  Folder,
  FolderOpen,
  FolderPlus,
  HardDrive,
  Info,
  Layers,
  LayoutGrid,
  Search,
  Settings,
  Sliders,
  SlidersHorizontal,
  Waypoints,
  X,
} from "lucide-react";
import {
  panels,
  topPanelOf,
  useStore,
  Workspace,
  useWorkspace,
  size,
  type Panel,
  type TopPanel,
  type StorageSection,
  type SettingsSection,
} from "./store";
import { Library } from "./Library";
import { Inspector } from "./Inspector";
import { Launcher } from "./Launcher";
import { Links, useDecisions } from "./Links";
import { Indexing } from "./Indexing";
import { Extensions } from "./Panels";
import { SideHead } from "./fridae/SideHead";
import { useNavSlide } from "./fridae/slide";
import { SlideTabs } from "./fridae/SlideTabs";
import { Grow } from "./fridae/MorphPane";
import { SideDrawer } from "./fridae/SideDrawer";
import { FridaeSendButton } from "./fridae/Controls";

const mediaPanels: { panel: Panel; label: string; Icon: typeof LayoutGrid }[] = [
  { panel: "Library", label: "Library", Icon: LayoutGrid },
  { panel: "Audio", label: "Audio", Icon: AudioLines },
  { panel: "Video", label: "Video", Icon: Film },
  { panel: "3D", label: "3D", Icon: Box },
  { panel: "Design", label: "Design", Icon: Layers },
  { panel: "Documents", label: "Documents", Icon: FileText },
];

const settingsNav: {
  id: SettingsSection;
  label: string;
  Icon: typeof Settings;
}[] = [
  { id: "readers", label: "Readers & Connections", Icon: Blocks },
  { id: "general", label: "General", Icon: Sliders },
  { id: "about", label: "About", Icon: Info },
];

function Sidebar({ launch }: { launch: () => void }) {
  const w = useWorkspace();
  const {
    panel,
    go,
    roots,
    scope,
    results,
    search,
    selection,
    status,
    loading,
    history,
    future,
    back,
    forward,
    catalogSummary,
  } = w;
  const top = topPanelOf(panel);
  const [expanded, expand] = useState("");
  const navListRef = useRef<HTMLDivElement>(null);
  const navHiRef = useRef<HTMLSpanElement>(null);

  const linkedAssets = catalogSummary.filter((i) => i.link_count > 0);
  const focusedLinkId =
    selection || linkedAssets[0]?.revision_id || catalogSummary[0]?.revision_id || "";

  const activeNavKey =
    top === "library"
      ? panel
      : top === "links"
        ? "link-" + focusedLinkId
        : top === "storage"
          ? "st-" + w.storageSection
          : "set-" + w.settingsSection;

  useNavSlide(navListRef, navHiRef, ".nav.sel", activeNavKey, top + "|" + expanded);

  const isIndexingActive =
    loading ||
    (!!status && !status.indexing.paused && status.indexing.percent < 100);

  const totalBytes = catalogSummary.reduce((acc, i) => acc + i.size_bytes, 0);
  const onlineCount = roots.filter((r) => r.online).length;
  const attentionCount = status?.indexing.attention.length ?? 0;

  function switchTopPanel(next: TopPanel) {
    if (next === "library") {
      if (top !== "library") go("Library", "", "", scope);
    } else if (next === "links") {
      go("Links", focusedLinkId);
    } else if (next === "storage") {
      w.setStorageSection("overview");
      go("Indexing", "", "", scope);
    } else if (next === "settings") {
      go("Extensions", "", "", scope);
    }
  }

  return (
    <nav className="side">
      <SideHead
        canBack={history.length > 0}
        canForward={future.length > 0}
        onBack={back}
        onForward={forward}
        busy={isIndexingActive}
        paused={status?.indexing.paused}
        onBrandClick={() => switchTopPanel("library")}
      />

      {top === "library" && (
        <div className="sb-morph">
          <button type="button" className="sb-morph-btn" onClick={launch}>
            <Search />
            <span className="fill">Quick search</span>
            <kbd>Ctrl K</kbd>
          </button>
        </div>
      )}

      {top === "links" && (
        <div className="sb-morph">
          <div className="sb-input-box">
            <Search />
            <input
              aria-label="Filter links"
              placeholder="Filter links…"
              value={w.linksQuery}
              onChange={(e) => w.setLinksQuery(e.target.value)}
            />
            {w.linksQuery && (
              <button
                type="button"
                aria-label="Clear filter"
                onClick={() => w.setLinksQuery("")}
              >
                <X style={{ width: 13, height: 13 }} />
              </button>
            )}
          </div>
        </div>
      )}

      <div className="side-list fill" ref={navListRef}>
        <span className="slide-hi side-hi" ref={navHiRef} aria-hidden="true" />

        {top === "library" && (
          <>
            <div className="group">Media</div>
            {mediaPanels.map(({ panel: p, label, Icon }) => (
              <button
                key={p}
                data-k={p}
                className={"nav " + (panel === p ? "sel" : "")}
                onClick={() => go(p, "")}
              >
                <Icon />
                <span className="fill">{label}</span>
              </button>
            ))}

            <div className="group group-row">
              <span>Folders</span>
              <button
                type="button"
                className="fr-icon"
                style={{ width: 22, height: 22 }}
                title="Add local folder"
                aria-label="Add local folder"
                onClick={async () => {
                  const handled = await w.pickLocalFolder();
                  if (!handled) switchTopPanel("storage");
                }}
              >
                <FolderPlus style={{ width: 13, height: 13 }} />
              </button>
            </div>
            {!roots.length && (
              <button
                type="button"
                className="nav"
                onClick={async () => {
                  const handled = await w.pickLocalFolder();
                  if (!handled) switchTopPanel("storage");
                }}
              >
                <FolderPlus />
                <span className="fill">Add a folder…</span>
              </button>
            )}
            {roots.map((r) => {
              const sourceItems = results.items.length
                ? results.items
                : catalogSummary;
              const folders = [
                ...new Set(
                  sourceItems
                    .filter((i) => i.root_id === r.id && i.relpath.includes("/"))
                    .map((i) => i.relpath.split("/")[0]),
                ),
              ];
              const show = expanded === r.id;
              return (
                <div key={r.id}>
                  <button
                    className="nav"
                    onClick={() => {
                      expand(show ? "" : r.id);
                      go("Library", "", "", r.id);
                    }}
                  >
                    {show ? <FolderOpen /> : <Folder />}
                    <span className="fill truncate">{r.label}</span>
                    {show ? <ChevronDown /> : <ChevronRight />}
                  </button>
                  <Grow open={show && folders.length > 0}>
                    <div>
                      {folders.map((folder) => (
                        <button
                          className="nav nested"
                          key={folder}
                          onClick={() => search("", { folder }, r.id)}
                        >
                          {folder}
                        </button>
                      ))}
                    </div>
                  </Grow>
                </div>
              );
            })}
          </>
        )}

        {top === "links" && (
          <>
            <div className="group">Linked Files</div>
            {linkedAssets
              .filter(
                (a) =>
                  !w.linksQuery.trim() ||
                  a.display_name
                    .toLowerCase()
                    .includes(w.linksQuery.trim().toLowerCase()),
              )
              .map((asset) => {
                const active = focusedLinkId === asset.revision_id;
                return (
                  <button
                    key={asset.revision_id}
                    data-k={"link-" + asset.revision_id}
                    className={"nav " + (active ? "sel" : "")}
                    onClick={() => go("Links", asset.revision_id)}
                  >
                    <File />
                    <span className="fill truncate">{asset.display_name}</span>
                    <small>{asset.link_count}</small>
                  </button>
                );
              })}
            {!linkedAssets.length && (
              <small style={{ padding: "8px 10px" }}>No linked files yet</small>
            )}
          </>
        )}

        {top === "storage" && (
          <>
            <div className="group">Storage &amp; Indexing</div>
            {(
              [
                ["overview", "Overview", Database],
                ...(attentionCount > 0
                  ? ([
                      ["attention", "Needs Attention", AlertTriangle],
                    ] as [StorageSection, string, typeof Database][])
                  : []),
              ] as [StorageSection, string, typeof Database][]
            ).map(([id, label, Icon]) => (
              <button
                key={id}
                data-k={"st-" + id}
                className={"nav " + (w.storageSection === id ? "sel" : "")}
                onClick={() => w.setStorageSection(id)}
              >
                <Icon />
                <span className="fill">{label}</span>
                {id === "attention" && (
                  <small style={{ color: "var(--warn)" }}>
                    {attentionCount}
                  </small>
                )}
                {id === "overview" && status && (
                  <small>{status.indexing.percent}%</small>
                )}
              </button>
            ))}

            <div className="group">Drives</div>
            {roots.map((r) => (
              <div
                key={r.id}
                className="nav"
                style={{ cursor: "default", pointerEvents: "none" }}
              >
                <HardDrive />
                <span className="fill truncate">{r.label}</span>
                {r.online ? (
                  <i className="dot" title="Online" />
                ) : (
                  <small style={{ color: "var(--warn)" }}>Offline</small>
                )}
              </div>
            ))}

            <span className="fill" />
            <div className="side-footprint">
              <div className="between">
                <span>Indexed</span>
                <b>{status?.indexing.scanned ?? catalogSummary.length} files</b>
              </div>
              <div className="between">
                <span>Online</span>
                <b>
                  {onlineCount} / {roots.length} drives
                </b>
              </div>
              <div className="between">
                <span>Size</span>
                <b>{size({ size_bytes: totalBytes })}</b>
              </div>
            </div>
          </>
        )}

        {top === "settings" && (
          <>
            <div className="group">Settings</div>
            {settingsNav.map(({ id, label, Icon }) => (
              <button
                key={id}
                data-k={"set-" + id}
                className={"nav " + (w.settingsSection === id ? "sel" : "")}
                onClick={() => w.setSettingsSection(id)}
              >
                <Icon />
                <span className="fill">{label}</span>
              </button>
            ))}
          </>
        )}
      </div>

      {(() => {
        const u = status?.update;
        const ready = u?.status === "ready";
        const busy = u?.status === "downloading";
        if (!ready && !busy) return null;
        return (
          <button
            type="button"
            className={"upd-pill" + (busy ? " busy" : "")}
            id="b-update"
            title={
              ready
                ? `Motif v${u?.latest || ""}${u?.notes ? `\n\n${u.notes}` : ""}`
                : undefined
            }
            disabled={!ready}
            onClick={() => {
              if (ready) void w.updateAction("install");
            }}
          >
            {ready
              ? "Restart to update"
              : `Updating ${Math.round((u?.progress || 0) * 100)}%`}
          </button>
        );
      })()}

      <div className="dock">
        <SlideTabs
          cls="dock-tabs"
          label="Panels"
          value={top}
          onChange={switchTopPanel}
          items={[
            {
              id: "library",
              label: <LayoutGrid />,
              say: "Go to Library",
              title: "Library",
            },
            {
              id: "links",
              label: <Waypoints />,
              say: "Go to Links",
              title: "Links",
            },
            {
              id: "storage",
              label: <Database />,
              say: "Go to Storage",
              title: "Storage & Indexing",
            },
            {
              id: "settings",
              label: <Settings />,
              say: "Go to Settings",
              title: "Settings",
            },
          ]}
        />
      </div>
    </nav>
  );
}

function Field() {
  const { query, filters, scope, roots, search, results } = useWorkspace();
  const [q, type] = useState(query),
    [show, toggle] = useState(false);
  useEffect(() => type(query), [query]);
  const hasActiveFilters = !!(
    filters.linked ||
    filters.folder ||
    results.chips?.length
  );
  return (
    <form
      className="field fr-composer"
      onSubmit={(e) => {
        e.preventDefault();
        search(q, { ...filters, similar: undefined });
        if (q.trim()) toggle(true);
      }}
    >
      <div className="composer-main">
        <label className="tap composer-scope" title="Filter by location">
          <Folder />
          <select
            aria-label="Scope"
            value={scope}
            onChange={(e) => search(q, filters, e.target.value)}
          >
            <option value="">All</option>
            {roots.map((r) => (
              <option key={r.id} value={r.id}>
                {r.label}
              </option>
            ))}
          </select>
          <ChevronDown style={{ width: 13, height: 13, opacity: 0.7 }} />
        </label>
        <input
          className="fill"
          value={q}
          onChange={(e) => type(e.target.value)}
          aria-label="Search catalog"
          placeholder="Search by name, description or example..."
        />
        <button
          type="button"
          className={"fr-icon " + (show || hasActiveFilters ? "on-filter" : "")}
          aria-label="Filters"
          title="Filters"
          onClick={() => toggle(!show)}
        >
          <SlidersHorizontal />
        </button>
        <FridaeSendButton label="Search" />
      </div>
      <Grow open={show}>
        <div className="row chips">
          <button
            type="button"
            className={"tap " + (filters.linked ? "sel" : "")}
            onClick={() => search(q, { ...filters, linked: !filters.linked })}
          >
            <Waypoints />
            Linked only
          </button>
          {results.chips?.map((chip, i) => (
            <button
              type="button"
              key={i}
              className="tap sel"
              onClick={() => search(query.replace(chip.raw, "").trim())}
            >
              {chip.label}
              <X />
            </button>
          ))}
          {!results.chips?.length && <small>Try bpm:85-95 or key:Dm</small>}
          {!!results.excluded_unknown_bpm && (
            <small>{results.excluded_unknown_bpm} unknown BPM excluded</small>
          )}
          {(q || hasActiveFilters) && (
            <button
              type="button"
              className="tap"
              onClick={() => {
                type("");
                search("", {});
                toggle(false);
              }}
            >
              Clear
            </button>
          )}
        </div>
      </Grow>
    </form>
  );
}

function LiveSyncPulse() {
  const [state, setState] = useState<"idle" | "synced" | "reconnecting">(
    "idle",
  );
  useEffect(() => {
    const hot = import.meta.hot;
    if (!hot) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const onUpdate = () => {
      setState("synced");
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => setState("idle"), 2000);
    };
    const onDisconnect = () => setState("reconnecting");
    const onConnect = () => setState("idle");
    hot.on("vite:afterUpdate", onUpdate);
    hot.on("vite:ws:disconnect", onDisconnect);
    hot.on("vite:ws:connect", onConnect);
    return () => {
      if (timer) clearTimeout(timer);
      hot.off("vite:afterUpdate", onUpdate);
      hot.off("vite:ws:disconnect", onDisconnect);
      hot.off("vite:ws:connect", onConnect);
    };
  }, []);
  if (!import.meta.hot || state === "idle") return null;
  return (
    <span className={"row sync-pill " + state}>
      <span
        className="dot"
        style={{
          background: state === "reconnecting" ? "#e5a23c" : "#7ce0a3",
        }}
      />
      <span>{state === "reconnecting" ? "Reconnecting…" : "Synced"}</span>
    </span>
  );
}

function App() {
  const w = useWorkspace(),
    decision = useDecisions();
  const [modal, launch] = useState(false),
    [compactNav, setCompactNav] = useState(innerWidth < 900);
  const {
    panel,
    go,
    selection,
    roots,
    scope,
    inspectorOpen,
    open,
    back,
    forward,
    history,
    future,
  } = w;
  const top = topPanelOf(panel);
  const showInspector = top === "library" || top === "links";
  const headerTitle =
    panel === "Indexing"
      ? "Storage"
      : panel === "Extensions"
        ? "Settings"
        : panel;

  useEffect(() => {
    function keys(e: KeyboardEvent) {
      if (
        (e.ctrlKey || e.metaKey) &&
        (e.key.toLowerCase() === "k" || e.code === "Space")
      ) {
        e.preventDefault();
        launch(true);
      }
      if (
        !modal &&
        e.key === "/" &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey &&
        !(
          document.activeElement instanceof HTMLInputElement ||
          document.activeElement instanceof HTMLTextAreaElement
        )
      ) {
        e.preventDefault();
        launch(true);
      }
      if (!modal && e.altKey && e.key === "ArrowLeft") {
        e.preventDefault();
        back();
      }
      if (!modal && e.altKey && e.key === "ArrowRight") {
        e.preventDefault();
        forward();
      }
      if (e.key === "Escape" && !modal) {
        if (innerWidth < 1120) open(false);
      }
    }
    window.addEventListener("keydown", keys);
    return () => window.removeEventListener("keydown", keys);
  });
  useEffect(() => {
    const media = matchMedia("(min-width: 1120px)");
    const resize = () => open(media.matches);
    media.addEventListener("change", resize);
    return () => media.removeEventListener("change", resize);
  }, [open]);
  useEffect(() => {
    const media = matchMedia("(max-width: 899px)");
    const onChange = () => setCompactNav(media.matches);
    onChange();
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, []);

  const linkCount = w.info
    ? w.info.incoming.length + w.info.outgoing.length
    : 0;

  return (
    <>
      <Sidebar launch={() => launch(true)} />
      <main>
        <header className="bar" data-tauri-drag-region>
          {compactNav && (
            <span className="row" style={{ gap: 2 }}>
              <button
                className="fr-icon sh-btn"
                aria-label="Back"
                title="Back"
                disabled={!history.length}
                onClick={back}
              >
                <ArrowLeft />
              </button>
              <button
                className="fr-icon sh-btn"
                aria-label="Forward"
                title="Forward"
                disabled={!future.length}
                onClick={forward}
              >
                <ArrowRight />
              </button>
            </span>
          )}
          <strong>{headerTitle}</strong>
          <select
            aria-label="Panel"
            value={panel}
            onChange={(e) =>
              go(
                e.target.value as Panel,
                e.target.value === "Links" ? selection : "",
              )
            }
          >
            {panels.map((p) => (
              <option key={p} value={p}>
                {p === "Indexing"
                  ? "Storage"
                  : p === "Extensions"
                    ? "Settings"
                    : p}
              </option>
            ))}
          </select>
          {scope && top === "library" && (
            <button
              className="row muted bar-crumb"
              onClick={() => go("Library", "", "", "")}
            >
              <ChevronRight />
              {roots.find((r) => r.id === scope)?.label}
            </button>
          )}
          <span className="fill" data-tauri-drag-region />
          <LiveSyncPulse />
        </header>
        <div className="section">
          <div className="body">
            {w.disconnected && (
              <button className="btn" onClick={w.reload}>
                Catalog unavailable · Retry
              </button>
            )}
            {panel === "Indexing" ? (
              <Indexing />
            ) : panel === "Extensions" ? (
              <Extensions />
            ) : panel === "Links" ? (
              <Links key={selection} decision={decision} />
            ) : (
              <Library key={panel} />
            )}
            {top === "library" && <Field />}
          </div>
          {showInspector && (
            <SideDrawer
              open={inspectorOpen}
              onToggle={open}
              width={304}
              badge={linkCount}
              label="Inspector"
            >
              {inspectorOpen && <Inspector />}
            </SideDrawer>
          )}
        </div>
      </main>
      {modal && <Launcher close={() => launch(false)} />}
      {decision.queued ? (
        <button className="toast btn" onClick={() => decision.set(undefined)}>
          Link {decision.queued.decision} · Undo
        </button>
      ) : (
        w.message && (
          <button className="toast btn" onClick={() => w.notify("")}>
            {w.message}
            <X />
          </button>
        )
      )}
    </>
  );
}

export function Root() {
  const store = useStore();
  return (
    <Workspace.Provider value={store}>
      <App />
    </Workspace.Provider>
  );
}
