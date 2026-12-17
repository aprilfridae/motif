# Motif

Standalone local-first creative media catalog, provenance tracker, and search workspace built in Rust, SQLite, and React/TypeScript (Tauri 2 ready).

## Reference Materials
All finished engineering plans, research lab fixtures, interactive HTML prototype, and 11 UI designs live in [docs/engineering](docs/engineering/):
- [Motif-Implementation.md](docs/engineering/Motif-Implementation.md)
- [Motif-Implementation.pdf](docs/engineering/Motif-Implementation.pdf)
- [Motif-Workspace.html](docs/engineering/Motif-Workspace.html)
- `UI-0.png` through `UI-10.png`
- `lab/` (executable SQLite contract `catalog.sql` / `check.py`, audio evaluation scripts & rankings)

## Architecture

```
Desktop (React/TS/Tauri)   Launcher (Ctrl+K)   Host Adapters   MCP Agent (stdio)
            \                     |                 |                /
             +--------------------+-----------------+---------------+
                                  |
                            crates/broker
                 (scoped grants, query routing, streaming previews)
                          /                  \
             crates/catalog               crates/watch + crates/jobs
         (SQLite WAL + FTS5)           (reconcile, notify, leases, workers)
                    |
         readers/flp, readers/gltf, crates/query (exact, FTS5, 90-d DSP)
```

### Workspace Layout
- `crates/catalog`: Four-identity SQLite WAL catalog (`root`, `location`, `content`, `revision`, `segment`, `words` FTS5, `edge`, `job`, `grant`, `receipt`, `manual_decision`).
- `crates/reader-api`: Shared read-only bounded reader contract aligned with `sdk/wit/reader.wit`.
- `crates/watch`: Volume-aware directory scanner, `reconcile(root, cursor) -> ScanReport`, live `notify` watcher with 750 ms settle debounce, offline/missing/permission separation.
- `crates/query`: Query parser (`bpm:`, `key:`, quotes, exclusions), exact + FTS5 lexical search, RRF fusion, WAV decoder, multi-res peak pyramid, and 90-value spectral/envelope timbre similarity.
- `crates/broker`: Scoped authorization grants, cursor validation, search/neighbors/preview endpoints, Unix socket & local HTTP service (`apps/service`).
- `crates/jobs`: Durable job leases, monotonic attempts, atomic publish (`stale_publish`).
- `readers/flp`: FL Studio `.flp` & zipped project sample/metadata reader (event 196, FL 25.2.4+ event 172 handling, path tokens).
- `readers/gltf`: glTF 2.0 / GLB scene, mesh, material, texture, and buffer reference reader.
- `apps/desktop`: Graphite desktop workspace matching `UI-0.png`–`UI-10.png` (`#0A0A0B` canvas, `#101011` rails, `#232325` selection, `#8CB9FF` accent, `#515154` 1px outlines, Inter).
- `apps/mcp`: Scoped read-only stdio MCP server (`motif_search`, `motif_inspect`, `motif_links`, `motif_excerpt`, `motif_status`).
- `sdk/wit/reader.wit`, `tools/motif-dev`, `hosts/blender`, `eval/`: Platform contract, SDK tooling, Blender receipt adapter, and evaluation harness.

## Decision Log
- **2026-12-16 (Lead / Neon):** Copied `Motif-Companion.zip` contents and `Motif-Implementation.pdf` into `docs/engineering/` leaving the original planning folder untouched.
- **2026-12-16 (Lead / Neon):** Selected `rusqlite` with `bundled` feature so SQLite 3.47+ with FTS5 and WAL is self-contained across Linux and Windows without external C library setup.
- **2026-12-16 (Lead / Neon):** Selected `blake3` for streaming content digests and pure-Rust WAV/FLAC decoding + 90-value spectral/envelope DSP so Milestone A audition and similarity work offline with zero Python/GPU dependency.
- **2026-12-16 (Lead / Neon):** Orchestrated GPT-6.3-Astra across isolated `worktree_swarm` branches for independent crates (`catalog`, `watch`, `reader-api`, `readers/flp`, `readers/gltf`, `query`, `jobs`, `sdk`+`motif-dev`, `lineage`, `apps/desktop`) and a dedicated Neon Performance Engineer subagent for hot-path optimization and benchmarking.
- **2026-12-16 (Lead / Neon):** Preserved exact Fridae-derived graphite visual tokens from `docs/engineering/Motif-Workspace.html` and `UI-0.png`–`UI-10.png`.
- **2026-12-16 (Perf / Neon):** Added denormalized `location.head_rev` pointer with covering indexes, `Catalog::observe_batch`, rayon parallel hashing in `watch::reconcile`, bulk PCM16 decoding + branchless peak pyramids, thread-local paired real-FFT packing in `dsp::timbre_vector`, and runtime AVX2/FMA + min-heap `top_k_similar` / `top_k_similar_unit`.
- **2026-12-16 (UI / Neon):** Ported Fridae's component & motion system (`slide.ts` cubic Hermite `.slide-hi` gliding highlight, `SlideTabs`, `Grow` accordion, curved frosted-glass `SideDrawer` with Bezier `tab.ts` geometry, clip-path `FridaePlayButton`, starry `FridaeSendButton`, `FridaeSwitch`, frosted command palette, liquid-glass tokens) into `apps/desktop/src/fridae/`, replaced the Motif logo with the user's tri-lobe organic SVG mark (`public/motif-logo.svg` + `MotifLogo`), and built the Brand.ai-inspired liquid metaball indexing/loading animation (`MotifMetaballLoader`). Hosted persistently over LAN/VPN with Vite HMR live UI sync via `systemd --user`.
- **2026-12-16 (UI / Neon):** Added Fridae `SideHead` (`← motif →` + twinkling sky + Back/Forward history) and shipped Concept A (user sign-off): split **Library**, **Links**, **Storage** (Indexing & Drives), and **Settings** (Extensions & Preferences) into 4 distinct top-level panels switched via the bottom Fridae `SlideTabs` dock, each with its own dedicated sidebar navigation and main workspace.
- **2026-12-16 (Release / Neon):** Refactored `apps/service` into `motif_service` library + `motifd` binary and embedded it in-process inside the Tauri 2 desktop app (`apps/desktop/src-tauri/`), generated cross-platform icons (`.icns`, `.ico`, PNGs) from the Motif SVG logo, added native folder enrollment ("Add folder") in Storage, and wired `.github/workflows/checks.yml` + `.github/workflows/release.yml` for macOS Universal (`.dmg`), Windows x64 (`.exe`/`.msi`), and Linux x64 (`.AppImage`/`.deb`).
- **2026-12-16 (Release / Neon):** Published Motif `v0.1.0` on `https://github.com/aprilfridae/motif/releases/tag/v0.1.0` with native desktop installers for macOS Universal (`.dmg`, `.app.tar.gz`), Windows x64 (`-setup.exe`, `.msi`), and Linux x64 (`.AppImage`, `.deb`, `.rpm`); fixed Windows UTF-8 `/` relpath encoding, Windows content-based move pairing (`reconcile.rs` + `catalog/src/revisions.rs`), and macOS watch tests.
- **2026-12-16 (Release / Neon):** Removed auto-seeded fake demo files from the Tauri desktop app (`v0.1.1`), added automatic cleanup of legacy `v0.1.0` `sample-workspace` roots on startup, added first-run local folder onboarding with native OS picker + detected local folders (`/api/v1/local/suggestions`), added root removal (`/api/v1/roots/{id}/remove`), added local image previews (`/api/v1/preview/file/{rev}`) and multi-format audio MIME types, and granted full local path open scope in Tauri capabilities.
- **2026-12-17 (Release / Neon):** Ported Fridae's verified auto-updater (`apps/service/src/updater.rs` + macOS `--apply-update` atomic `ditto` bundle swap in `src-tauri/src/main.rs` + Linux AppImage atomic rename + Windows silent NSIS `/S` + sidebar footer update pill) and instant LAN/Tailscale Live UI Sync (`apps/service/src/ui_sync.rs`, SSE `/api/v1/events`, deterministic `assets/app.js` + `assets/app.css` Vite build with `manifest.json`, CSS-only zero-reload hot-swap, SHA-256 atomic `ui-live` staging, `kit_hash` upgrade invalidation, and Settings -> About & Updates controls). Added private-repo release proxy endpoints (`/api/v1/releases/latest`, `/api/v1/releases/dev`, `/api/v1/releases/asset`) on the sync host so desktop auto-updates work over LAN/Tailscale even while `aprilfridae/motif` stays private. Also fixed `MemoryCatalogSink::observe_move` (`crates/watch/src/sink.rs`) for Windows CI parity.
- **2026-12-17 (UX & Search / Neon):** Shipped `v0.1.3` addressing all 6 user feedback items: (1) natural-language media-intent & conversational stop-word search + fuzzy/typo matching + embedded audio tag (ID3v2/FLAC/WAV) and `.lrc`/`.srt`/`.vtt` lyric indexing (`crates/broker/src/indexer.rs`, `service.rs`) with matched lyric excerpts; (2) native macOS `Overlay` titlebar (`hiddenTitle: true`, `trafficLightPosition: {16, 24}`, Fridae 3-column `.side-top.mac`, `data-tauri-drag-region`, aligned 48px header); (3) true in-place React hot-swap (`assets/app-shell.js` + CSS-only hot-swap, zero full-page reload or WebView flash); (4) Brand.ai-exact 12-node liquid metaball morph loader matching Pinterest pin `569353577913600227`; (5) exact `@fridae/ux` `Geist-Variable.woff2` typography, exact `.slide-hi` glass highlight (`--hl-rim: var(--line)`, `8px` radius, monochrome switch), and Fridae-styled Spotlight Quick Search (`Cmd/Ctrl+K` or `/`) with grouped results, underlined match marks, lyric snippets, and `Space` inline audio audition.
- **2026-12-17 (macOS LAN Fix / Neon):** Added `apps/desktop/src-tauri/Info.plist` with `NSLocalNetworkUsageDescription` and `NSAppTransportSecurity` (`NSAllowsLocalNetworking`) so macOS Sequoia prompts and allows `Motif.app` to reach a configured LAN sync host, surfaced primary host socket errors clearly in `ui_sync.rs`, and added `releases/latest` fallback on the `dev` update channel proxy (`v0.1.4`).
- **2026-12-17 (Spotlight Option B / Neon + GPT-6.3-Astra):** Built 3 interactive Command+Space mockups via GPT-6.3-Astra (`docs/mockups/cmd-space-{a,b,c}.html`); user signed off on **Option B (Spotlight + Live Audition Split)** using the real Motif 6-petal SVG logo (`MotifLogo`). Implemented Option B directly in `apps/desktop/src/Launcher.tsx` + `apps/desktop/src/fridae/fridae.css` + `AppShell.tsx` (`Cmd/Ctrl+K`, `Cmd/Ctrl+Space`, `/`) and live-synced to connected desktop apps.
- **2026-12-17 (Public Repo Hygiene / Neon):** Scrubbed private LAN/Tailscale IPs, internal hostnames, and local build paths from source, config, and `sdk/fixtures/gltf/reader.wasm`; wired optional `MOTIF_DEFAULT_SYNC_SERVERS` secret injection in `.github/workflows/release.yml`.
- **2026-12-17 (Semantic Audio + Milestone D1 + Live Watcher / DeepSeek 4.1 Flash + GPT-6.3-Astra + Neon):**
  - Orchestrated **DeepSeek 4.1 Flash (`opencode-go/deepseek-v4.1-flash`)** across isolated `worktree_swarm` workers to build: (1) pure-Rust universal multi-format audio decoding via `symphonia` (`wav`, `flac`, `mp3`, `m4a`, `aac`, `ogg`/`oga`, `aif`/`aiff`/`aifc`, `caf`, `alac`, embedded tags/lyrics) + native SMF MIDI parser; (2) pure-Rust physical acoustic intelligence (`crates/query/src/audio_intel.rs`) & 32-d semantic audio-text engine (`crates/query/src/semantic.rs`, 510 producer-language phrases, real BPM autocorrelation, real Krumhansl-Schmuckler musical key, blind-filename semantic retrieval so queries like `"distorted bass"` work with zero tags); (3) Milestone D1 pure-Rust Design (`png`/`jpg`/`webp`/`gif`/`bmp`/`svg`/`psd` layer names & dominant color swatches) & `FlateDecode` PDF text readers (`crates/broker/src/media_readers.rs`); (4) `LiveWatchManager` background folder watching with `catalog_changed` SSE + universal HTTP Range & cached AIFF/CAF WAV-transcoded audio streaming (`apps/service/src/{live_watch.rs,audio_stream.rs}`).
  - Ran adversarial **GPT-6.3-Astra (`effort: "high"`)** review and fixed all P0/P1/P2 findings via 4 parallel **DeepSeek 4.1 Flash** workers + lead integration: digital silence gating, >30s distributed active-window analysis, flat-top clipping plateau detection, pitched-band key gate, negative queries (`bass -distorted`), conjunctive multiword scoring, `mp4`/`webm` video separation, signed `i8` MIDI SMPTE timing, MP4 `ilst` type-flag masking, iterative bounded PDF/PSD/raster limits (no recursion / DoS), symlink-safe live-head previews, `allow_excerpts` redaction, digest-cache lyric preservation, localhost/LAN CORS hardening, pause-safe live-watch dirty queue, RFC 9110 range clamping, and bounded single-flight WAV transcode cache.
  - Ran **Neon Performance Optimizer**: paired real-FFT packing & precomputed spectral/chroma LUTs in `audio_intel.rs`, `rayon` multi-core parallel decode+DSP + atomic SQLite transactions in `indexer.rs`, and a self-invalidating in-memory `SemanticAudioCache` in `service.rs` (85.2× faster semantic search at 10k tracks, 4.17× faster multi-file indexing).

## Benchmarks (Baseline vs Neon Optimized)
Measured in `--release` mode via `cargo run --release -p motif-bench` on Debian 13 Linux x86_64 (4-core Intel i5-6500T, local SQLite WAL):

| Workload | Metric | BEFORE | AFTER | Speedup |
|---|---|---:|---:|---:|
| **`semantic_search_10k`** (10k audio tracks, 30 queries) | p50 / p95 / QPS | 831.531 ms / 1,002.959 ms / 1.15 qps | **9.757 ms / 12.269 ms / 102.52 qps** | **85.2× p50 / 89.1× qps** |
| **`broker_index_audio_50`** (50 distinct 1s WAVs end-to-end) | Total / Rate | 131.73 ms (379.6 files/s) | **31.58 ms (1,583.1 files/s)** | **4.17×** |
| **`audio_intel_100`** (100 × 1–2s tracks, full BPM/key/32-d) | Total / Per-file | 282.08 ms / 2.821 ms (354.5 f/s) | **179.22 ms / 1.792 ms (558.0 f/s)** | **1.57×** |
| **`ingest_10k`** (10k files, SQLite WAL) | Total / Rate | 1,966.64 ms (5,085 files/s) | **226.40 ms (44,169 files/s)** (`observe_batch`) | **8.69×** |
| **`exact_100k`** (200 warm queries @ 100k rows) | p50 / p95 / QPS | 54.742 ms / 60.169 ms / 18.0 qps | **0.034 ms / 0.046 ms / 30,175 qps** | **1,610× p50** |
| **`fts_100k`** (200 warm phrases @ 100k rows) | p50 / p95 / QPS | 2.978 ms / 3.529 ms / 343.6 qps | **1.776 ms / 2.067 ms / 551.7 qps** | **1.68× p50** |
| **`watch_reconcile_2k` (cold)** (2k real files) | Total / Rate | 395.84 ms (5,053 files/s) | **55.05 ms (36,331 files/s)** | **7.19×** |
| **`watch_reconcile_2k` (warm)** (2k unchanged) | Total / Rate | 95.34 ms (20,979 files/s) | **20.49 ms (97,609 files/s)** | **4.65×** |
| **`audio_dsp_100`** (100 × 1s 48kHz WAV+peaks+90-d) | Total / Per-file | 262.87 ms / 2.629 ms | **45.18 ms / 0.452 ms (2,213 files/s)** | **5.82×** |
| **`dsp_scan_100k`** (`top_k_similar`, top-20 × 50) | p50 / p95 | 15.956 ms / 17.143 ms | **2.220 ms / 2.246 ms (45.05 Mvec/s)** | **7.19× p50** |
| **`dsp_scan_100k_unit`** (`top_k_similar_unit`) | p50 / p95 | *(15.956 ms baseline)* | **1.930 ms / 1.955 ms (51.78 Mvec/s)** | **8.27× p50** |
