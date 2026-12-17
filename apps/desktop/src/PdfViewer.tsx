import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
} from "react";
import * as pdfjsLib from "pdfjs-dist";
import pdfWorkerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import {
  ChevronLeft,
  ChevronRight,
  ExternalLink,
  Lock,
  Minus,
  Plus,
  RotateCw,
  Search,
  TriangleAlert,
  WifiOff,
} from "lucide-react";
import {
  available,
  fileUrl,
  openExternally,
  preview,
  useWorkspace,
  type Item,
} from "./store";
import { MotifMetaballLoader } from "./fridae/MotifBrand";

pdfjsLib.GlobalWorkerOptions.workerSrc = pdfWorkerUrl;

const ZOOM_LEVELS = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;
type Zoom = "fit" | number;
type DocState = "loading" | "ready" | "password" | "error" | "offline";

function errorMessage(err: unknown): string {
  if (err instanceof Error && err.message) return err.message;
  return String(err ?? "Unknown error");
}

export function PdfViewer({
  item,
  page,
  onPageChange,
  onPagesLoaded,
}: {
  item: Item;
  page: number;
  onPageChange: (p: number) => void;
  onPagesLoaded?: (n: number) => void;
}) {
  const { roots, info, notify } = useWorkspace();
  const online = available(item);
  const src = online ? preview(item) || fileUrl(item) : "";

  const rootRef = useRef<HTMLDivElement | null>(null);
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const loadingTaskRef = useRef<pdfjsLib.PDFDocumentLoadingTask | null>(null);
  const pdfRef = useRef<pdfjsLib.PDFDocumentProxy | null>(null);
  const renderTaskRef = useRef<pdfjsLib.RenderTask | null>(null);
  const textCacheRef = useRef<Map<number, string>>(new Map());
  const fitScaleRef = useRef(1);

  const [docState, setDocState] = useState<DocState>("loading");
  const [errorMsg, setErrorMsg] = useState("");
  const [numPages, setNumPages] = useState(0);
  const [zoom, setZoom] = useState<Zoom>("fit");
  const [rotation, setRotation] = useState(0);
  const [containerWidth, setContainerWidth] = useState(0);
  const [pageLoading, setPageLoading] = useState(false);
  const [pageInput, setPageInput] = useState(String(page));
  const [query, setQuery] = useState("");
  const [matches, setMatches] = useState<number[]>([]);
  const [matchIdx, setMatchIdx] = useState(0);
  const [searching, setSearching] = useState(false);

  const onPagesLoadedRef = useRef(onPagesLoaded);
  onPagesLoadedRef.current = onPagesLoaded;
  const onPageChangeRef = useRef(onPageChange);
  onPageChangeRef.current = onPageChange;
  const pageRef = useRef(page);
  pageRef.current = page;

  const displayTotal =
    numPages ||
    (Number.isFinite(Number(item.metadata?.page_count))
      ? Number(item.metadata?.page_count)
      : 0);
  const isReady = docState === "ready" && numPages > 0;

  useEffect(() => {
    setPageInput(String(page));
  }, [page]);

  // Track available canvas width for Fit Width mode.
  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    setContainerWidth(Math.max(0, Math.round(el.clientWidth - 36)));
    const observer = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (entry) setContainerWidth(Math.round(entry.contentRect.width));
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  // Load (and cleanly destroy) the PDF document for the active revision.
  useEffect(() => {
    let cancelled = false;
    textCacheRef.current = new Map();
    fitScaleRef.current = 1;
    pdfRef.current = null;
    setNumPages(0);
    setZoom("fit");
    setRotation(0);
    setErrorMsg("");
    setPageLoading(false);
    setQuery("");
    setMatches([]);
    setMatchIdx(0);
    setSearching(false);

    if (!online || !src) {
      setDocState("offline");
      return;
    }

    setDocState("loading");
    let task: pdfjsLib.PDFDocumentLoadingTask | null = null;
    try {
      task = pdfjsLib.getDocument({ url: src });
    } catch (err) {
      setDocState("error");
      setErrorMsg(errorMessage(err));
      return;
    }
    loadingTaskRef.current = task;

    task.promise
      .then((doc) => {
        if (cancelled) return;
        pdfRef.current = doc;
        setNumPages(doc.numPages);
        setDocState("ready");
        onPagesLoadedRef.current?.(doc.numPages);
        if (pageRef.current > doc.numPages && doc.numPages > 0)
          onPageChangeRef.current(1);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        const name = (err as { name?: string } | null)?.name ?? "";
        const message = errorMessage(err);
        if (name === "PasswordException" || /password/i.test(message))
          setDocState("password");
        else setDocState("error");
        setErrorMsg(message);
      });

    return () => {
      cancelled = true;
      pdfRef.current = null;
      if (loadingTaskRef.current === task) loadingTaskRef.current = null;
      try {
        const destroyed = task?.destroy();
        if (destroyed && typeof destroyed.catch === "function")
          void destroyed.catch(() => {});
      } catch {
        // ignore teardown errors
      }
    };
  }, [item.revision_id, src, online]);

  // Render the active page to a crisp HiDPI canvas.
  useEffect(() => {
    if (docState !== "ready" || !numPages) return;
    let cancelled = false;

    async function render() {
      const pdf = pdfRef.current;
      const canvas = canvasRef.current;
      if (!pdf || !canvas) return;
      const target = Math.min(Math.max(1, page), numPages);
      setPageLoading(true);

      const previous = renderTaskRef.current;
      if (previous) {
        renderTaskRef.current = null;
        try {
          previous.cancel();
        } catch {
          // ignore
        }
        try {
          await previous.promise;
        } catch {
          // ignore cancelled render
        }
      }
      if (cancelled) return;

      try {
        const pdfPage = await pdf.getPage(target);
        if (cancelled) return;
        const base = pdfPage.getViewport({ scale: 1, rotation });
        let cssScale: number;
        if (zoom === "fit") {
          const available = Math.max(200, (containerWidth || 640) - 2);
          cssScale = Math.max(0.2, Math.min(available / base.width, 4));
        } else {
          cssScale = zoom;
        }
        fitScaleRef.current = cssScale;
        const dpr = Math.max(1, Math.min(window.devicePixelRatio || 1, 3));
        const viewport = pdfPage.getViewport({
          scale: cssScale * dpr,
          rotation,
        });
        const targetCanvas = canvasRef.current;
        if (!targetCanvas || cancelled) return;
        targetCanvas.width = Math.max(1, Math.floor(viewport.width));
        targetCanvas.height = Math.max(1, Math.floor(viewport.height));
        targetCanvas.style.width = `${Math.round(viewport.width / dpr)}px`;
        targetCanvas.style.height = `${Math.round(viewport.height / dpr)}px`;
        const ctx = targetCanvas.getContext("2d");
        if (ctx) {
          ctx.save();
          ctx.fillStyle = "#ffffff";
          ctx.fillRect(0, 0, targetCanvas.width, targetCanvas.height);
          ctx.restore();
        }
        const task = pdfPage.render({ canvas: targetCanvas, viewport });
        renderTaskRef.current = task;
        await task.promise;
        if (renderTaskRef.current === task) renderTaskRef.current = null;
        if (cancelled) return;
        setPageLoading(false);
      } catch (err: unknown) {
        if (cancelled) return;
        const name = (err as { name?: string } | null)?.name ?? "";
        if (
          name === "RenderingCancelledException" ||
          name === "AbortException"
        )
          return;
        setPageLoading(false);
        setDocState("error");
        setErrorMsg(errorMessage(err));
      }
    }

    void render();
    return () => {
      cancelled = true;
      try {
        renderTaskRef.current?.cancel();
      } catch {
        // ignore cancellation errors
      }
    };
  }, [docState, numPages, page, zoom, rotation, containerWidth, item.revision_id]);

  async function pageText(
    pdf: pdfjsLib.PDFDocumentProxy,
    n: number,
  ): Promise<string> {
    const cached = textCacheRef.current.get(n);
    if (cached != null) return cached;
    const pdfPage = await pdf.getPage(n);
    const content = await pdfPage.getTextContent();
    const text = (content.items as Array<{ str?: string }>)
      .map((it) => (typeof it?.str === "string" ? it.str : ""))
      .join(" ");
    textCacheRef.current.set(n, text);
    return text;
  }

  // Incremental full-document text search.
  useEffect(() => {
    if (docState !== "ready" || !numPages) {
      setMatches([]);
      setMatchIdx(0);
      setSearching(false);
      return;
    }
    const q = query.trim();
    if (q.length < 2) {
      setMatches([]);
      setMatchIdx(0);
      setSearching(false);
      return;
    }
    let cancelled = false;
    setSearching(true);
    const timer = window.setTimeout(() => {
      void (async () => {
        const pdf = pdfRef.current;
        if (!pdf) return;
        const needle = q.toLowerCase();
        const found: number[] = [];
        try {
          for (let n = 1; n <= pdf.numPages; n++) {
            if (cancelled) return;
            const text = (await pageText(pdf, n)).toLowerCase();
            let idx = text.indexOf(needle);
            let count = 0;
            while (idx !== -1 && count < 8) {
              found.push(n);
              count++;
              idx = text.indexOf(needle, idx + needle.length);
            }
            if (found.length >= 200) break;
          }
        } catch {
          // ignore pages whose text cannot be extracted
        }
        if (cancelled) return;
        setSearching(false);
        setMatches(found);
        setMatchIdx(0);
        if (found.length && found[0] !== pageRef.current)
          onPageChangeRef.current(found[0]);
      })();
    }, 220);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [query, docState, numPages, item.revision_id]);

  async function openExternal() {
    const ok = await openExternally(item, roots, src || preview(item) || fileUrl(item));
    if (!ok) notify("Unable to open this file");
  }

  function goTo(next: number) {
    if (!isReady) return;
    const clamped = Math.max(1, Math.min(numPages, next));
    if (clamped !== page) onPageChange(clamped);
  }

  function commitPage(raw?: string) {
    const parsed = parseInt(raw ?? pageInput, 10);
    if (Number.isFinite(parsed) && isReady) goTo(parsed);
    else setPageInput(String(page));
  }

  function stepZoom(direction: -1 | 1) {
    const current = zoom === "fit" ? fitScaleRef.current || 1 : zoom;
    if (direction > 0) {
      const next =
        ZOOM_LEVELS.find((z) => z > current + 0.001) ??
        ZOOM_LEVELS[ZOOM_LEVELS.length - 1];
      setZoom(next);
    } else {
      const lower = [...ZOOM_LEVELS]
        .reverse()
        .find((z) => z < current - 0.001);
      setZoom(lower ?? ZOOM_LEVELS[0]);
    }
  }

  function stepMatch(direction: -1 | 1) {
    if (!matches.length || !isReady) return;
    const next = (matchIdx + direction + matches.length) % matches.length;
    setMatchIdx(next);
    if (matches[next] !== page) onPageChange(matches[next]);
  }

  function onRootKeyDown(e: ReactKeyboardEvent<HTMLDivElement>) {
    const target = e.target as HTMLElement | null;
    if (target?.closest("input,textarea,select")) return;
    if (!isReady) return;
    if (e.key === "ArrowLeft") {
      e.preventDefault();
      goTo(page - 1);
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      goTo(page + 1);
    }
  }

  function focusViewer(e: ReactMouseEvent<HTMLDivElement>) {
    const target = e.target as HTMLElement | null;
    if (target?.closest("button,input,textarea,select,a")) return;
    rootRef.current?.focus({ preventScroll: true });
  }

  const zoomLabel = zoom === "fit" ? "Fit" : `${Math.round(zoom * 100)}%`;
  const fallbackText =
    (info?.segments ?? [])
      .filter((s) => s.kind !== "name" && s.kind !== "outline")
      .map((s) => s.summary)
      .join("\n\n") ||
    (typeof item.metadata?.text === "string" ? item.metadata.text : "");

  return (
    <div
      className="pdf-viewer"
      ref={rootRef}
      tabIndex={0}
      aria-label="PDF document viewer"
      onKeyDown={onRootKeyDown}
    >
      <div className="pdf-toolbar">
        <div className="pdf-group">
          <button
            type="button"
            className="pdf-btn"
            aria-label="Previous page"
            title="Previous page (←)"
            disabled={!isReady || page <= 1}
            onClick={() => goTo(page - 1)}
          >
            <ChevronLeft />
          </button>
          <form
            className="pdf-page-form"
            onSubmit={(e) => {
              e.preventDefault();
              commitPage();
              const input = e.currentTarget.querySelector("input");
              input?.blur();
            }}
          >
            <input
              className="pdf-page-input"
              aria-label="Page number"
              inputMode="numeric"
              value={pageInput}
              disabled={!isReady}
              onChange={(e) => setPageInput(e.target.value)}
              onBlur={(e) => commitPage(e.target.value)}
            />
            <span className="pdf-page-total">
              / {displayTotal || "—"}
            </span>
          </form>
          <button
            type="button"
            className="pdf-btn"
            aria-label="Next page"
            title="Next page (→)"
            disabled={!isReady || page >= numPages}
            onClick={() => goTo(page + 1)}
          >
            <ChevronRight />
          </button>
        </div>

        <div className="pdf-group">
          <button
            type="button"
            className="pdf-btn"
            aria-label="Zoom out"
            title="Zoom out"
            disabled={!isReady}
            onClick={() => stepZoom(-1)}
          >
            <Minus />
          </button>
          <button
            type="button"
            className={"pdf-btn pdf-zoom-level" + (zoom === "fit" ? " on" : "")}
            aria-label="Toggle fit width"
            title="Fit width / 100%"
            disabled={!isReady}
            onClick={() => setZoom(zoom === "fit" ? 1 : "fit")}
          >
            {zoomLabel}
          </button>
          <button
            type="button"
            className="pdf-btn"
            aria-label="Zoom in"
            title="Zoom in"
            disabled={!isReady}
            onClick={() => stepZoom(1)}
          >
            <Plus />
          </button>
          <button
            type="button"
            className="pdf-btn"
            aria-label="Rotate 90°"
            title="Rotate 90°"
            disabled={!isReady}
            onClick={() => setRotation((r) => (r + 90) % 360)}
          >
            <RotateCw />
          </button>
        </div>

        <div className="pdf-search">
          <Search />
          <input
            aria-label="Search in PDF"
            placeholder="Search document…"
            value={query}
            disabled={!isReady}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                if (matches.length) stepMatch(e.shiftKey ? -1 : 1);
              } else if (e.key === "Escape") {
                setQuery("");
              }
            }}
          />
          {query.trim().length >= 2 && (
            <span className="pdf-search-count">
              {searching
                ? "…"
                : matches.length
                  ? `${matchIdx + 1}/${matches.length}`
                  : "0"}
            </span>
          )}
          {matches.length > 0 && (
            <span className="pdf-search-nav">
              <button
                type="button"
                className="pdf-btn"
                aria-label="Previous match"
                title="Previous match"
                onClick={() => stepMatch(-1)}
              >
                <ChevronLeft />
              </button>
              <button
                type="button"
                className="pdf-btn"
                aria-label="Next match"
                title="Next match"
                onClick={() => stepMatch(1)}
              >
                <ChevronRight />
              </button>
            </span>
          )}
        </div>

        <button
          type="button"
          className="pdf-btn"
          aria-label="Open externally"
          title="Open in system viewer"
          onClick={() => void openExternal()}
        >
          <ExternalLink />
        </button>
      </div>

      <div className="pdf-stage" onMouseDown={focusViewer}>
        <div className="pdf-canvas-wrap" ref={wrapRef}>
          <canvas
            ref={canvasRef}
            className={
              "pdf-canvas" +
              (isReady ? "" : " is-empty") +
              (pageLoading ? " is-loading" : "")
            }
            aria-label={`PDF page ${page}`}
          />
        </div>

        {docState === "loading" && (
          <div className="pdf-state">
            <MotifMetaballLoader size={44} active label="Loading PDF" />
            <span>Rendering document…</span>
          </div>
        )}

        {docState === "offline" && (
          <div className="pdf-state">
            <div className="pdf-notice">
              <WifiOff />
              <h3>
                {item.availability === "missing"
                  ? "File missing · PDF unavailable"
                  : "Drive offline · PDF unavailable"}
              </h3>
              <p>
                Reconnect the drive to preview this document. Extracted text may
                still be available in the Text tab.
              </p>
            </div>
          </div>
        )}

        {docState === "password" && (
          <div className="pdf-state">
            <div className="pdf-notice">
              <Lock />
              <h3>This PDF is password-protected</h3>
              <p>
                Open it in your system PDF viewer to enter its password and read
                it.
              </p>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void openExternal()}
              >
                <ExternalLink />
                Open in system viewer
              </button>
            </div>
          </div>
        )}

        {docState === "error" && (
          <div className="pdf-state">
            <div className="pdf-notice pdf-notice-wide">
              <TriangleAlert />
              <h3>Couldn't render this PDF in the built-in viewer</h3>
              {errorMsg && <p>{errorMsg}</p>}
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void openExternal()}
              >
                <ExternalLink />
                Open in system viewer
              </button>
              {fallbackText ? (
                <div className="pdf-fallback-text">{fallbackText}</div>
              ) : (
                <p className="pdf-fallback-hint">
                  Extracted text isn't available for this document.
                </p>
              )}
            </div>
          </div>
        )}

        {isReady && pageLoading && (
          <div className="pdf-page-loading" aria-label="Rendering page">
            <MotifMetaballLoader size={26} active label="Rendering page" />
          </div>
        )}
      </div>
    </div>
  );
}
