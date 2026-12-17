import { useState } from "react";
import {
  File,
  FolderOpen,
  ChevronRight,
  ChevronDown,
  Waypoints,
  ScanSearch,
  ExternalLink,
  X,
} from "lucide-react";
import {
  useWorkspace,
  isAudio,
  isPdf,
  isVideo,
  available,
  size,
  describe,
  preview,
  audioUrl,
  videoUrl,
  fileUrl,
  type Edge,
} from "./store";
import { Preview } from "./Library";
import { VideoPlayer } from "./VideoPlayer";
import { startTime } from "./Audio";
import { Grow } from "./fridae/MorphPane";
import { MotifMetaballLoader } from "./fridae/MotifBrand";

export function Inspector() {
  const { item, info, open, roots, go, audio, notify, selection } =
    useWorkspace();
  const [histOpen, setHistOpen] = useState(false);

  const header = (
    <div className="between">
      <b>Inspector</b>
      <button
        className="fr-icon"
        aria-label="Close inspector"
        onClick={() => open(false)}
      >
        <X />
      </button>
    </div>
  );

  if (!item)
    return (
      <aside className="panel">
        {header}
        {selection ? (
          <div className="loading-stage" style={{ padding: "36px 12px" }}>
            <MotifMetaballLoader size={36} active label="Loading details" />
            <span>Loading details…</span>
          </div>
        ) : (
          <small>Select a file to inspect</small>
        )}
      </aside>
    );

  const a = item.audio,
    online = available(item),
    root = roots.find((r) => r.id === item.root_id);
  const meta: Record<string, unknown> = a
    ? {
        Tempo: a.bpm && a.bpm + " BPM",
        Key: a.key,
        "Sample rate": a.sample_rate / 1000 + " kHz",
        "Bit depth": a.bit_depth + " bit",
        Channels: a.channels,
        Loudness:
          a.loudness_lufs != null
            ? Number(a.loudness_lufs).toFixed(1) + " LUFS"
            : null,
      }
    : {};
  Object.assign(meta, item.metadata, {
    Location: item.root_label,
    Path: item.relpath,
  });

  async function file(reveal: boolean) {
    if (!item || !online) return;
    const sep = root?.mount_path?.includes("\\") ? "\\" : "/";
    const path =
      (root?.mount_path || "") + sep + item.relpath.replaceAll("/", sep);
    try {
      if ("__TAURI_INTERNALS__" in window && root) {
        const opener = await import("@tauri-apps/plugin-opener");
        if (reveal) await opener.revealItemInDir(path);
        else await opener.openPath(path);
      } else if (reveal) {
        await navigator.clipboard.writeText(path);
        notify("Desktop required to reveal · Copied path");
      } else {
        const src = isAudio(item)
          ? audioUrl(item)
          : isVideo(item)
            ? preview(item) || videoUrl(item)
            : isPdf(item)
              ? preview(item) || fileUrl(item)
              : preview(item);
        if (src && /^https?:/.test(new URL(src, location.href).protocol))
          window.open(src, "_blank", "noopener");
        else notify("Open this file in Motif desktop");
      }
    } catch {
      notify("Unable to access this path from the current host");
    }
  }

  function group(title: string, edges: Edge[]) {
    if (!edges.length) return null;
    return (
      <section>
        <div className="group">{title}</div>
        {edges.map((e) => (
          <button
            className="nav edge"
            key={e.id}
            disabled={!e.peer_revision_id || !e.peer_resolved}
            title={describe(e.evidence)}
            onClick={() =>
              go(
                e.peer_kind === "audio" ? "Audio" : "Library",
                e.peer_revision_id,
              )
            }
          >
            <File />
            <span className="fill truncate">
              {e.peer_display || e.raw_ref}
              <small>
                {e.verb} · {e.status}
                {!e.peer_resolved
                  ? " · Missing (unresolved)"
                  : !e.peer_online
                    ? " · Offline"
                    : ""}
              </small>
            </span>
            <ChevronRight />
          </button>
        ))}
      </section>
    );
  }

  return (
    <aside className="panel fr-arrive">
      {header}
      <div className="details">
        {isVideo(item) && online ? (
          <div className="inspector-video">
            <VideoPlayer item={item} compact />
          </div>
        ) : (
          <Preview item={item} />
        )}
        <div className="between">
          <h2>{item.display_name}</h2>
          <button
            className="fr-icon"
            title="Open file"
            aria-label="Open file"
            disabled={!online}
            onClick={() => file(false)}
          >
            <ExternalLink />
          </button>
        </div>
        <small>
          {item.kind} · {size(item)}
        </small>
        {!online && (
          <p className="offline-banner">
            {item.availability === "missing" ? "File missing" : "Drive offline"}
          </p>
        )}
        <dl>
          {Object.entries(meta)
            .filter(([, v]) => v != null && typeof v !== "object")
            .map(([k, v]) => (
              <div className="between" key={k}>
                <dt>{k.replaceAll("_", " ")}</dt>
                <dd>{describe(v)}</dd>
              </div>
            ))}
        </dl>
        {item.audio?.acoustic_tags && item.audio.acoustic_tags.length > 0 && (
          <section>
            <div className="group">Sound character</div>
            <div className="tag-row">
              {item.audio.acoustic_tags.map((tag) => (
                <span key={tag} className="tag-pill">
                  {tag}
                </span>
              ))}
            </div>
          </section>
        )}
        {Array.isArray(meta.palette) && meta.palette.length > 0 && (
          <section>
            <div className="group">Color palette</div>
            <div className="swatch-row">
              {(meta.palette as string[]).slice(0, 5).map((hex) => (
                <span key={hex} className="swatch-pill" title={hex}>
                  <i style={{ background: hex }} />
                  {hex}
                </span>
              ))}
            </div>
          </section>
        )}
        {Array.isArray(meta.layers) && meta.layers.length > 0 && (
          <section>
            <div className="group">Layers ({meta.layers.length})</div>
            <div className="tag-row">
              {(meta.layers as { name: string; visible?: boolean }[])
                .slice(0, 12)
                .map((l, idx) => (
                  <span
                    key={idx}
                    className="tag-pill"
                    style={{ opacity: l.visible === false ? 0.45 : 1 }}
                  >
                    {l.name}
                  </span>
                ))}
            </div>
          </section>
        )}
        {item.why?.map((reason) => (
          <small key={reason}>{reason} </small>
        ))}
        {info && (
          <>
            {isAudio(item) && info.segments.length > 0 && (
              <section>
                <div className="group">Lyrics &amp; segments</div>
                {info.segments.map((s) => {
                  const t = startTime(s.locator);
                  return (
                    <button
                      className="nav"
                      key={s.id}
                      disabled={!online || t == null}
                      onClick={() => {
                        if (audio.current && t != null) {
                          audio.current.currentTime = t;
                          audio.current
                            .play()
                            .catch(() => notify("Preview unavailable"));
                        }
                      }}
                    >
                      {s.summary}
                    </button>
                  );
                })}
              </section>
            )}
            {group("Used in", info.incoming)}
            {group(
              ["3d", "model", "project"].includes(item.kind) ||
                /gltf|glb|flp/i.test(item.ext)
                ? "Dependencies"
                : "Linked files",
              info.outgoing,
            )}
            {!info.incoming.length && !info.outgoing.length && (
              <small>No linked files</small>
            )}
            {info.path_history.length > 0 && (
              <section>
                <button
                  type="button"
                  className="nav"
                  onClick={() => setHistOpen(!histOpen)}
                >
                  {histOpen ? <ChevronDown /> : <ChevronRight />}
                  <span className="fill">Path history</span>
                  <small>{info.path_history.length}</small>
                </button>
                <Grow open={histOpen}>
                  <div style={{ padding: "4px 6px" }}>
                    {info.path_history.map((p, i) => (
                      <small
                        key={i}
                        style={{ display: "block", margin: "4px 0" }}
                      >
                        {describe(p.old_relpath)} → {describe(p.new_relpath)}
                      </small>
                    ))}
                  </div>
                </Grow>
              </section>
            )}
          </>
        )}
      </div>
      <div className="inspector-acts">
        <button className="btn" onClick={() => go("Links", selection)}>
          <Waypoints />
          Show relationships
        </button>
        {isAudio(item) && (
          <button
            className="btn"
            onClick={() => go("Audio", selection, selection)}
          >
            <ScanSearch />
            Find similar
          </button>
        )}
        <button className="btn" disabled={!online} onClick={() => file(true)}>
          <FolderOpen />
          Reveal in folder
        </button>
      </div>
    </aside>
  );
}
