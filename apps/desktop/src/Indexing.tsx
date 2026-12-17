import { useEffect, useState } from "react";
import {
  FolderPlus,
  HardDrive,
  Pause,
  Play,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { describe, size, useWorkspace } from "./store";
import { MotifMetaballLoader } from "./fridae/MotifBrand";
import { FridaeSwitch } from "./fridae/Controls";
import { Grow } from "./fridae/MorphPane";

const kindBuckets = [
  { key: "audio", label: "Audio", color: "#8cb9ff" },
  { key: "3d", label: "3D", color: "#9b8cf0" },
  { key: "design", label: "Design", color: "#3fbf8f" },
  { key: "video", label: "Video", color: "#5aa9e6" },
  { key: "project", label: "Projects", color: "#e0a43a" },
  { key: "other", label: "Other", color: "#7c7c85" },
];

export function Indexing() {
  const {
    roots,
    status,
    post,
    storageSection,
    catalogSummary,
    suggestions,
    enrolling,
    enrollFolder,
    pickLocalFolder,
    removeFolder,
  } = useWorkspace();
  const x = status?.indexing;
  const [scanning, setScanning] = useState(false);
  const [previewMotion, setPreviewMotion] = useState(false);
  const [showAdd, setShowAdd] = useState(false);
  const [folderPath, setFolderPath] = useState("");
  const [folderLabel, setFolderLabel] = useState("");

  useEffect(() => {
    if (!scanning) return;
    const t = setTimeout(() => setScanning(false), 3200);
    return () => clearTimeout(t);
  }, [scanning]);

  const activeMotion =
    !!enrolling ||
    (!!x && !x.paused && (x.percent < 100 || scanning || previewMotion));

  function triggerScan() {
    setScanning(true);
    void post("roots/scan", {});
  }

  async function enrollPath(mount_path: string, label?: string) {
    setScanning(true);
    const ok = await enrollFolder(mount_path, label);
    if (ok) {
      setFolderPath("");
      setFolderLabel("");
      setShowAdd(false);
    }
  }

  async function pickFolder() {
    const handled = await pickLocalFolder();
    if (!handled) setShowAdd(!showAdd);
  }

  const attentionOnly = storageSection === "attention";

  const bucketTotals = kindBuckets.map((b) => {
    const items = catalogSummary.filter((i) => {
      const k = i.kind.toLowerCase();
      if (b.key === "design") return k === "design" || k === "image";
      if (b.key === "other")
        return !["audio", "3d", "design", "image", "video", "project"].includes(
          k,
        );
      return k === b.key;
    });
    const bytes = items.reduce((acc, i) => acc + i.size_bytes, 0);
    return { ...b, count: items.length, bytes };
  });
  const totalBytes = Math.max(
    1,
    bucketTotals.reduce((acc, b) => acc + b.bytes, 0),
  );
  const totalCount = Math.max(
    1,
    bucketTotals.reduce((acc, b) => acc + b.count, 0),
  );

  return (
    <div className="settings fr-enter">
      <div className="tools">
        <b>{attentionOnly ? "Needs Attention" : "Storage & Indexing"}</b>
        <span className="fill" />
        <button className="btn" onClick={pickFolder}>
          <FolderPlus />
          Add folder
        </button>
        <button className="btn" onClick={triggerScan}>
          <RefreshCw />
          Rescan
        </button>
        {x && (
          <button
            className="btn"
            onClick={() => post("indexing/pause", { paused: !x.paused })}
          >
            {x.paused ? (
              <>
                <Play />
                Resume
              </>
            ) : (
              <>
                <Pause />
                Pause
              </>
            )}
          </button>
        )}
      </div>

      <Grow open={showAdd}>
        <form
          className="row filter"
          onSubmit={(e) => {
            e.preventDefault();
            void enrollPath(folderPath, folderLabel);
          }}
        >
          <input
            className="fill"
            aria-label="Folder path"
            placeholder="/path/to/samples or C:\\Users\\...\\Projects"
            value={folderPath}
            onChange={(e) => setFolderPath(e.target.value)}
          />
          <input
            style={{ width: 150 }}
            aria-label="Folder label"
            placeholder="Label (optional)"
            value={folderLabel}
            onChange={(e) => setFolderLabel(e.target.value)}
          />
          <button className="btn btn-primary" type="submit">
            Index
          </button>
        </form>
      </Grow>

      {x && !attentionOnly && (
        <>
          <div className="idx-hero">
            <button
              type="button"
              className="idx-stage"
              onClick={() => setPreviewMotion(!previewMotion)}
              title="Click to toggle indexing animation preview"
            >
              <MotifMetaballLoader
                size={66}
                active={activeMotion}
                paused={x.paused}
                label={
                  x.paused
                    ? "Indexing paused"
                    : activeMotion
                      ? "Indexing active"
                      : "Catalog up to date"
                }
              />
            </button>
            <div className="fill">
              <div className="between">
                <b>
                  {x.paused
                    ? "Paused"
                    : activeMotion
                      ? "Indexing"
                      : "Up to date"}
                </b>
                <small style={{ fontFamily: "var(--mono)" }}>{x.percent}%</small>
              </div>
              <div className="idx-bar" aria-hidden="true">
                <i
                  style={{
                    width: `${Math.max(4, Math.min(100, x.percent))}%`,
                  }}
                />
              </div>
              <small>
                {x.scanned.toLocaleString()} of {x.total.toLocaleString()} files
                indexed
              </small>
            </div>
          </div>

          {catalogSummary.length > 0 && (
            <div className="line">
              <div className="between">
                <b>Breakdown</b>
                <small style={{ marginTop: 0 }}>
                  {roots.length} {roots.length === 1 ? "drive" : "drives"} ·{" "}
                  {size({ size_bytes: totalBytes })}
                </small>
              </div>
              <div className="storage-meter">
                {bucketTotals
                  .filter((b) => b.count > 0)
                  .map((b) => (
                    <span
                      key={b.key}
                      title={`${b.label}: ${b.count} files (${size({ size_bytes: b.bytes })})`}
                      style={{
                        width: `${Math.max(4, (b.bytes / totalBytes) * 100)}%`,
                        background: b.color,
                      }}
                    />
                  ))}
              </div>
              <div className="storage-legend">
                {bucketTotals
                  .filter((b) => b.count > 0)
                  .map((b) => (
                    <span key={b.key}>
                      <i style={{ background: b.color }} />
                      {b.label} ({Math.round((b.count / totalCount) * 100)}%)
                    </span>
                  ))}
              </div>
            </div>
          )}

          <div className="group">FOLDERS &amp; DRIVES</div>
          {!roots.length && (
            <div className="line">
              <b>No local folders added yet</b>
              <small>
                Click Add folder above or choose a detected local folder below.
              </small>
              {suggestions.length > 0 && (
                <div className="onboard-chips" style={{ marginTop: 12 }}>
                  {suggestions.map((s) => (
                    <button
                      key={s.mount_path}
                      className="btn"
                      title={s.mount_path}
                      onClick={() => void enrollPath(s.mount_path, s.label)}
                    >
                      <FolderPlus />
                      {s.label}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
          {roots.map((r) => (
            <div className="line between" key={r.id}>
              <HardDrive />
              <div className="fill truncate">
                <b>{r.label}</b>
                <small>
                  {r.mount_path} · {r.file_count} files
                </small>
              </div>
              <FridaeSwitch
                checked={r.online}
                label={r.online ? "Online" : "Offline"}
                onChange={(next) =>
                  post("roots/" + encodeURIComponent(r.id) + "/online", {
                    online: next,
                  })
                }
              />
              <button
                className="fr-icon"
                title="Remove from catalog (keeps files on disk)"
                aria-label={"Remove " + r.label}
                onClick={() => void removeFolder(r.id, r.label)}
              >
                <Trash2 />
              </button>
            </div>
          ))}

          {x.stages.length > 0 && (
            <>
              <div className="group">STAGES</div>
              <div className="line">
                {x.stages.map((s, i) => (
                  <div
                    key={i}
                    className="between stage-row"
                    style={
                      i === 0
                        ? { borderTop: 0, marginTop: 0, paddingTop: 0 }
                        : undefined
                    }
                  >
                    <span>{describe(s.label ?? s.name ?? s.stage)}</span>
                    <small style={{ fontFamily: "var(--mono)" }}>
                      {describe(s.status ?? s.state ?? s.percent ?? s.done)}
                      {s.total != null && " / " + s.total}
                    </small>
                  </div>
                ))}
              </div>
            </>
          )}
        </>
      )}

      {x && (attentionOnly || x.attention.length > 0) && (
        <>
          <div className="group">NEEDS ATTENTION · {x.attention.length}</div>
          {x.attention.length === 0 ? (
            <div className="line">
              <small style={{ marginTop: 0 }}>No issues detected.</small>
            </div>
          ) : (
            x.attention.map((a, i) => (
              <div key={i} className="line">
                {describe(a.reason ?? a.message ?? a.label ?? a)}
                <small>{describe(a.path ?? a.relpath)}</small>
              </div>
            ))
          )}
        </>
      )}
    </div>
  );
}
