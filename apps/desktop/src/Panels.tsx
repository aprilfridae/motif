import { useState, useRef } from "react";
import {
  Blocks,
  Box,
  ChevronDown,
  ChevronRight,
  Eye,
  FileText,
  ArrowUpRight,
  Plug,
} from "lucide-react";
import { clock, describe, preview, useWorkspace, type Meta } from "./store";
import { Preview } from "./Library";
import { startTime } from "./Audio";
import { SlideTabs } from "./fridae/SlideTabs";
import { Grow } from "./fridae/MorphPane";
import { FridaeSwitch } from "./fridae/Controls";
import { MotifLogo } from "./fridae/MotifBrand";

export function Extensions() {
  const { status, settingsSection, roots } = useWorkspace();
  const [openIdx, setOpenIdx] = useState<number | null>(null);
  const [autoInspect, setAutoInspect] = useState(true);
  const [watchLive, setWatchLive] = useState(true);
  const [blenderReceipts, setBlenderReceipts] = useState(true);
  const [mcpBridge, setMcpBridge] = useState(true);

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
            <b>About</b>
          </div>
          <div className="line">
            <div className="row" style={{ gap: 12, marginBottom: 10 }}>
              <MotifLogo size={28} />
              <div>
                <b>motif</b>
                <small style={{ marginTop: 2 }}>
                  Local-first creative catalog &amp; provenance tracker
                </small>
              </div>
            </div>
            <small>
              Rust + SQLite WAL/FTS5 + AVX2 audio DSP · {roots.length} indexed{" "}
              {roots.length === 1 ? "location" : "locations"}
            </small>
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
  const [failed, fail] = useState(false);
  const [time, tick] = useState(0),
    [length, set] = useState(Number(item?.metadata.duration_ms || 0) / 1000);
  if (!item) return null;
  const src = preview(item);
  const segments =
    info?.segments.filter(
      (s) =>
        tab === "Timeline" ||
        (tab === "Shots"
          ? /shot|scene|clip/
          : tab === "Transcript"
            ? /speech|transcript|word/
            : /ocr|screen/
        ).test(s.kind),
    ) ?? [];
  const tracks = [...new Set(segments.map((s) => s.kind))];
  function seek(t: number) {
    if (video.current) video.current.currentTime = t;
  }
  return (
    <>
      <div className="scene">
        {src &&
        !failed &&
        !/^(data:image)|\.(jpg|png|webp|jpeg)($|\?)/i.test(src) ? (
          <video
            onError={() => fail(true)}
            ref={video}
            controls
            src={src}
            onTimeUpdate={(e) => tick(e.currentTarget.currentTime)}
            onLoadedMetadata={(e) => set(e.currentTarget.duration)}
          />
        ) : (
          <Preview item={item} />
        )}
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
                        onClick={() => seek(t)}
                        style={{
                          left: (100 * t) / length + "%",
                          width: (100 * (end - t)) / length + "%",
                        }}
                      >
                        {s.summary}
                      </button>
                    );
                  })}
                <i style={{ left: (100 * time) / length + "%" }} />
              </div>
            </div>
          ))
        : segments.map((s) => {
            const t = startTime(s.locator, 0);
            return (
              <button
                className="nav"
                key={s.id}
                disabled={t == null || !src}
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

export function Media() {
  const { panel, item, info } = useWorkspace();
  const [index, choose] = useState(0);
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
        : info?.segments
            .filter((s) => tab !== "Outline" || /heading|outline/.test(s.kind))
            .map((s) => s.summary);
  const src = item && preview(item);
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
        <div className="media fr-arrive">
          {panel === "Video" ? (
            <Video key={item.revision_id} tab={tab} />
          ) : (
            <>
              <div className="scene">
                {panel === "Documents" && (index || !src) ? (
                  <article>
                    <FileText /> <b>{item.display_name}</b>
                    <p>
                      {describe(
                        (index !== 2 && m.text) ||
                          (Array.isArray(entries) ? entries.join("\n") : ""),
                      )}
                    </p>
                  </article>
                ) : (
                  <Preview item={item} wire={tab === "Wireframe"} />
                )}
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
