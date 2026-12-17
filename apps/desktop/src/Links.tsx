import { useEffect, useState } from "react";
import { Pin, X, File, Waypoints } from "lucide-react";
import { api, enc, useWorkspace } from "./store";
import { SlideTabs } from "./fridae/SlideTabs";
import { MotifMetaballLoader } from "./fridae/MotifBrand";

type Node = {
  id?: string;
  revision_id?: string;
  display_name?: string;
  label?: string;
  kind?: string;
  online?: boolean;
};
type Edge = {
  src_rev?: string;
  source?: string;
  src?: string;
  target_id?: string;
  target?: string;
  dst?: string;
  dst_rev?: string;
  verb?: string;
  relation?: string;
  status: string;
};
type Graph = { center: string; nodes: Node[]; edges: Edge[] };
type Decision = {
  src_rev: string;
  target_id: string;
  relation: string;
  decision: "pinned" | "rejected";
};

export function useDecisions() {
  const { post } = useWorkspace();
  const [queued, set] = useState<Decision>();
  useEffect(() => {
    if (!queued) return;
    const timer = setTimeout(() => {
      void post("links/decision", queued);
      set(undefined);
    }, 5000);
    return () => clearTimeout(timer);
  }, [queued]);
  return { queued, set };
}

export function Links({
  decision,
}: {
  decision: ReturnType<typeof useDecisions>;
}) {
  const {
    go,
    selection,
    epoch,
    notify,
    info,
    linksView,
    setLinksView,
    linksQuery,
    catalogSummary,
  } = useWorkspace();
  const [graph, set] = useState<Graph>();
  const map = linksView === "map";

  const activeSelection =
    selection ||
    catalogSummary.find((i) => i.link_count > 0)?.revision_id ||
    catalogSummary[0]?.revision_id ||
    "";

  useEffect(() => {
    if (!activeSelection) return;
    const c = new AbortController();
    api<Graph>(
      "links/" + enc(activeSelection) + "?hops=2",
      undefined,
      c.signal,
    )
      .then((g) => {
        if (!c.signal.aborted) set(g);
      })
      .catch((e) => {
        if (!c.signal.aborted) notify(e.message);
      });
    return () => c.abort();
  }, [activeSelection, epoch]);

  if (!activeSelection)
    return (
      <div className="empty">
        <button className="btn" onClick={() => go("Library")}>
          Select a file in Library
        </button>
      </div>
    );
  if (!graph)
    return (
      <div className="loading-stage">
        <MotifMetaballLoader size={52} active label="Loading relationships" />
        <span>Mapping relationships…</span>
      </div>
    );

  const nodes = graph.nodes.map((n) => ({
    ...n,
    key: String(n.id ?? n.revision_id),
  }));
  const center = nodes.find(
    (n) => n.key === String(graph.center) || n.revision_id === activeSelection,
  );
  const others = nodes.filter((n) => n !== center);
  const height = Math.max(410, Math.ceil(Math.max(1, others.length) / 2) * 130);
  const positions = nodes.map((n) => {
    const i = others.indexOf(n);
    return {
      ...n,
      x: n === center ? 420 : i % 2 ? 720 : 120,
      y:
        n === center
          ? height / 2
          : ((Math.floor(i / 2) + 0.5) * height) /
            Math.ceil(Math.max(1, others.length) / 2),
    };
  });
  const lookup = (id?: string) =>
    positions.find(
      (n) => n.key === String(id) || (n.revision_id === id && id != null),
    );
  const allEdges = graph.edges.map((e) => {
    const src = e.src_rev ?? e.src ?? e.source,
      dst = e.target_id ?? e.dst_rev ?? e.dst ?? e.target;
    const a = lookup(src),
      b = lookup(dst);
    return {
      a,
      b,
      src_rev: a?.revision_id ?? src ?? "",
      target_id: b?.revision_id ?? dst ?? "",
      relation: e.verb ?? e.relation ?? "related",
      status: e.status,
    };
  });
  if (!allEdges.length && info)
    for (const e of [...info.incoming, ...info.outgoing]) {
      const [src_rev, target_id] =
        e.direction === "incoming"
          ? [e.peer_revision_id || "", activeSelection]
          : [activeSelection, e.peer_revision_id || ""];
      allEdges.push({
        a: lookup(src_rev),
        b: lookup(target_id),
        src_rev,
        target_id,
        relation: e.verb,
        status: e.status,
      });
    }

  const q = linksQuery.trim().toLowerCase();
  const edges = allEdges.filter((e) => {
    if (!q) return true;
    const text = [
      e.a?.display_name,
      e.a?.label,
      e.b?.display_name,
      e.b?.label,
      e.relation,
      e.status,
    ]
      .join(" ")
      .toLowerCase();
    return text.includes(q);
  });

  return (
    <>
      <div className="tools">
        <SlideTabs
          compact
          label="Relationship view"
          value={map ? "map" : "list"}
          onChange={(v) => setLinksView(v as "map" | "list")}
          items={[
            { id: "map", label: "Map" },
            { id: "list", label: "List" },
          ]}
        />
        <span className="fill" />
        <Waypoints />
        <small>
          2 hops · {edges.length} {edges.length === 1 ? "edge" : "edges"}
        </small>
      </div>
      <div className="results fr-enter" style={{ marginBottom: 24 }}>
        {map && (
          <>
            <small>━ Recorded &nbsp; ┄ Inferred &nbsp; ··· Manual</small>
            <div className="map" style={{ height }}>
              <svg
                width="100%"
                height={height}
                viewBox={"0 0 840 " + height}
                preserveAspectRatio="none"
              >
                {edges.map(
                  ({ a, b, status }, i) =>
                    a &&
                    b && (
                      <line
                        key={i}
                        x1={a.x}
                        x2={b.x}
                        y1={a.y}
                        y2={b.y}
                        stroke={
                          status === "recorded" ? "#85858b" : "#8cb9ff"
                        }
                        strokeWidth={1.3}
                        strokeDasharray={
                          status === "inferred"
                            ? "7 5"
                            : status === "manual"
                              ? "2 4"
                              : undefined
                        }
                      />
                    ),
                )}
              </svg>
              {positions.map((n) => (
                <button
                  className={"node " + (center?.key === n.key ? "focus" : "")}
                  key={n.key}
                  style={{ top: n.y, left: n.x / 8.4 + "%" }}
                  onClick={() =>
                    go(
                      n.kind === "audio" ? "Audio" : "Library",
                      n.revision_id ?? n.key,
                    )
                  }
                >
                  <File />
                  <span className="truncate">
                    {n.display_name ?? n.label ?? n.key}
                    <small>
                      {n.kind}
                      {n.online === false ? " · Offline" : ""}
                    </small>
                  </span>
                </button>
              ))}
            </div>
          </>
        )}
        {edges.map(({ a, b, status, src_rev, target_id, relation }, i) => {
          const disabled = !!decision.queued || !src_rev || !target_id;
          return (
            <div className="line row" key={i}>
              <div className="fill">
                <button
                  className="edge-link"
                  onClick={() => go("Library", src_rev)}
                >
                  {a?.display_name ?? a?.label ?? src_rev}
                </button>{" "}
                →{" "}
                <button
                  className="edge-link"
                  onClick={() => go("Library", target_id)}
                >
                  {b?.display_name ?? b?.label ?? target_id}
                </button>
                <small>
                  {relation} · {status}
                </small>
              </div>
              <button
                className="tap"
                disabled={disabled}
                onClick={() =>
                  decision.set({
                    src_rev,
                    target_id,
                    relation,
                    decision: "pinned",
                  })
                }
              >
                <Pin style={{ width: 14, height: 14 }} />
                Pin
              </button>
              <button
                className="tap"
                disabled={disabled}
                onClick={() =>
                  decision.set({
                    src_rev,
                    target_id,
                    relation,
                    decision: "rejected",
                  })
                }
              >
                <X style={{ width: 14, height: 14 }} />
                Dismiss
              </button>
            </div>
          );
        })}
        {!edges.length && <small>No matching relationships</small>}
      </div>
    </>
  );
}
