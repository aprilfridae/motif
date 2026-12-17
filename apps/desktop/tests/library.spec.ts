import { test, expect, type Page } from "@playwright/test";

function wav() {
  const n = 8000 * 12,
    b = Buffer.alloc(n + 44);
  b.write("RIFF");
  b.writeUInt32LE(n + 36, 4);
  b.write("WAVEfmt ", 8);
  b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20);
  b.writeUInt16LE(1, 22);
  b.writeUInt32LE(8000, 24);
  b.writeUInt32LE(8000, 28);
  b.writeUInt16LE(1, 32);
  b.writeUInt16LE(8, 34);
  b.write("data", 36);
  b.writeUInt32LE(n, 40);
  for (let i = 0; i < n; i++)
    b[i + 44] = 128 + Math.round(4 * Math.sin(i * 0.2));
  return b;
}
test.beforeEach(async ({ page }) => {
  let online = true,
    paused = false,
    autoUpdate = true,
    uiSyncEnabled = true;
  const peaks = Array.from(
    { length: 200 },
    (_, i) => 0.1 + Math.abs(Math.sin(i * 3) * Math.sin(i * 0.07)) * 0.85,
  );
  const item = (id: string) => ({
    revision_id: id,
    location_id: id,
    root_id: "ssd",
    root_label: "Studio SSD",
    relpath: id,
    display_name: id === "project" ? "North mix.flp" : "Horizon " + id + ".wav",
    ext: id === "project" ? "flp" : "wav",
    kind: id === "project" ? "project" : "audio",
    size_bytes: 1024000,
    mtime_ns: 0,
    online,
    availability: online ? "online" : "offline",
    why: [],
    metadata: {},
    link_count: 1,
    audio:
      id === "project"
        ? undefined
        : {
            sample_rate: 48000,
            channels: 2,
            bit_depth: 24,
            duration_ms: 12000,
            bpm: 92,
            key: "Dm",
            peaks_64: peaks.slice(0, 64),
            peaks_200: peaks,
          },
  });
  await page.route("**/api/v1/**", async (route) => {
    const req = route.request(),
      p = new URL(req.url()).pathname.slice(8),
      id = p.split("/").pop()!;
    if (p === "events") {
      return route.fulfill({
        status: 200,
        contentType: "text/event-stream",
        body: ": keepalive\n\n",
      });
    }
    if (p === "indexing/pause") paused = req.postDataJSON().paused;
    if (p === "roots/ssd/online") online = req.postDataJSON().online;
    if (p === "update" && req.method() === "POST") {
      const b = req.postDataJSON();
      if (b.action === "auto") autoUpdate = !!b.value;
      return route.fulfill({
        json: {
          ok: true,
          update: {
            current: "0.1.2",
            latest: "0.1.2",
            status: "current",
            auto: autoUpdate,
            channel: "stable",
            can_install: true,
          },
        },
      });
    }
    if (p === "ui-sync" && req.method() === "POST") {
      const b = req.postDataJSON();
      if (b.action === "toggle") uiSyncEnabled = !!b.value;
      return route.fulfill({
        json: {
          ok: true,
          ui_sync: {
            enabled: uiSyncEnabled,
            active: uiSyncEnabled,
            status: uiSyncEnabled ? "synced" : "idle",
            hash: "a1b2c3d4e5f60718",
            source: "sync-host.local:47291",
            server_url: "http://sync-host.local:47291",
          },
        },
      });
    }
    if (p.startsWith("preview/audio/")) {
      const b = wav();
      const offset = Number(
        req.headers().range?.match(/bytes=(\d+)/)?.[1] ?? 0,
      );
      return route.fulfill({
        status: 206,
        headers: {
          "Accept-Ranges": "bytes",
          "Content-Range":
            "bytes " + offset + "-" + (b.length - 1) + "/" + b.length,
        },
        contentType: "audio/wav",
        body: b.subarray(offset),
      });
    }
    const json =
      p === "status"
        ? {
            version: "0.1.2",
            update: {
              current: "0.1.2",
              latest: "0.1.2",
              status: "current",
              auto: autoUpdate,
              channel: "stable",
              can_install: true,
            },
            ui_sync: {
              enabled: uiSyncEnabled,
              active: uiSyncEnabled,
              status: uiSyncEnabled ? "synced" : "idle",
              hash: "a1b2c3d4e5f60718",
              source: "sync-host.local:47291",
              server_url: "http://sync-host.local:47291",
            },
            roots: [
              {
                id: "ssd",
                label: "Studio SSD",
                mount_path: "/studio",
                online,
                file_count: 90,
              },
            ],
            indexing: {
              percent: 87,
              scanned: 78,
              total: 90,
              paused,
              stages: [{ label: "Waveforms", status: "Running" }],
              attention: [],
            },
            extensions: [{ name: "FL Studio projects", version: "0.4.1" }],
          }
        : p === "search"
          ? {
              items: Array.from({ length: 90 }, (_, i) => item(String(i))),
              total: 90,
              chips: [],
              next_cursor: null,
              query_ms: 1,
            }
          : p.startsWith("audio/similar/")
            ? { items: [{ ...item("8"), similarity: 0.92 }] }
            : p.startsWith("links/")
              ? {
                  center: "0",
                  nodes: [
                    { id: "0", display_name: "Horizon 0.wav" },
                    { id: "project", display_name: "North mix.flp" },
                  ],
                  edges: [
                    {
                      src_rev: "project",
                      target_id: "0",
                      verb: "uses",
                      status: "recorded",
                    },
                  ],
                }
              : p.startsWith("item/")
                ? {
                    item: item(id),
                    segments: [
                      {
                        id: "line",
                        kind: "lyric",
                        summary: "Leave before the morning",
                        locator: { start_ms: 4750 },
                      },
                    ],
                    path_history: [],
                    incoming:
                      id === "project"
                        ? []
                        : [
                            {
                              id: "edge",
                              direction: "incoming",
                              verb: "uses",
                              status: "recorded",
                              peer_revision_id: "project",
                              peer_display: "North mix.flp",
                              peer_online: online,
                              peer_resolved: true,
                            },
                          ],
                    outgoing: [],
                  }
                : { ok: true };
    return route.fulfill({ json });
  });
  await page.goto("/");
});
test("audition, follow backlink, return to exact scroll and time, unplug drive", async ({
  page,
}) => {
  await page.getByRole("button", { name: "Audio", exact: true }).click();
  const list = page.getByTestId("results");
  await expect(page.getByTestId("item-0")).toBeVisible();
  await list.evaluate((el) => (el.scrollTop = 800));
  const row = page.getByTestId("item-18");
  await row.click();
  const audio = page.locator("audio");
  await row.press("Space");
  const time = () =>
    audio.evaluate((el) => (el as HTMLAudioElement).currentTime);
  await expect.poll(time).toBeGreaterThan(0.25);
  await row.press("Space");
  await expect
    .poll(() => audio.evaluate((el) => (el as HTMLAudioElement).paused))
    .toBeTruthy();
  const before = await time(),
    scroll = () => list.evaluate((el) => el.scrollTop),
    offset = await scroll();
  expect(offset).toBeGreaterThan(0);
  await page.locator("aside").getByText("North mix.flp").click();
  await expect(page.locator("aside h2")).toHaveText("North mix.flp");
  await page.keyboard.press("Alt+ArrowLeft");
  await expect(page.locator("aside h2")).toHaveText("Horizon 18.wav");
  await expect.poll(scroll).toBe(offset);
  await expect.poll(time).toBeCloseTo(before, 3);
  await page.evaluate(() =>
    fetch("/api/v1/roots/ssd/online", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ online: false }),
    }),
  );
  await expect(page.getByText("Drive offline")).toBeVisible({ timeout: 8000 });
  await expect(row).toContainText("Offline");
  await expect(row).toHaveAttribute("draggable", "false");
  await expect(
    page.getByRole("button", { name: "Reveal in folder" }),
  ).toBeDisabled();
  await expect(page.getByRole("button", { name: "Open file" })).toBeDisabled();
});
test("launcher restores focus on escape and opens a keyboard selection", async ({
  page,
}) => {
  const input = page.getByPlaceholder(
    "Search by name, description or example...",
  );
  await input.focus();
  await page.keyboard.press("Control+k");
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(input).toBeFocused();
  await page.keyboard.press("Control+k");
  const dialog = page.getByRole("dialog");
  await expect(dialog.locator(".pal-brand svg.motif-logo")).toBeVisible();
  await expect(dialog.locator(".pal-b-list").getByText("Horizon 0.wav")).toBeVisible();
  await expect(dialog.locator(".pal-preview h3")).toHaveText("Horizon 0.wav");
  await expect(dialog.locator(".pal-preview")).toContainText("92");
  await expect(dialog.locator(".pal-preview")).toContainText("North mix.flp");
  await page.keyboard.press("ArrowDown");
  await expect(dialog.locator(".pal-preview h3")).toHaveText("Horizon 1.wav");
  await page.keyboard.press("Enter");
  await expect(page.locator("aside h2")).toHaveText("Horizon 1.wav");
});
test("seek to a timed lyric, find similar and return by header", async ({
  page,
}) => {
  await page.getByRole("button", { name: "Audio", exact: true }).click();
  await expect(page.locator("audio")).toHaveJSProperty("duration", 12);
  await page.getByText("Leave before the morning").click();
  await expect
    .poll(() =>
      page
        .locator("audio")
        .evaluate((el) => Math.floor((el as HTMLAudioElement).currentTime)),
    )
    .toBe(4);
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  await page.getByRole("button", { name: "Find similar" }).click();
  await expect(page.getByTestId("item-8")).toContainText("92%");
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page.getByTestId("item-0")).toBeVisible();
  await page.getByTestId("item-0").press("ArrowDown");
  await expect(page.getByTestId("item-1")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
});
test("map and list, undo, pin and pause indexing", async ({ page }) => {
  await expect(page.locator("aside h2")).toHaveText("Horizon 0.wav");
  await page.getByRole("button", { name: "Show relationships" }).click();
  await expect(page.locator(".map line")).toHaveCount(1);
  await page.getByRole("button", { name: "List", exact: true }).click();
  await expect(page.locator(".map")).toHaveCount(0);
  await page.getByRole("button", { name: "Dismiss" }).click();
  await page.getByText(/Undo/).click();
  const request = page.waitForRequest("**/links/decision");
  await page.getByRole("button", { name: "Pin", exact: true }).click();
  expect((await request).postDataJSON()).toEqual({
    src_rev: "project",
    target_id: "0",
    relation: "uses",
    decision: "pinned",
  });
  await expect(page.locator("nav.side .side-list")).not.toContainText("Indexing");
  await expect(page.locator("nav.side .side-list")).not.toContainText("Extensions");
  await page.getByRole("button", { name: "Go to Storage" }).click();
  await expect(page.locator("nav.side .side-list")).toContainText("Storage & Indexing");
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(page.getByRole("button", { name: "Resume" })).toBeVisible();
  await page.getByRole("button", { name: "Go to Settings" }).click();
  await expect(page.locator("nav.side .side-list")).toContainText("Readers & Connections");
  await page.getByRole("button", { name: "Go to Library" }).click();
  await expect(page.locator("nav.side .side-list")).not.toContainText("Links");
});
test("narrow switcher and drawer", async ({ page }) => {
  await page.setViewportSize({ width: 820, height: 740 });
  await page.getByLabel("Panel", { exact: true }).selectOption("Audio");
  await expect(page.getByTestId("item-0")).toBeVisible();
  await page.getByLabel("Toggle inspector").click();
  await expect(page.locator("aside h2")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator("aside")).toHaveCount(0);
});
test("virtual grid restores its position and search when returning from a project", async ({
  page,
}) => {
  const field = page.getByLabel("Search catalog");
  await field.fill("Horizon");
  const response = page.waitForResponse((r) =>
    r.url().includes("/search?q=Horizon"),
  );
  await field.press("Enter");
  await response;
  await expect(page.getByTestId("item-0")).toBeVisible();
  const list = page.getByTestId("results");
  await list.evaluate((el) => (el.scrollTop = 1392));
  const card = page.getByTestId("item-18");
  await card.click();
  await expect(card).toHaveAttribute("draggable", "true");
  await expect(page.locator("aside h2")).toHaveText("Horizon 18.wav");
  const scroll = () => list.evaluate((el) => el.scrollTop),
    offset = await scroll();
  expect(offset).toBeGreaterThan(0);
  await page.locator("aside").getByText("North mix.flp").click();
  await expect(page.locator("aside h2")).toHaveText("North mix.flp");
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(card).toHaveAttribute("aria-pressed", "true");
  await expect.poll(scroll).toBe(offset);
  await expect(field).toHaveValue("Horizon");
  await page.getByRole("button", { name: "List", exact: true }).click();
  await expect(page.locator(".simple").first()).toBeVisible();
});
test("settings about displays auto-update and live UI sync controls", async ({
  page,
}) => {
  await page.getByRole("button", { name: "Go to Settings" }).click();
  await page.getByRole("button", { name: "About" }).click();
  await expect(page.locator("#set-version")).toContainText("v0.1.2");
  await expect(page.locator("#set-version")).toContainText("newest");
  await expect(page.locator("#set-ui-sync")).toContainText("Live-synced UI");
  await page.locator("#upd-check").click();
  await page.locator("#ui-sync-now").click();
});

const SAMPLE_VIDEO_B64 =
  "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";

function makeTestPdf(): Buffer {
  const objs: string[] = [];
  const push = (s: string) => {
    objs.push(s);
    return objs.length;
  };
  const catalogId = push("");
  const pagesId = push("");
  const fontId = push(
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  );
  const pageIds: number[] = [];
  for (let i = 0; i < 3; i++) {
    const title =
      i === 0 ? "Motif Field Guide" : i === 1 ? "Search & Results" : "Closing Notes";
    const body =
      i === 1
        ? "This second page contains the searchable needle phrase for testing."
        : "This is page " + (i + 1) + " of the Motif Field Guide document.";
    const stream =
      "BT /F1 22 Tf 72 720 Td (" + title + ") Tj ET\n" +
      "BT /F1 12 Tf 72 680 Td (" + body + ") Tj ET\n" +
      "BT /F1 10 Tf 72 650 Td (Page " + (i + 1) + " of 3) Tj ET";
    const contentId = push(
      "<< /Length " + stream.length + " >>\nstream\n" + stream + "\nendstream",
    );
    const pageId = push(
      "<< /Type /Page /Parent " +
        pagesId +
        " 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 " +
        fontId +
        " 0 R >> >> /Contents " +
        contentId +
        " 0 R >>",
    );
    pageIds.push(pageId);
  }
  objs[catalogId - 1] = "<< /Type /Catalog /Pages " + pagesId + " 0 R >>";
  objs[pagesId - 1] =
    "<< /Type /Pages /Count 3 /Kids [" +
    pageIds.map((id) => id + " 0 R").join(" ") +
    "] >>";
  let out = "%PDF-1.4\n";
  const offsets: number[] = [];
  for (let i = 0; i < objs.length; i++) {
    offsets.push(out.length);
    out += i + 1 + " 0 obj\n" + objs[i] + "\nendobj\n";
  }
  const xref = out.length;
  out += "xref\n0 " + (objs.length + 1) + "\n0000000000 65535 f \n";
  for (const off of offsets)
    out += String(off).padStart(10, "0") + " 00000 n \n";
  out +=
    "trailer\n<< /Size " +
    (objs.length + 1) +
    " /Root " +
    catalogId +
    " 0 R >>\nstartxref\n" +
    xref +
    "\n%%EOF\n";
  return Buffer.from(out, "latin1");
}

async function setupReaderApp(page: Page) {
  const pdf = makeTestPdf();
  const video = Buffer.from(SAMPLE_VIDEO_B64, "base64");
  const pdfItem = {
    revision_id: "pdf1",
    location_id: "pdf1",
    root_id: "ssd",
    root_label: "Studio SSD",
    relpath: "docs/Motif Field Guide.pdf",
    display_name: "Motif Field Guide.pdf",
    ext: "pdf",
    kind: "document",
    size_bytes: 40960,
    mtime_ns: 0,
    online: true,
    availability: "online",
    digest: "pdf-digest",
    why: [],
    metadata: {
      page_count: 3,
      title: "Motif Field Guide",
      author: "Motif Studio",
      encrypted: false,
      outline: [
        { title: "Introduction", page: 1, level: 0 },
        { title: "Search & Results", page: 2, level: 1 },
        { title: "Closing Notes", page: 3, level: 0 },
      ],
    },
    preview_url: "/api/v1/preview/file/pdf1",
    link_count: 0,
  };
  const videoItem = {
    revision_id: "video1",
    location_id: "video1",
    root_id: "ssd",
    root_label: "Studio SSD",
    relpath: "footage/Blue Block Test.webm",
    display_name: "Blue Block Test.webm",
    ext: "webm",
    kind: "video",
    size_bytes: 2924,
    mtime_ns: 0,
    online: true,
    availability: "online",
    digest: "video-digest",
    why: [],
    metadata: {
      duration_ms: 1600,
      width: 160,
      height: 90,
      resolution: "160 × 90",
      video_codec: "VP8",
      audio_codec: "Opus",
      container: "WebM",
      playable_in_browser: true,
    },
    preview_url: "/api/v1/preview/video/video1",
    link_count: 0,
  };
  const badVideoItem = {
    ...videoItem,
    revision_id: "video2",
    location_id: "video2",
    relpath: "footage/Master ProRes.mov",
    display_name: "Master ProRes.mov",
    ext: "mov",
    size_bytes: 2048000,
    metadata: {
      duration_ms: 84000,
      resolution: "3840 × 2160",
      video_codec: "ProRes 422 HQ",
      container: "QuickTime",
      playable_in_browser: false,
    },
    preview_url: "/api/v1/preview/video/video2",
  };
  const textItem = {
    revision_id: "txt1",
    location_id: "txt1",
    root_id: "ssd",
    root_label: "Studio SSD",
    relpath: "notes/Session Notes.md",
    display_name: "Session Notes.md",
    ext: "md",
    kind: "document",
    size_bytes: 2048,
    mtime_ns: 0,
    online: true,
    availability: "online",
    digest: "txt-digest",
    why: [],
    metadata: {},
    link_count: 0,
  };
  const items = [pdfItem, videoItem, badVideoItem, textItem];
  const detail = (id: string) => {
    if (id === "pdf1")
      return {
        item: pdfItem,
        segments: [
          {
            id: "n1",
            kind: "name",
            locator: "path",
            summary: "filename alias secret-token-do-not-show",
          },
          {
            id: "t0",
            kind: "text",
            locator: "meta:title",
            summary: "Motif Field Guide",
          },
          {
            id: "t1",
            kind: "text",
            locator: "page:1",
            summary: "This is page 1 of the Motif Field Guide document.",
          },
          {
            id: "t2",
            kind: "text",
            locator: "page:2",
            summary:
              "This second page contains the searchable needle phrase for testing.",
          },
          {
            id: "t3",
            kind: "text",
            locator: "page:3",
            summary: "This is page 3 of the Motif Field Guide document.",
          },
          {
            id: "o1",
            kind: "outline",
            locator: { page: 1, level: 0 },
            summary: "Introduction",
          },
          {
            id: "o2",
            kind: "outline",
            locator: { page: 2, level: 1 },
            summary: "Search & Results",
          },
        ],
        path_history: [],
        incoming: [],
        outgoing: [],
      };
    if (id === "video1")
      return {
        item: videoItem,
        segments: [
          {
            id: "v1",
            kind: "shot",
            locator: { start_ms: 0, end_ms: 600 },
            summary: "Opening slate",
          },
          {
            id: "v2",
            kind: "shot",
            locator: { start_ms: 900, end_ms: 1500 },
            summary: "Blue block crosses frame",
          },
          {
            id: "v3",
            kind: "speech",
            locator: { start_ms: 300 },
            summary: "Welcome to the blue block test.",
          },
        ],
        path_history: [],
        incoming: [],
        outgoing: [],
      };
    if (id === "video2")
      return {
        item: badVideoItem,
        segments: [],
        path_history: [],
        incoming: [],
        outgoing: [],
      };
    return {
      item: textItem,
      segments: [
        {
          id: "p1",
          kind: "text",
          locator: "para:1",
          summary:
            "Session notes: keep the low end restrained and let the vocal breathe.",
        },
        {
          id: "p2",
          kind: "text",
          locator: "para:2",
          summary: "Next pass: tighten the transition into the final chorus.",
        },
      ],
      path_history: [],
      incoming: [],
      outgoing: [],
    };
  };

  await page.unroute("**/api/v1/**");
  await page.route("**/api/v1/**", async (route) => {
    const req = route.request();
    const u = new URL(req.url());
    const p = u.pathname.slice(8);
    const serve = (buf: Buffer, contentType: string) => {
      const range = req.headers().range;
      if (!range)
        return route.fulfill({
          status: 200,
          headers: { "Accept-Ranges": "bytes" },
          contentType,
          body: buf,
        });
      const m = range.match(/bytes=(\d+)-(\d*)/);
      const start = m ? Number(m[1]) : 0;
      const end =
        m && m[2] ? Math.min(Number(m[2]), buf.length - 1) : buf.length - 1;
      return route.fulfill({
        status: 206,
        headers: {
          "Accept-Ranges": "bytes",
          "Content-Range":
            "bytes " + start + "-" + end + "/" + buf.length,
        },
        contentType,
        body: buf.subarray(start, end + 1),
      });
    };
    if (p === "events")
      return route.fulfill({
        status: 200,
        contentType: "text/event-stream",
        body: ": keepalive\n\n",
      });
    if (p.startsWith("preview/file/pdf1"))
      return serve(pdf, "application/pdf");
    if (p === "preview/video/video2")
      return route.fulfill({
        status: 200,
        contentType: "video/webm",
        body: Buffer.from("not a playable video"),
      });
    if (p.startsWith("preview/video/")) return serve(video, "video/webm");
    if (p === "status")
      return route.fulfill({
        json: {
          version: "0.1.5",
          update: {
            current: "0.1.5",
            latest: "0.1.5",
            status: "current",
            auto: true,
            channel: "stable",
            can_install: true,
          },
          ui_sync: {
            enabled: true,
            active: true,
            status: "synced",
            hash: "a1b2c3d4e5f60718",
            source: "sync-host.local:47291",
          },
          roots: [
            {
              id: "ssd",
              label: "Studio SSD",
              mount_path: "/studio",
              online: true,
              file_count: 4,
            },
          ],
          indexing: {
            percent: 100,
            scanned: 4,
            total: 4,
            paused: false,
            stages: [],
            attention: [],
          },
          extensions: [],
        },
      });
    if (p === "search") {
      const kind = u.searchParams.get("kind") || "";
      const q = (u.searchParams.get("q") || "").toLowerCase();
      let list = items;
      if (kind) list = list.filter((i) => i.kind === kind);
      if (q)
        list = list.filter(
          (i) =>
            i.display_name.toLowerCase().includes(q) ||
            i.relpath.toLowerCase().includes(q),
        );
      return route.fulfill({
        json: {
          items: list,
          total: list.length,
          chips: [],
          next_cursor: null,
        },
      });
    }
    if (p.startsWith("item/"))
      return route.fulfill({
        json: detail(decodeURIComponent(p.slice(5))),
      });
    if (p === "local/suggestions")
      return route.fulfill({ json: { suggestions: [] } });
    return route.fulfill({ json: { ok: true } });
  });
  await page.reload();
  await expect(page.getByTestId("item-video1")).toBeVisible();
}

test("PDF reader renders real pages, searches, jumps via outline, and hides name segments", async ({
  page,
}) => {
  await setupReaderApp(page);
  await page.getByRole("button", { name: "Documents", exact: true }).first().click();
  await page.getByTestId("item-pdf1").click();
  await expect
    .poll(
      () =>
        page
          .locator(".pdf-canvas")
          .evaluate((c) => (c as HTMLCanvasElement).width),
      { timeout: 15000 },
    )
    .toBeGreaterThan(100);
  await expect(page.locator(".media .nav")).toHaveCount(0);
  await expect(page.locator(".pdf-page-total")).toContainText("3");
  await expect(
    page.getByRole("button", { name: "Open externally" }),
  ).toBeVisible();

  await page.getByLabel("Search in PDF").fill("needle");
  await expect(page.getByLabel("Page number")).toHaveValue("2", {
    timeout: 10000,
  });
  await expect(page.locator(".pdf-search-count")).toHaveText("1/1");

  await page.getByRole("button", { name: "Next page" }).click();
  await expect(page.getByLabel("Page number")).toHaveValue("3");
  await page.getByRole("button", { name: "Previous page" }).click();
  await expect(page.getByLabel("Page number")).toHaveValue("2");

  await page.locator(".pdf-canvas").click({ position: { x: 60, y: 60 } });
  await page.keyboard.press("ArrowLeft");
  await expect(page.getByLabel("Page number")).toHaveValue("1");

  await page.getByRole("button", { name: "Zoom in" }).click();
  await expect(page.locator(".pdf-zoom-level")).not.toHaveText("Fit");
  await page.getByRole("button", { name: "Toggle fit width" }).click();
  await expect(page.locator(".pdf-zoom-level")).toHaveText("Fit");
  await page.getByRole("button", { name: "Rotate 90°" }).click();

  await page.getByRole("button", { name: "Text", exact: true }).click();
  await expect(page.locator(".doc-block")).toHaveCount(4);
  await expect(page.locator(".doc-text-body")).not.toContainText(
    "secret-token-do-not-show",
  );
  await expect(
    page.getByRole("button", { name: "Copy text" }),
  ).toBeVisible();
  await page.getByLabel("Filter text").fill("needle");
  await expect(page.locator(".doc-block")).toHaveCount(1);
  await expect(page.locator(".doc-text-body")).toContainText(
    "searchable needle phrase",
  );

  await page.getByRole("button", { name: "Outline", exact: true }).click();
  await expect(page.locator(".doc-outline-item")).toHaveCount(3);
  await page.getByRole("button", { name: /Search & Results/ }).click();
  await expect(page.getByLabel("Page number")).toHaveValue("2");
  await expect
    .poll(
      () =>
        page
          .locator(".pdf-canvas")
          .evaluate((c) => (c as HTMLCanvasElement).width),
      { timeout: 15000 },
    )
    .toBeGreaterThan(100);

  await page.getByTestId("item-txt1").click();
  await expect(page.locator(".doc-text-body")).toContainText("Session notes");
  await expect(page.getByRole("button", { name: "Copy", exact: true })).toBeVisible();
});

test("video player streams media, seeks and plays from segments, and falls back for unsupported codecs", async ({
  page,
}) => {
  await setupReaderApp(page);
  await page.getByRole("button", { name: "Video", exact: true }).first().click();
  await page.getByTestId("item-video1").click();
  const video = page.locator(".vplayer-stage video");
  await expect(video).toBeVisible();
  await expect(page.locator(".vplayer-badge")).toContainText("160 × 90 · VP8");
  await expect(page.locator(".inspector-video video")).toHaveCount(1);
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).readyState), {
      timeout: 10000,
    })
    .toBeGreaterThanOrEqual(1);
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).duration))
    .toBeGreaterThan(1);
  await expect(page.locator(".vplayer-time")).toContainText("/");

  await page.locator("[data-video-play]").click();
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).currentTime), {
      timeout: 5000,
    })
    .toBeGreaterThan(0.1);
  await expect(page.locator("[data-video-play]")).toHaveAttribute(
    "aria-label",
    "Pause",
  );
  await page.locator("[data-video-play]").click();
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).paused))
    .toBe(true);

  await page.getByRole("button", { name: "Playback speed 1×" }).click();
  await expect(page.locator(".vplayer-speed")).toHaveText("1.25×");
  await page.getByRole("button", { name: "Loop off" }).click();
  await expect(page.getByRole("button", { name: "Loop on" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );

  await page.getByText("Blue block crosses frame").click();
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).currentTime))
    .toBeGreaterThan(0.85);
  await expect
    .poll(() => video.evaluate((v) => !(v as HTMLVideoElement).paused))
    .toBe(true);
  await page.locator("[data-video-play]").click();

  await page.getByRole("button", { name: "Timeline", exact: true }).click();
  await expect(page.locator(".trackline")).toHaveCount(2);
  await page
    .locator(".trackline button", { hasText: "Opening slate" })
    .click();
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).currentTime))
    .toBeLessThan(0.9);
  await expect
    .poll(() => video.evaluate((v) => !(v as HTMLVideoElement).paused))
    .toBe(true);
  await page.locator("[data-video-play]").click();

  await page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  });
  await page.keyboard.press("Space");
  await expect
    .poll(() => video.evaluate((v) => !(v as HTMLVideoElement).paused))
    .toBe(true);
  await page.keyboard.press("Space");
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).paused))
    .toBe(true);
  await page.keyboard.press("ArrowRight");
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).currentTime))
    .toBeGreaterThan(1.4);
  await page.keyboard.press("Shift+ArrowLeft");
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).currentTime))
    .toBeLessThan(1);
  await page.keyboard.press("m");
  await expect
    .poll(() => video.evaluate((v) => (v as HTMLVideoElement).muted))
    .toBe(true);

  await page.getByTestId("item-video2").click();
  await expect(page.locator(".vplayer-notice h3")).toHaveText(
    "This video format/codec isn't supported by the built-in player",
  );
  await expect(page.locator(".vplayer-codec")).toContainText("ProRes 422 HQ");
  await expect(
    page.getByRole("button", { name: "Open in system player" }).first(),
  ).toBeVisible();

  await page.getByRole("button", { name: "Library", exact: true }).first().click();
  const videoCard = page.getByTestId("item-video1");
  await expect(videoCard.locator("video.thumb-video")).toHaveCount(1);
  await expect(videoCard.locator("img")).toHaveCount(0);
  await expect(videoCard.locator(".stamp")).toHaveText("0:01");
  const pdfCard = page.getByTestId("item-pdf1");
  await expect(pdfCard.locator(".doc-card-thumb")).toHaveCount(1);
  await expect(pdfCard.locator("img")).toHaveCount(0);
  await expect(pdfCard.locator(".stamp")).toHaveText("3p");
});
