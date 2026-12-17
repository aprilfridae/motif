import { test, expect } from "@playwright/test";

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
