import { useEffect, useRef, useState } from "react";
import {
  AudioLines,
  Box,
  File,
  FileMusic,
  FileText,
  Film,
  Layers,
  Search,
} from "lucide-react";
import { api, enc, isAudio, useWorkspace, type Item } from "./store";
import { useNavSlide } from "./fridae/slide";
import { MotifMetaballLoader } from "./fridae/MotifBrand";

function kindIcon(i: Item) {
  const ext = i.ext.toLowerCase().replace(/^\./, "");
  if (ext === "flp" || i.kind === "project")
    return { Icon: FileMusic, cls: "k-project" };
  if (isAudio(i)) return { Icon: AudioLines, cls: "k-audio" };
  if (["glb", "gltf", "blend"].includes(ext) || i.kind === "3d")
    return { Icon: Box, cls: "k-3d" };
  if (i.kind === "video") return { Icon: Film, cls: "k-video" };
  if (["image", "design"].includes(i.kind))
    return { Icon: Layers, cls: "k-design" };
  if (i.kind === "document") return { Icon: FileText, cls: "k-document" };
  return { Icon: File, cls: "k-document" };
}

export function Launcher({ close }: { close: () => void }) {
  const modal = useRef<HTMLDialogElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const hiRef = useRef<HTMLSpanElement>(null);
  const { go, scope } = useWorkspace();
  const [q, type] = useState(""),
    [items, set] = useState<Item[]>([]),
    [active, focus] = useState(0),
    [busy, setBusy] = useState(true),
    [error, fail] = useState("");

  useNavSlide(
    listRef,
    hiRef,
    ".pal-row.sel",
    items[active]?.revision_id ?? null,
    q,
  );

  useEffect(() => {
    const el = modal.current!,
      previous = document.activeElement as HTMLElement;
    el.showModal();
    return () => {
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
          "search?q=" + enc(q) + "&root=" + enc(scope) + "&limit=10",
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
      100,
    );
    return () => {
      c.abort();
      clearTimeout(t);
    };
  }, [q, scope]);

  useEffect(() => {
    modal.current?.querySelector(".sel")?.scrollIntoView({ block: "nearest" });
  }, [active]);

  function choose(i: Item) {
    go(isAudio(i) ? "Audio" : "Library", i.revision_id);
    close();
  }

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
        if (!items.length) return;
        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
          e.preventDefault();
          focus(
            (active + (e.key === "ArrowDown" ? 1 : -1) + items.length) %
              items.length,
          );
        }
        if (e.key === "Enter" && e.target instanceof HTMLInputElement) {
          e.preventDefault();
          choose(items[active]);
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
          className="fill"
          aria-label="Quick search"
          placeholder="Quick search files, projects, samples…"
          value={q}
          onChange={(e) => {
            type(e.target.value);
            set([]);
          }}
        />
        <button type="button" onClick={close}>
          <kbd>Esc</kbd>
        </button>
      </div>
      <div className="pal-list">
        <div
          className="group"
          style={{ margin: "6px 10px 6px", fontSize: 11.5 }}
        >
          {error || "In this workspace"}
        </div>
        <div className="pal-inner" ref={listRef}>
          <span className="slide-hi" ref={hiRef} aria-hidden="true" />
          {items.map((i, n) => {
            const { Icon, cls } = kindIcon(i);
            return (
              <button
                type="button"
                key={i.revision_id}
                data-k={i.revision_id}
                className={"pal-row" + (n === active ? " sel" : "")}
                onMouseEnter={() => focus(n)}
                onClick={() => choose(i)}
              >
                <span className={"pal-ico " + cls}>
                  <Icon />
                </span>
                <span className="pal-txt truncate">
                  <b className="truncate">{i.display_name}</b>
                  <small className="truncate">
                    {i.root_label} · {i.relpath}
                  </small>
                </span>
                <small>{i.online ? i.kind : "Offline"}</small>
              </button>
            );
          })}
          {!busy && !items.length && !error && (
            <div className="loading-stage" style={{ padding: "28px 16px" }}>
              <span>No matching files</span>
            </div>
          )}
        </div>
      </div>
      <div className="pal-foot">
        <span>
          <kbd>↑</kbd> <kbd>↓</kbd> Navigate
        </span>
        <span>
          <kbd>Enter</kbd> Open
        </span>
        <span className="fill" />
        <span>
          <kbd>Esc</kbd> Close
        </span>
      </div>
    </dialog>
  );
}
