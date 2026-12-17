# Motif implementation plan

**First build a searchable catalog that can explain a real project.** Give it a folder containing an FL Studio session, its samples, a 3D scene and a finished video. Search for a drum hit, audition it, open the projects that use it and see which links still work after moving the folder. Make that work before paying for training or building a plugin marketplace.

The first release should run on a Windows producer’s computer, even offline. The same local service should answer the desktop, a keyboard launcher, creative apps and AI agents. The interface can grow one discipline at a time. All readers must describe the same files, versions and relationships from day one.

### Four decisions that determine the build

1. **Use one small shared model first.** Test EmbeddingGemma 2 at full vector length with quantized weights. Keep names, exact lyrics, measured tempo, project references and duplicate detection independent. They answer questions a similarity score cannot settle.
2. **Build a separate path for short sounds.** On two small libraries DigUp indexed audio for only 35 of 80 files. A cheap signal comparison found the right drum family first 27 times out of 32. The best neural result in that test was 17. Ship audition, filters and example search early. Free-text timbre search still needs work.
3. **Make the distinction between evidence and guesses visible.** When a project names a WAV, Motif can show the reference. When a video sounds like that WAV, it can suggest a connection. Only an observed export job can directly bind the delivery to a specific project version in this design.
4. **Prove the extension model twice.** Build a music reader and a 3D reader against one public contract. Ask an independent developer to add a third format without editing the app. Open the registry once installation, rollback and access limits work.

### What it will take

Budget **4–6 engineer-weeks for the first working slice**, **16–24 cumulative for a useful private alpha**, and **32–48 cumulative for a Windows beta** with offline FL Studio project reading and drag, plus in-app Blender and Premiere pilots. These are planning estimates with explicit cut lines later in this document. They assume experienced developers, access to the target applications and existing models. Broader host and operating system coverage is a continuing program.

**Evidence key.** Local means a test run for this document. Published means a result reported by the linked source. A target, recommendation or mockup is proposed work. This document includes real experiments and interface prototypes. No Motif desktop service, production plugin or trained model has been shipped.

## Which model should handle each job?

An embedding turns a piece of media into a list of numbers. A nearby item can look or sound similar. It might still be the wrong file. For that reason the application must route each question to the cheapest method capable of answering it, then show the reason for the result.

| User’s question | First implementation | What could replace or extend it |
|---|---|---|
| “Where is kick_017?” | Indexed path, exact stem, punctuation-preserving lookup | Typo and prefix search only after exact results |
| “Find fog over a ridge” | EmbeddingGemma 2 on stills, shot previews and rendered scenes | Clipstral 1B if it finds more actions and difficult images |
| “What looks like this chair?” | Six rendered views plus material and dimension filters | OpenShape if the shape is lost in rendered styles |
| “What sounds like this hit?” | Compare spectrum and amplitude over time | Learned timbre ranking after a larger blind test |
| “A dry, dark snare” | Tags, normalized pack names, audio features and shared vectors | CLAP variants and a producer-labeled ranker |
| “Find this spoken phrase” | Whisper small INT8 on CPU, timed text search | Whisper turbo on GPU, large-v3 for quality comparison |
| “Where did I sing this line?” | Compare HeartTranscriptor on vocal tracks and Qwen3-ASR on mixes | Align the words only after proving transcription quality |
| “Where’s this phrase on a page?” | Native text boxes, PP-OCRv6 small for scans | Larger OCR or layout model on failed regions only |
| “Which project used it?” | Reverse lookup of reader and host records | Fingerprints for possible matches, always labeled |

### Why start with EmbeddingGemma 2?

The [Google model card](https://huggingface.co/google/embeddinggemma-2) describes 740 million parameters divided into a 270M text backbone, 170M vision and 300M audio encoders. The 768-number output gives one starting point for cross-format queries. The downloadable Q8 pair we tested totals 864,676,480 bytes. A text-only query process can stay warm while a separate process handles heavy media. Test whether each runtime really leaves unused weights unloaded.

Google reports 61.36 on multilingual MTEB v2, 57.28 image Hit@1 and 50.67 video Hit@1 on MMEB v2, plus 69.54 retrieval MRR@10 on MSEB. These are **different metrics on different datasets**, using the full-precision checkpoint. None measures our Q8 build on FL samples. The [technical paper](https://arxiv.org/abs/2610.37364) and model card are the reference for input formatting. Treat the runtime as part of the experiment.

### When a second model is justified

Use the smaller system whenever a comparison is inconclusive. A new model costs disk, download time, RAM and reindexing time on every machine. Demand a measurable gain on the exact query family, no serious regressions on other tasks and a fallback when the worker is unavailable. The audio and visual chapters specify separate pass marks. They are recommendations for the pilot.

For long documents benchmark [Qwen3-Embedding-0.6B](https://huggingface.co/Qwen/Qwen3-Embedding-0.6B), Apache-2.0, 1,024 dimensions and 32K context. Use its instructed query format and keep headings and page boundaries even with that context. More context cannot locate the right paragraph by itself. Compare top-10 results on briefs, code, mixed languages and short queries. Keep the common encoder unless the second index justifies its cost.

For English prose, test [Ettin 32M](https://huggingface.co/cross-encoder/ettin-reranker-32m-v1) on the top 20 passages after retrieval. Its card reports 0.5779 versus 0.5940 for Qwen3 Reranker 0.6B on English MTEB v2 retrieval nDCG@10. Try the larger [Qwen reranker](https://huggingface.co/Qwen/Qwen3-Reranker-0.6B) for multilingual use. Run neither on exact IDs. Limit added warm latency to 150 ms and require a 0.03 gain in judged top-ten quality. If it times out, keep the original order. A reranker can only reorder items already found.

### Example of a complete answer

A producer asks for “the soft 90 BPM piano I used in North.” Parse the project as a collection, the instrument and adjective as descriptions, and tempo as a transparent range. Use the recorded project links to find eligible revisions. Rank by names, tags and audio similarity. Return the actual occurrence, a playable region and a link to the source session.

If no result meets every requirement, show which constraint ruled candidates out. Offer “include unknown tempo” or “include half-time.” Never silently broaden a project or permission boundary. The desktop and the agent should agree on the results, even though the agent may see fewer fields.

### Six terms used throughout the plan

| Term | What it means in Motif |
|---|---|
| DSP | Digital signal processing. Measure the sound directly, for example how fast it fades away. |
| ASR / OCR | Automatic speech recognition listens for words. Optical character recognition reads them from pictures. |
| Reader / adapter | A reader examines a saved file. An adapter talks to a running application. |
| SDK | The software development kit. It gives community authors examples, contracts and tests for teaching Motif a format. |
| MCP | Model Context Protocol. It lets an AI assistant call approved search tools using the same catalog. |
| Receipt | A record tying an actual completed export job to its output and the project state it used. |

## What actually worked on the test machine

**Local finding.** A general search engine can discard the exact sounds a producer cares about before an AI model sees them. DigUp’s Linux beta extracted an audio vector for 32 of 48 orchestral clips and just 3 of 32 drum hits. It recorded names for skipped files. An exact name could still find them. Its [portable audio extractor](https://github.com/ARahim3/DigUp/blob/dc2651ad8299160bbe91e972f857e1a1599a8419/Sources/DigUpKit/Platform/Portable/Media%2BPortable.swift) defaults to a two-second minimum and an energy threshold. Sensible for long recordings, expensive for one-shots.

### Test 1 • Can the sound itself answer a text query?

I used 12 instrument classes with four examples each from [Sonatina Symphonic Orchestra](https://github.com/peastman/sso/tree/825e240ee518103e11903c49f42983914ed713cc), plus eight drum categories across LM-2, TR-505, TR-808 and TR-909 Detroit from [Oramics Sampled](https://github.com/oramics/sampled/tree/84d3405e107ad52986e7ca99af6a4ed3efe205de). All 80 file digests were distinct. Selection came from paths. Some sounds share a recording family or loop variant. This is a small diagnostic with imperfect labels.

Each library was searched separately. Rename files to numbers. Ask for each class by name, then repeat with “a recording of” in front. Count how many of the four correct examples appear in the first four results. The table totals those hits across queries. Missing candidates count as misses. Higher is better.

| Method | Orchestra, bare / expanded | Drums, bare / expanded |
|---|---:|---:|
| Only vectors DigUp extracted | 6 / 7 of 48 | 3 / 3 of 32 |
| Fill skipped clips with repeated audio | 11 / 13 of 48 | 7 / 4 of 32 |
| Same vectors shortened to 256 values | 12 / 10 of 48 | 8 / 4 of 32 |
| LAION larger CLAP music | 4 / 4 of 48 | 4 / 4 of 32 |
| Equal rank fusion, full vectors + CLAP | 6 / 8 of 48 | 6 / 6 of 32 |

Four hits per column is the expected total for uniformly random full rankings with these balanced classes. The original drum pool has just three eligible files. Do not compare its ceiling directly to the full-ranking chance count. Padding restored coverage but left poor text discrimination. For example, the extended 768-dimensional version returned **zero violins in the first four** for “violin.” More downloads or blindly combining the models would have been a poor first investment.

### Test 2 • What if the producer starts with a sound?

Take each drum hit in turn. Remove every sample from its own machine and search the 24 remaining hits. The right family occurs three times. A kick from the 808 can match kicks from the other three machines. No text or filenames participate.

| Signal | Right first / 32 | At least one in top three / 32 | Hits / 96 |
|---|---:|---:|---:|
| Spectrum and envelope | **27** | **31** | **64** |
| EmbeddingGemma 2, extended | 16 | 28 | 39 |
| Larger CLAP music | 17 | 25 | 31 |

The cheap method trims leading quiet samples, takes at most two seconds at 32 kHz mono and splits it into 40 windows of 50 ms. Sum power across 25 log-spaced bands for the whole sound and its first 100 ms. Append the 40 energy values. Normalize total energy, apply log compression and rank these 90 values by cosine similarity. Store trim offsets for comparison only. Always audition the original.

**Decision.** Give the Audio panel a “find similar” action based on this method. Let users drop a sound or choose a representative from a pack. For text-only queries test a small bank of rights-cleared examples per label and compare nearest prototypes to tag search. Hold out the entire machine or pack. A family label does not measure whether a particular kick fits a mix. Collect blind A/B choices for that question. [SampleMatch](https://ismir2022program.ismir.net/poster_211.html) is useful prior work on the distinction.

### How to reproduce it

The reference environment was Debian 13, Intel i5-6500T, four CPU threads, 15 GiB reported RAM, CPU inference. [DigUp 0.7.0 beta 3](https://github.com/ARahim3/DigUp/releases/tag/v0.7.0-beta.3) indexed the orchestra in about 35 seconds and drums in six, skipping many clips. The [Q8 GGUF files](https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/tree/bfcd298762cc34d0357ece5ebdd31791a3a374d8) used llama.cpp b11461. Its log describes experimental audio support. Verify parity with official full precision before drawing conclusions about the model family.

I read the saved half-precision vectors and used DigUp’s worker for prompted queries. For the 45 skipped items I repeated 16 kHz mono with 150 ms gaps, cropping at three seconds. The worker took about 28 additional seconds. This experiment changes both coverage and preprocessing. Compare native short input and zero padding next. [CLAP music](https://huggingface.co/laion/larger_clap_music/tree/a0b4534a14f58e20944452dff00a22a06ce629d1) used its own 48 kHz processor with repeat padding. Cosine search used raw vector ranks, bypassing DigUp’s result threshold, word search and UI. The fusion experiment adds reciprocal ranks with constant 60. These are pipeline comparisons, not a ranking of finished applications.

Recreate the results from saved rankings using `python3 score.py` in the companion lab. The source manifests, recipe scripts and reproduction instructions are included. No private files, audio, weights or installed environments are needed to check the counts.

## Build order, staffing and exit tests

**Start with Windows 11 x64.** The first users should be able to find, preview and trace files during an FL Studio session. Prove portability with a second reader and a Blender adapter. Keep the daemon buildable on Linux from the start. Test macOS file permissions and host packaging before promising a release. Dates depend on access to real projects and host versions.

| Milestone | Effort added | Deliverable and decision |
|---|---:|---|
| A. Working slice | 4–6 engineer-weeks | Watch a folder, search names, audition audio, show FL references, trace a glTF texture. Stop widening format support until moves work. |
| B. Useful search | 6–9 | Hybrid ranking, shared model, example search, thumbnails, shots, timed speech and scored fixtures. Cut any model that misses its gate. |
| C. Private alpha | 6–9 | Keyboard launcher, scoped MCP, links, basic SDK, Blender export records and crash recovery. Test with working creators. |
| D. Creative beta | 8–12 | Detailed panels, design and document readers, Premiere pilot, missing-file candidates and third-party reader trial. |
| E. Windows release candidate | 8–12 | Isolation, signing, rollback, installer, recovery, compatibility matrix and pilot fixes. Release only proven operations. |

**Capacity.** These totals assume one systems engineer, one desktop/ML engineer with media experience and part-time design, QA and host specialists. Two full-time engineers averaging 1.6 effective engineer-weeks per calendar week imply roughly 20–30 calendar weeks for A–E. A solo experienced generalist needs 32–48 productive weeks before interruptions. The low end assumes working native packages and cuts unproven features. Reforecast after A and C. Do not schedule every creative application in that window.

At 40 hours per engineer-week this is 1,280–1,920 engineering hours. Multiply by the actual blended rate. At an illustrative $75/hour the range is $96,000–144,000 before equipment, support, QA, certificates and application seats. A self-built project spends that time instead of hiring it out. A new simple reader might take 1–3 weeks and a new write-capable host integration 4–10 or more, plus regression work per release. Treat these as estimates to replace with pilot measurements.

### First ten working days

**Days 1–2.** Establish a clean workspace, the catalog fixture and a small library with exact expected answers. Get a clean machine to run the tests. Export a reference FLP, a Blender render and an edit using authorized sample projects. Capture supported versions. Run the highest-risk host API probes now, especially export completion and the ability to access the local service.

**Days 3–5.** Finish the first scan, literal filename lookup and file watcher. Verify a rescan is idempotent. Rename a sample with Motif closed, attach a second disk holding a byte-identical copy and unplug the original. Make the UI explain what it knows. Pause other work if the catalog assigns the wrong project to the copy.

**Days 6–8.** Read FL sample paths and glTF references into the same edge representation. Preview WAVs without inference. Run the 32-drum fixture and add 100 fresh one-shots from independent packs. Compare filename, example and model search. Choose what belongs in the first Audio panel.

**Days 9–10.** Demonstrate the path from an audio hit to an FL project and from a texture to a scene in one workspace. Note which results require the host. Save failure examples as tests. Update effort estimates from observed import speed, format failures and plugin constraints.

### Repository map and acceptance procedure

Use a new repository for the app. Paths below are proposed. The ZIP contains a runnable research fixture, not these production packages. Give every component a narrow owner. Keep user files read-only throughout indexing.

| Path | Responsibility |
|---|---|
| crates/catalog, crates/watch | IDs, revisions, migrations, inventory, event replay |
| crates/broker, crates/query | Authorization, cancellation, search, evidence, previews |
| crates/jobs, workers | Scheduling, decode, models, OCR and local storage budgets |
| readers, sdk, tools/motif-dev | Format support and third-party conformance |
| apps/desktop, apps/mcp, hosts | UI, read-only agent adapter and host-specific operations |
| eval, fixtures, tests, packaging | Labeled cases, compatibility, installers and recovery tests |

For each work item below, write its named test and confirm it fails for the intended reason. Implement the listed interface, rerun that test and then run the surrounding suite. Check each change independently. A green mock is insufficient for a host claim. Keep a redacted test log, fixture version and rollback point for each milestone.

### A • Make the catalog useful without a model

- [ ] **A1.** In `crates/catalog/migrations/001.sql` and `src/revisions.rs` implement `observe(root, entry, stat) -> RevisionId`. Adapt the companion fixture. Run `cargo test -p catalog revision_history`. Expect two copies, one shared digest, a new head on overwrite and an intact historical export.
- [ ] **A2.** In `crates/watch/src/reconcile.rs` implement `reconcile(root, cursor) -> ScanReport`. Run `cargo test -p watch offline_replay`. Inject overflow, missing permissions and an unplugged disk. Expect no false deletion and a converged second scan.
- [ ] **A3.** Implement `readers/flp` and `readers/gltf` using the shared extraction contract. Run `cargo test --workspace reference_fixture`. Assert literal paths, repeated occurrences, partial reads and reverse lookups for present and absent assets. Compare with the apps’ own media lists.
- [ ] **A4.** Add `apps/desktop/src/Library.tsx`, `Audio.tsx` and `Inspector.tsx`. Wire broker search and preview. Run `pnpm --dir apps/desktop exec playwright test library` against a service fixture. Select a result, play, navigate backlinks, return with scroll and time intact, then unplug the drive and verify the offline state.

### B • Add relevance and measure it

- [ ] **B1.** In `crates/jobs/src/lease.rs` implement `claim(worker, budget) -> Lease` and `publish(lease, batch)`. Run `cargo test -p jobs stale_publish`. Kill a worker mid-write and then advance the file revision. The stale attempt must never appear in search.
- [ ] **B2.** Implement `workers/embed/adapter.py` and `crates/query/src/fuse.rs`. Run `python -m pytest tests/embedding` and `cargo test -p query ranked_routes`. Verify prompt pairs, finite normalized output, dimension mismatch rejection, literal priority, missing models, scoped candidate filtering and stable cursor ordering.
- [ ] **B3.** Implement the audio and vision chapters against separate evaluation manifests. Add `eval/report.py` to record per-query rank and time error. Run `python -m eval.report --split validation`. Compare lexical, shared, specialist and fused results on identical judgment sets. Promote each route separately.
- [ ] **B4.** Implement `apps/desktop/src/Video.tsx` and `Timeline.tsx`. Run the desktop suite for short cuts, repeated choruses, rotated phone video and variable-rate clips. Verify real decoder seeks and keyboard stepping against the original file.

### C • Prove the platform contract

- [ ] **C1.** In `hosts/blender` and `crates/catalog/src/receipts.rs` implement the host contract. Run `python -m pytest tests/hosts` then export and cancel from a supported Blender build. Only successful, uniquely attributable outputs acquire recorded edges. Keep unsaved snapshots distinct.
- [ ] **C2.** Add `sdk/wit/reader.wit` and `tools/motif-dev`. Port glTF to the public API. Run `motif-dev test readers/gltf` on local and clean CI machines. Fail on undeclared imports, out-of-bounds reads or nondeterministic facts.
- [ ] **C3.** Implement `apps/mcp/src/tools.rs`, `Launcher.tsx` and `Links.tsx`. Run `cargo test -p motif-mcp revoked_grant` and the launcher suite. Compare result IDs at identical scope. Revoke during pagination, assert no remaining data and verify focus returns to the originating application.

### D–E • Turn the prototype into something supportable

- [ ] **D1.** Deliver `Design.tsx`, `Documents.tsx` and `Scene.tsx`. Exercise every jump against a fixture with a known layer, page box or object. Substitute explicit read-only previews when the target host cannot navigate.
- [ ] **D2.** Add `hosts/premiere` and `crates/lineage/src/align.rs`. Compare manual and observed exports. Run `cargo test -p lineage ambiguous_cut`. A pair of indistinguishable edits must remain ambiguous even if a filename is persuasive.
- [ ] **D3.** Have an independent author add a small format through the SDK. Record any required core edit as a contract defect. Test discovery, offline install, update rejection, disable, uninstall, cache cleanup and rollback.
- [ ] **E1.** In `packaging/windows` produce a signed installer and model manifests. Run `cargo test --workspace`, `python -m pytest tests` and the complete desktop suite. Upgrade a populated profile, restore a backup and uninstall on a clean test machine. Verify user media hashes are unchanged.
- [ ] **E2.** Publish a tested operation matrix with host version, OS, adapter, fixture date and known limitations. Mark anything unverified as experimental. Hold rollout for data loss, permission leaks, false export claims or reproducible audio disruption. Drop a host from the release if necessary.

## Workspace and interaction design

The mockups follow one production called **North**. A 72-second delivery uses footage, music, graphics and a rendered title. Select the delivery to trace its sources, search a lyric in the soundtrack, then inspect one of the files in a host. Every screen is a proposed state built with example data. Model scores, app versions, times and progress in these screens are illustrative.

### Reuse Fridae’s visual grammar

Base the desktop on the project’s graphite sidebar, Appearance settings, chat input and sliding-highlight tabs. Use the lowercase wordmark with a small waveform, fine line icons, flat graphite surfaces and restrained blue for playback, links and active work. Keep a fixed left rail, a flexible center and an inspector with a stable selection. Search sits where Fridae’s message input lives. This lets the center remain a workspace even when the launcher is closed.

At 1440 × 920 use a 225 px sidebar, 52 px title row, 289 px inspector, 24 px work-area gutters and a maximum 780 px search field. Start at 14 px Inter with 12–13 px secondary text and 16–17 px headings. Use #0A0A0B canvas, #101011 side surfaces, #232325 selection and #8CB9FF accent. Set one shared outline token, 1 px #515154, on outlined surfaces. Keep it visible at rest. Give keyboard focus its own accent cue.

At narrower widths collapse the inspector into a drawer before shrinking results. Below 900 px replace the rail with a panel switcher. Keep the preview and current selection when resizing. Support 200% zoom, high contrast, reduced motion, screen readers and a list alternative to graph and waveform views. Test shortcut conflicts with the active DAW. The prototype scales a fixed desktop canvas for inspection. Responsive behavior is a production requirement.

### Shared state and rendering

Keep `workspace = {scope, panel, query, filters, selection, history, inspector, cursor}` in a single store. Store per-panel scroll and playback positions by revision. Switching panels preserves the scope, hides inapplicable filters with an explanation and never broadens access. Use [Tauri capabilities](https://v2.tauri.app/security/capabilities/) per window and validate inputs again in Rust. Keep remote content out of privileged webviews.

Use [TanStack Virtual](https://tanstack.com/virtual/latest/docs/introduction) for grids and lists. Load previews only for visible items plus one screen on each side. Generate peak data outside the renderer, as recommended for [wavesurfer.js](https://wavesurfer.xyz/docs/). Use a native audio engine for audition, independent of the webview’s animation loop. Cache graph positions and memoize nodes following [React Flow guidance](https://reactflow.dev/learn/advanced-use/performance). Use a single sliding highlight for tabs and an input-attached filter surface. Animate opacity and position only. Respect reduced motion.

**Walkthrough controls.** Use the sidebar, inspector links, Quick search, arrow keys and Enter. In Extensions choose Connect to see the editor panel. Playback, real file operations, host connections, installation and analysis controls are visual examples. The screens use [Inter](https://github.com/rsms/inter), [Lucide](https://lucide.dev/license), [Unsplash photography](https://unsplash.com/license) and an original procedural 3D study.

### Library • select the finished work

![Library • select the finished work](UI-0.png)

**Workflow**   Start with every kind of file in North. Selecting the master refreshes the inspector in place. A double-click opens its specialist panel. Space previews it. A separate command opens the original application.

**Implementation**   Keep the file ID, focus and scroll offset when rearranging a virtualized grid. The bottom bar accepts text or an example file. The inspector shows the most relevant neighbors before offering the full map.

**Failure test**   Test a drive disappearing while a clip is selected. Keep its preview if cached, label it offline and disable open or drag. A new drive with the same letter must not reactivate the selection.

### Links • follow evidence back to an edit

![Links • follow evidence back to an edit](UI-5.png)

**Workflow**   The master has a recorded edit. The edit references a soundtrack. A possible FL Studio source sits behind a dashed link. That uncertainty belongs to that one step. A user pin remains a separate statement.

**Implementation**   Default to one hop. This expanded view shows four. Group large fan-outs by project, cap the visible graph at 80 nodes and paginate more. In list mode include direction, evidence, occurrence, last observation and whether the target still resolves.

**Failure test**   Select a disputed link to see its source and competing candidates. Allow dismiss or pin, with undo. Keep the original observation intact. Test a dependency cycle, two competing exports and a hidden neighbor.

### Audio • listen before importing

![Audio • listen before importing](UI-1.png)

**Workflow**   Filter by measured tempo and key while describing a sound. Move through results with the arrow keys. Space auditions the focused row. Click a lyric to start a little before its occurrence. Drop a reference onto the input for similarity search.

**Implementation**   Use native sample coordinates, peak tiles at multiple resolutions and one preview stream. Prefetch the next visible row. Fade between auditions. Keep preview gain compensation separate from the original. Dragging supplies the untouched source unless a rendered derivative is explicitly chosen.

**Failure test**   If a sample is shorter than two seconds it still gets a row, peaks and descriptors. If tempo or key is uncertain, expose alternatives. The transcript must distinguish estimates from corrected words.

### Video • land on the matching moment

![Video • land on the matching moment](UI-2.png)

**Workflow**   A search for fog over a ridge returns a frame, a shot range and matching speech. A strip shows where they occur across the whole delivery. Move between hits without losing the query.

**Implementation**   Keep presentation timestamps through seek and decode. A proxy needs a verified map to the source. Show the difference between a visual match and the same word in dialogue. Import an in/out selection only if the host supports the range.

**Failure test**   Test a 200 ms cut, a phone clip with variable frame rate and an audio track starting after picture. If a moment is approximate, show the surrounding shot and make refinement available.

### 3D • inspect the object and its dependencies

![3D • inspect the object and its dependencies](UI-3.png)

**Workflow**   A thumbnail can find a candidate by appearance. The scene hierarchy tells the artist which object matched. The inspector identifies the material, linked images and known renders.

**Implementation**   Render deterministic camera views and a lightweight proxy off the UI thread. Use a bounded viewer with a fixed studio lighting preset. Wireframe and material modes need geometry. Label embedded preview-only files accordingly.

**Failure test**   Test a very large mesh, a missing texture and packed images. A failed scene import should leave the structure and references available. Never execute file-supplied project scripts to make a preview.

### Design • identify editable elements

![Design • identify editable elements](UI-4.png)

**Workflow**   Search a layer, palette, word or linked graphic. Show the saved composite and highlight matching layers. Selecting a linked image follows its original reference.

**Implementation**   Prefer the application’s stored preview. Keep embedded resources distinct from external ones. Record color profile, dimensions, palette and missing fonts. Preserve the original working space and label display conversions.

**Failure test**   Test a flattened file, a smart object with a broken link and lettering converted to outlines. OCR text must not appear as editable type. Disable layers when only the composite can be decoded.

### Documents • show the evidence on the page

![Documents • show the evidence on the page](UI-8.png)

**Workflow**   A phrase in a production brief should take the user to a visible passage. Search results preserve page order and distinguish selectable text from OCR.

**Implementation**   Save source coordinates so the highlighted box follows zoom and rotation. Navigate by heading or page. Use slide, cell, code line or notebook cell addresses where a printed page is meaningless.

**Failure test**   Verify an exact phrase crossing two text runs, a skewed scan, an encrypted file and duplicate text behind a scanned page. Give a reason when a preview can only open at the beginning.

### Quick search • keep the current tool in focus

![Quick search • keep the current tool in focus](UI-7.png)

**Workflow**   Open the launcher without leaving the editor. Type, move with arrows, press Enter to open the selected destination or Escape to return. The mockup demonstrates filtering North by name.

**Implementation**   Use the [Tauri shortcut plugin](https://v2.tauri.app/plugin/global-shortcut/) where supported. Let the user bind Command Space or an alternative if the OS owns it. Support the [Wayland shortcut portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html) where available. Always provide a menu entry.

**Failure test**   Return keyboard focus to the previous application. Cancel late responses. Test an active input method, shortcut conflicts, two displays and a disconnected host. The HTML shortcut runs only inside its focused preview.

### Inside the editor • use a search result

![Inside the editor • use a search result](UI-10.png)

**Workflow**   This is a proposed narrow Motif panel beside an illustrative editing timeline. Search by description, preview a source range and find the existing occurrence before inserting a duplicate.

**Implementation**   The broker returns a scoped selection token. The host resolves that token just before an action. Display source time separately from sequence time. If the host cannot seek, offer a marker description or open the result in Motif.

**Failure test**   Test a project switch between selection and import. Cancel a stale action. The panel must never wait synchronously on indexing or model inference. Expose only operations proven on that build.

### Extensions • inspect what a reader can do

![Extensions • inspect what a reader can do](UI-6.png)

**Workflow**   An installed reader states what it reads and what it contributes. A host connection is managed separately. Selecting Connect in the example opens the proposed host view.

**Implementation**   Each detail row should show publisher, version, verified package digest, access changes, fixture history and rollback. Discovery filters by file type, operating system and tested host range. Disabling a reader stops new work.

**Failure test**   Test a bad upgrade and a revoked signature. Keep manual labels when removing derived fields. A reader that emits an unrecognized field cannot silently acquire a new permission.

### Indexing • explain what remains searchable

![Indexing • explain what remains searchable](UI-9.png)

**Workflow**   A disconnected drive, a running preview pass and locked files have different remedies. Keep them separate. Report completed items per stage and give a pause control.

**Implementation**   Base time estimates on recent per-format throughput. Show model download size before activation. Let creators prioritize a folder or pause heavy work during recording. After a restart resume from the durable queue.

**Failure test**   Test a full disk, a corrupt media file and lost access mid-scan. Show the affected operation, last successful revision and retry action. Never suggest that all content is searchable while only filenames are ready.

## What to reuse and where to diverge

### Read DigUp as an implementation reference

I inspected the [MIT source at dc2651a](https://github.com/ARahim3/DigUp/tree/dc2651ad8299160bbe91e972f857e1a1599a8419) and ran the published Linux helper separately. Their revisions may differ. The fastest prototype can use the helper as an isolated encoder behind an internal interface. Keep ownership of the database, discovery, job scheduling and UI in Motif. A Swift-first fork would couple every format contributor to its storage and build system.

| Existing implementation | Keep | Change for Motif |
|---|---|---|
| [Model.swift](https://github.com/ARahim3/DigUp/blob/dc2651ad8299160bbe91e972f857e1a1599a8419/Sources/DigUpKit/Model.swift) | Search prompts, segment types, configuration fingerprint | Version each reader and model independently. Add host object and precise time locators. |
| [Indexer.swift](https://github.com/ARahim3/DigUp/blob/dc2651ad8299160bbe91e972f857e1a1599a8419/Sources/DigUpKit/Indexer.swift) | Early results before long files finish | Prioritize current session, dependencies and selected regions. Make incomplete reads explicit. |
| [Worker.swift](https://github.com/ARahim3/DigUp/blob/dc2651ad8299160bbe91e972f857e1a1599a8419/Sources/DigUpKit/Worker.swift) | Text, image and audio calls over JSON lines | Add cancellation, memory ceilings, crash isolation and byte handles. Freeze golden vectors. |
| [Searcher.swift](https://github.com/ARahim3/DigUp/blob/dc2651ad8299160bbe91e972f857e1a1599a8419/Sources/DigUpKit/Searcher.swift) | Exact search plus meaning, per-modality calibration | Test small filtered lists separately. Expose measured attributes and graph routes. |
| [Vectors.swift](https://github.com/ARahim3/DigUp/blob/dc2651ad8299160bbe91e972f857e1a1599a8419/Sources/DigUpKit/Vectors.swift) | Compact storage with float scoring | Use rebuildable per-space files and incremental updates rather than a full matrix reload on every change. |
| [ModelFiles.swift](https://github.com/ARahim3/DigUp/blob/dc2651ad8299160bbe91e972f857e1a1599a8419/Sources/DigUpKit/ModelFiles.swift) | Revision and checksum pins | Stage a new encoder alongside the old index. Switch only when complete and tested. |

The reference samples video at a three-second interval and uses 30-second audio windows with a 25-second hop. It has a separate code mode. Its embedding prompts distinguish general queries, code queries and titled documents. Recreate those decisions in a test harness before optimizing. Check the [MIT terms](https://github.com/ARahim3/DigUp/blob/dc2651ad8299160bbe91e972f857e1a1599a8419/LICENSE) if copying code. Audit third-party dependencies and model files separately.

### Other projects worth learning from

- [Localens](https://github.com/snigenigmatic/localens) exposes multimodal indexing through CLI, HTTP and MCP. [JustSearch](https://github.com/justsearch-app/justsearch) combines OCR, hybrid search and agents. Test the same informational queries across interfaces. Require file IDs, selected ranges and evidence to survive the transition into a host.
- [Eagle’s API](https://developer.eagle.cool/plugin-api/) and [AssetHoard’s extension catalog](https://assethoard.com/plugins) are useful references for discoverability and host integration. A Motif extension should be accepted on reproducible extraction fixtures and safety limits, even without a custom panel.
- [Obsidian backlinks](https://help.obsidian.md/plugins/backlinks) suggest an efficient interaction. Show where an item is referenced and why before opening a graph. Restrict the map to the current neighborhood. Files with hundreds of incoming links should group by project and role.
- [FLIndexRenders](https://github.com/1ajh/FLIndexRenders) provides useful guesses for old sessions. The differentiating engineering work is to record future exports directly and carry signed or observed evidence through an edit. A host can then distinguish an exact source from plausible relatives.

### Verify these choices against the same task

Make a disposable campaign folder with a nested edit, a shared sting, two similarly named FL sessions, one render made from an unsaved scene and a deliberately absent texture. For each tool measure time to the first useful preview, time to identify the correct project, wrong source claims and time to recover after moving the folder. Allow each tool its native workflow. Mark unsupported steps separately. A README alone cannot establish that another product lacks a feature.

## The local service and file catalog

**Target architecture.** Create a standalone Motif workspace. The surrounding Fridae repository supplies visual references only. Build one Rust service per signed-in OS user. It owns the local catalog, access grants, queue, previews and query engine. Use a Tauri 2 desktop shell with React and TypeScript. Start Python model experiments out of process. Only package a runtime after its accuracy, cold-start time and binary footprint pass the selected tier.

```
Desktop     Launcher     Host adapter     Agent via MCP
    |          |              |                 |
    +----------+--------------+-----------------+
                       Local broker
                  scopes, query, events
                   /                 \\
       SQLite + vector cache        Job scheduler
       revisions, edges, words      reader | media | model
```

Give each client a versioned connection over a Windows named pipe restricted to that user or a Unix socket in a private runtime directory. Authenticate the peer and bind a session grant to the client. Use length-delimited messages, typed requests, deadlines and a 1 MiB control-message limit. Stream previews via a separate bounded handle. Keep arbitrary paths out of webview calls. An unavailable model must leave exact search and navigation usable.

### Four identities prevent most data loss

| Identity | Definition | What survives |
|---|---|---|
| Location | An ID for one observed directory entry in a root | Safe renames. Copies and hard-link names stay separate. |
| Revision | A version of that entry at a recorded observation | Replacing the content creates a new revision and preserves older evidence. |
| Content | Byte length and full digest of a stable read | Identical bytes share expensive decoding work. They retain separate histories. |
| Segment | Revision + extraction recipe + typed source locator | A search can address a word, shot, layer, mesh, code span or archive member. |

A reader can reference an absent path. Store the exact string, project-relative base, resolver and last known location. A current occupant of the same path is a candidate until verified. A render from an unsaved scene gets a session snapshot ID, timestamp and dependency set. Never attach it to the last saved revision by assumption.

### Discover changes without losing track of work

1. **Subscribe before crawling.** At root enrollment capture a stable volume identifier and user-chosen directory handle. Begin buffering watcher events. Walk incrementally, commit small batches, replay buffered changes, then reconcile uncertain subtrees. Ignore the Motif cache, credentials, system directories, temporary renders and dependency trees. Default to no link traversal or cloud placeholder hydration.
2. **Treat events as hints.** Use [notify](https://docs.rs/notify/latest/notify/) and poll unreliable network volumes. Test [NTFS change journals](https://learn.microsoft.com/en-us/windows/win32/fileio/change-journals) for resume when available with ordinary permissions. On journal replacement or overflow rebuild the affected inventory. Follow [FSEvents rescan flags](https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/UsingtheFSEventsFramework/UsingtheFSEventsFramework.html) on macOS. Test Linux watch exhaustion and nested mounts. Keep a manual rescan command.
3. **Settle before extracting.** Debounce for 750 ms. Check identity, length and write timestamp around reads. Require two stable observations for open renders and an explicit job-success event for a receipt. Cancel if the file changes. Use fast change hints for scheduling only. Compute [BLAKE3](https://github.com/BLAKE3-team/BLAKE3) in a bounded streaming pass before deduplication. Revalidate slow media incrementally during idle time.
4. **Resolve conservatively.** Accept a paired rename on the same volume when the file ID and generation still agree. Reused IDs, hard links, cross-volume copies, path-only matches or multiple equal hashes require separate records and candidate links. Treat editor atomic saves at the same logical path as a new revision with replacement evidence. Never collapse two live paths because their bytes match.
5. **Mark offline, missing and removed separately.** A disconnected disk leaves searchable cached results. Do not mark entries missing until a complete successful scan of the relevant parent. Permission failures mean unknown. When the disk returns under a new drive letter, verify volume and root, then rebase display paths. A different disk reusing that letter must not inherit the old catalog.

Preserve raw path bytes or platform-native units for reopening. Build separate normalized search keys using the volume’s case policy. Show Unicode as entered. Test Turkish case, composed accents, long Windows paths, macOS normalization, non-UTF-8 Linux names and two roots containing the same relative name.

### Persistence and the job queue

Start with [SQLite WAL](https://sqlite.org/wal.html) on a local disk, one writer, bounded reader snapshots and explicit foreign keys. Require a current patched build containing the WAL-reset fix, for example 3.51.3 or later. The included in-memory contract ran on 3.46.1 with no WAL. Use the [online backup API](https://sqlite.org/backup.html) for snapshots. Never place the live WAL database on a shared drive.

The companion SQL defines root, location, content, revision, segment, words, edge and job. It is a contract example. Add production migrations for grants, snapshots, occurrence ranges, path history, manual decisions, provider observations, preview inventory, vector generations and a durable change log. Use a stable unique key for each occurrence. Keep only current revisions in normal search, with history available on request.

- Job identity is the revision, stage and complete recipe hash. Include model and tokenizer digests, precision, renderer, prompts, preprocessing, dimension and settings. Share content-only derivatives by digest, but resolve relative links and document titles per location.
- Claim through a transaction. Persist a renewable lease, monotonic attempt number and cancellation generation. Workers write temporary derivatives. Recheck revision, grant, lease and recipe before publication. Flush and atomically rename a content-addressed file, then commit its pointer and change event together. A crash can leave an orphan, which a later sweep can remove. A missing derivative is a cache miss.
- Prioritize explicit preview and query work, then names and references, then low-cost previews, then embeddings, lyrics and OCR. Age queued work to prevent starvation. Limit one heavy model on the entry tier. Pause on low disk, battery policy or recording mode. Display stage, count and failure reason. Retry transient errors twice with backoff, quarantine reproducible crashes and allow a manual rerun.
- When a root is revoked, hide results immediately, invalidate cursors and cancel its grants before cleaning derived data. Rebuild affected search generations and remove unreferenced thumbnails, words, vectors, logs and caches. Preserve shared content only for remaining authorized roots. Explain backup retention and avoid promising forensic erasure.

### The checks already run

The executable fixture verifies a sample’s backlink follows its observed move while its original reference string remains intact. An identical copy has no such backlink. An unplugged drive remains listed offline. Deleting the referring project hides its live backlink while preserving the historic source. A new project revision removes the historical reference from the live view while the old export still points to the old revision. Repeated queue submissions create one job. Phrase indexing, deletion and foreign keys passed. This tests SQL behavior in memory. Filesystem watchers, concurrency, power loss and host behavior still need integration tests.

## Search, ranking and storage limits

### Define one retrieval contract

The desktop, launcher, hosts and agents share one engine. Define `search(scope, query, cursor) -> ResultPage`, `neighbors(scope, revision, relation, direction, cursor) -> EdgePage` and `preview(scope, segment, bounds) -> PreviewGrant`. A grant specifies readable roots, allowed fields, operations, expiration and a revocation epoch. The query never supplies its own authority.

```json
{
  "text": "soft piano",
  "collection": "north",
  "kind": ["audio"],
  "filters": {"bpm": [85, 95], "key": "D:min"},
  "limit": 20
}
```

```json
{
  "revision": "s17r4",
  "segment": "sg81",
  "locator": {"type":"samples","start":96000,"end":288000,"rate":48000},
  "display": "Muted keys 04.wav",
  "why": ["tag:piano", "tempo:90", "reference:channel7"],
  "availability": "online",
  "actions": ["preview","backlinks"]
}
```

Use half-open ranges. This hit starts two seconds into the sound and ends at six. Use integer timestamps with rational time bases for video, page and rectangle for documents, object path and layer ID for design, mesh and camera for 3D. Serialize 64-bit timestamps as decimal strings where JS could lose precision. Include display labels and human-readable reasons independently of sorting scores.

### Query execution, in order

1. **Constrain.** Intersect authorized roots with current revisions, chosen collections, host context and structured filters. Compile quoted strings, negative terms, extensions, BPM ranges, dates and musical keys into a typed expression tree. Preserve the raw string. Show parsed terms as removable chips. Treat missing values as unknown. No language model is needed to parse `bpm:85..95 key:Dm`.
2. **Find lexical candidates.** Keep exact and normalized path indexes for filenames. Use [FTS5](https://www.sqlite.org/fts5.html) for text and phrase positions. Rank lower BM25 values first. Try field weights of 8 for names, 4 for user labels, 2 for native text and 1 for generated captions. Escape the query language and bind values. Test punctuation, two-letter samples and unspaced languages. Add trigrams or language tokenization only for measured gaps.
3. **Ask relevant encoders.** For the reference helper use `task: search result | query: …` and `title: … | text: …`. Use `task: code retrieval | query: …` for code. Do not reuse these prompts for other models. Normalize vectors after each truncation. Store the metric, dtype, dimension and complete recipe with every generation. Compare text and media only within a compatible space.
4. **Merge ranked lists.** Start with up to 100 authorized results per enabled route. Collapse repeated segments within a file to its best hit for that route, retaining alternate occurrences. Combine ranks as the sum of weight divided by 60 plus rank, meaning `w / (60 + rank)` per route. [Reciprocal rank fusion](https://www.elastic.co/guide/en/elasticsearch/reference/current/rrf.html) avoids comparing unrelated score scales. Default to equal weights only until tested. The drum experiment shows why the second route can hurt. Use exact match priority for literal IDs.
5. **Control false positives.** Exact quoted queries can return empty. For semantic-only results calibrate acceptance on present and absent examples per modality. Never map cosine directly to a probability. Display uncertain suggestions separately. Keep similar items out of “used in.” Downweight repeated stock footage and group long-file matches by overlapping time range.
6. **Stream stable results.** Return lexical hits immediately. Publish an update with the same request ID once semantic work completes. Keep the focused row anchored. Ignore stale generations and cancel old queries. A cursor binds query hash, scope, snapshot and last rank plus stable ID. Refuse a revoked or expired cursor.

### Local throughput measurements

A single-thread NumPy test multiplied a resident float32 matrix by one query and selected the top 20. The input was seeded random data. Each cell uses 20 warm queries after three warmups. It isolates arithmetic and memory bandwidth. These numbers exclude model time, SQLite, storage faults, UI, filtering and sorting the final 20. They do not benchmark Rust or an approximate index.

| Rows | 256 values, median / p95 | 768 values, median / p95 |
|---:|---:|---:|
| 10,000 | 0.60 / 0.69 ms | 1.59 / 1.70 ms |
| 100,000 | 6.95 / 7.69 ms | 16.77 / 21.20 ms |
| 500,000 | 35.14 / 35.78 ms | 87.30 / 90.15 ms |

The same CPU encoded 24 short orchestral text queries through a warm helper in 0.87 seconds total. These separate tests support trying exact search first. At 500,000 rows the matrix pass alone could consume most of an interactive budget. Measure on cold laptops and while a DAW plays before picking a cutoff.

### Disk and memory plan

A million 768-dimensional half-precision vectors require 1.536 GB in decimal units. The 256-dimensional version needs 512 MB. A video sampled every three seconds produces up to 1,200 still vectors per hour before deduplication, plus roughly 144 audio windows at a 25-second hop. A thousand hours would take about **2.06 GB for these vectors**. At a hypothetical 30 KB per cached frame the images alone could take **36 GB**. Put an eviction policy on previews before compressing away search quality.

Maintain immutable vector chunks, a small append buffer, an eligibility bitmap and tombstones. The writer records intended generation changes in SQLite. Flush the chunk and checksum before switching its manifest. Keep old generations until existing readers exit. On restart reconcile missing files and rebuild by revision. Do not index each new copy twice when content-only processing can be reused.

- **Start exact.** Keep 768 dimensions as reference. Compare 256-d first-pass top 200 followed by 768-d rescoring. Require at least 98% recall of the exact top 20 on authorized results, including rare filters. With few eligible rows scan only those rows.
- **When exact exceeds budget**, compare [SQLite Vec1](https://www.sqlite.org/vec1doc.html) with metadata filters and [USearch](https://github.com/unum-cloud/usearch) HNSW sidecars. Vec1 offers compressed inverted lists but requires representative training. Graph indexes add RAM, deletion and rebuild work. Measure build time, resident memory, cold reopen, deletions, recall under 1% selective filters and concurrent inserts. Fall back to exact for weak partitions.
- **Bound storage.** Start preview cache at the lesser of 5 GB or 5% of free disk. Reserve space for a migration before starting it. Let users pin offline proxies and remove model packs independently. Report bytes by derivative class. Treat user notes, labels, receipts and decisions as irreplaceable.

## Audio engineering and model selection

**Build three retrieval paths.** “Dusty electric piano, 85–95 BPM” combines a description with a measured constraint. “More like this snare” compares sound and envelope. “Leave before the morning” searches timed words. A useful answer identifies the file revision, source stream, exact or estimated interval, supporting evidence and preview position. A text match in the title alone cannot locate a lyric.

### Choose the embedding with a controlled comparison

1. **Shared baseline.** Use [EmbeddingGemma 2](https://huggingface.co/google/embeddinggemma-2) with its paired query and document preprocessing, 16 kHz mono audio and 768 dimensions. This reuses the multimodal index. Its input cannot preserve content above 8 kHz. Include airy hats, hiss and close cymbal noises in the test. Retain native-rate descriptors even if this model wins.
2. **First specialist tested on short sounds, still to test on loops.** [LAION larger CLAP music](https://huggingface.co/laion/larger_clap_music) for production libraries and musical descriptions. The [upstream comparison](https://github.com/LAION-AI/CLAP) reports 71% zero-shot GTZAN genre accuracy for its music plus AudioSet variant versus 69% for music plus speech and 51% for music plus speech plus AudioSet. This suggests a test order. None of these numbers measures whether a producer can retrieve a snare.
3. **Controls.** Test [CLAP HTSAT unfused](https://huggingface.co/laion/clap-htsat-unfused) for effects and field recordings. An [independent paired comparison](https://huggingface.co/datasets/nikkikaelar/clap-retrieval-benchmark) found 15.4% versus 13.2% text-to-audio Recall@1 for unfused versus fused CLAP on its trimmed Clotho fixture. The AudioCaps difference was inconclusive. Include [larger CLAP music and speech](https://huggingface.co/laion/larger_clap_music_and_speech) only if voice and vocal chops lag. Ship at most one optional audio encoder initially.
4. **Research limits.** The above model cards list Apache 2.0. [MuQ-MuLan](https://huggingface.co/OpenMuQ/MuQ-MuLan-large) and [FIGMA](https://huggingface.co/nishitanand/FIGMA) list CC BY-NC 4.0 weights. Exclude both from commercial builds absent separate permission. The [FIGMA study](https://arxiv.org/abs/2606.06615) demonstrates poor use of detailed musical prompts by earlier systems. Extract BPM, key, instrument exclusions and duration as separate attributes. Retain the unparsed description for comparison.

Use a pinned Transformers reference worker in evaluation. Follow the [music processor](https://huggingface.co/laion/larger_clap_music/blob/main/preprocessor_config.json) and [projection config](https://huggingface.co/laion/larger_clap_music/blob/main/config.json). Feed mono float audio at 48 kHz in deterministic 10 s windows, hop 5 s. Add an end-aligned final window only if needed. Let the processor repeat and pad shorter sounds. A 140 ms hit becomes an artificial rhythm this way, so compare a separate zero-padded recipe on short hits. Index only the original time range. Inspect model inputs to rule out random cropping and double padding.

Project and L2-normalize both modalities. Keep each 512-dimensional CLAP checkpoint and preprocessing revision in its own space. Take each file’s best interval, suppress overlapping hits, preserve alternate occurrences under the result and combine ranks with lexical and shared-model results. At 100 hours of continuous recordings, roughly 72,000 windows need 70.3 MiB for FP16 CLAP vectors alone. One million separate hits take 977 MiB before metadata and index overhead. Benchmark quantization against exact float ranking.

### Implement the audio module in order

The following file paths are relative to the proposed audio module. Add each fixture first, observe failure, implement the contract and rerun the fixture. Workers report partial failures independently.

1. **Decode and locate.** In `decode.rs`, implement `windows(stream, rate, width, hop)`. Keep native frame counts, stream start time, rational time base, encoder delay and any leading trim offset. Decode in bounded blocks. Generate per-channel peak pyramids and model-specific mono resamples. If downmix nearly cancels a stereo event, analyze the louder channel and flag the substitution. Preserve the original for audition. Test silence, inverted channels, truncated FLAC, 44.1 kHz WAV, compressed audio with priming and a nonzero video stream start. A known impulse must seek within one source frame in PCM and within 40 ms in the compressed fixture.
2. **Analyze timbre.** In `features.py`, implement the measured 90-value spectrum and envelope method first. Keep it unless a challenger improves cross-pack results. For the challenger, calculate onset, attack to peak, decay to −20 dB, duration, spectral centroid, flatness, band energy and log-mel summaries for the first 50 ms and remaining body. Record absent values for unstable or silent signals. Standardize using training medians and interquartile ranges. As a separate experiment, union the top 100 embedding and top 100 descriptor neighbors, then rerank by weighted rank fusion. Compare equal weights and double descriptor weight on short hits. Test level changes, cropped tails and identical attacks with different decays.
3. **Measure tempo and pitch.** Implement `music.py` using [librosa](https://github.com/librosa/librosa) onset autocorrelation as a CPU reference. On loops compare [Beat This!](https://github.com/CPJKU/beat_this) small0 (8.1 MB) with final0 (78 MB). Its authors license code and weights under MIT and flag training material with separate terms. Compute BPM as 60 divided by median beat spacing in seconds, retain half/double candidates and mark variable tempo when spacing drifts. For a short seamless loop, test plausible beat counts against duration and onsets. Suppress BPM for isolated hits. Apply pYIN to sustained monophonic material and compare harmonic chroma with 24 major/minor profiles for chords. Expose root note and musical key separately. Optionally run [Basic Pitch](https://github.com/spotify/basic-pitch) on single-instrument stems for MIDI-like note search. Parse actual MIDI note events and tempo maps directly.
4. **Search and explain.** In `retrieve.rs`, parse explicit filters into typed predicates. Keep user corrections, embedded metadata, filename claims and analyzer estimates separate. Strict BPM filters skip unknowns and show the excluded count. Offer estimated half-time matches as a labeled expansion. Verify a 90 BPM piano loop wins over a 120 BPM namesake and a drum hit labeled “A” receives no major/minor key.
5. **Find related recordings.** Use byte hashes for exact copies, an explicitly versioned PCM hash for identical decoded streams and [Chromaprint](https://github.com/acoustid/chromaprint) locally for near-identical long recordings. Confirm candidate offsets with aligned waveform or spectral comparisons across several separated intervals. For short edits, test onset-aligned normalized cross-correlation. Keep acoustic matches as suggestions. Even a perfect render match cannot prove which DAW session produced it.

A later experiment should answer “which kick fits this unfinished loop?” [SampleMatch](https://arxiv.org/abs/2208.01141) learns compatibility from drums paired with partial mixes. Mine positives only from licensed multitracks with reliable track roles. Remove the target kick before computing the context embedding. Draw negatives from similar BPM and genre, separate sessions by artist, and compare against tag filtering and timbral neighbors in a blind listening test. Keep compatibility scores separate from usage evidence.

### Speech, singing and word positions

**Speech.** Start with multilingual [Whisper](https://github.com/openai/whisper) small INT8 on CPU and large-v3-turbo on supported GPUs. Use transcription in the original language. Compare the full large-v3 model on accented and noisy dialogue. The upstream code and weights are MIT. [faster-whisper](https://github.com/SYSTRAN/faster-whisper) reports small INT8 processing 13 minutes in 102 seconds with 1,477 MB RAM on an i7-12700K using eight threads. Large-v2 INT8 took 59 seconds and 2,926 MB VRAM on a 3070 Ti. These are separate speech reference runs, beam 5. Measure turbo independently. Compare [whisper.cpp](https://github.com/ggml-org/whisper.cpp) for native distribution and Apple Silicon. Save runtime, quantization and decoding parameters with every transcript.

**Songs.** Prefer an existing timed lyric sidecar or verified vocal take. Keep supplied words separate from inferred ones. In `lyrics.py`, compare large-v3 and turbo against two Apache 2.0 challengers.

- **Vocal stems.** Start with [HeartTranscriptor-oss](https://huggingface.co/HeartMuLa/HeartTranscriptor-oss), a roughly 0.8B parameter specialist. The authors’ [Table 20](https://arxiv.org/pdf/2601.10547) reports 28.16% English word error on SSLD-200 against 39.81% for Whisper large-v3. They isolated vocals using Demucs. Verify the released checkpoint on real dry takes and separated mixes independently.
- **Complete songs.** Start with [Qwen3-ASR-1.7B](https://huggingface.co/Qwen/Qwen3-ASR-1.7B), which reports 14.60% word error for EntireSongs-en. The table omits Whisper on that set. Different material and preprocessing prevent comparing 14.60% directly with 28.16%. Test [Qwen3-ForcedAligner-0.6B](https://huggingface.co/Qwen/Qwen3-ForcedAligner-0.6B) on supported languages. Its 11-language, five-minute claim covers speech. Measure performance on sustained notes before promising word timestamps.

**Segmentation experiment.** Reproduce [Syed et al., Table IV](https://arxiv.org/pdf/2506.15514) with large-v2 and known language. On Jam-ALT, native mix transcription produced 23.02% word error rate. Transcribing isolated vocals produced 22.87%. Using vocal energy to determine boundaries and transcribing the original mix reached 20.35%. On MUSDB-ALT, segmented separated vocals reached 20.07% versus 22.72% for the segmented mix, with training overlap reported for the separator. Test each genre separately.

Use [Demucs mdx_extra](https://github.com/facebookresearch/demucs) as the study reference in a pinned offline worker. The repository is archived. Check checkpoint permissions independently before distribution. Compute a vocal RMS envelope, group phrases into windows up to 30 seconds and cut near low-energy gaps. Preserve the source offset. Run separation only on requested songs or uncertain passages, discard temporary stems and benchmark its added cost. A high-memory challenger is [ACE-Step Transcriber](https://huggingface.co/ACE-Music/acestep-transcriber), listed at 11B parameters, roughly 22 GB of BF16 weights. Its documented sectioned lyrics lack word times. Evaluate only if phrase recall stalls.

**Retrieve a line.** In `words.rs`, store original text plus normalized tokens, source sample intervals, language, decoder confidence signals and origin. Stitch overlapping boundaries by token and time. Preserve repeated choruses. Index contiguous tokens across decoder windows with a token-to-time map. Search quoted phrases exactly first, then show fuzzy candidates separately. Reject unsupported text over silence, flag loops of repeated predictions and keep human corrections through reindexing. Compare [WhisperX](https://github.com/m-bain/whisperX) language-specific alignment on speech. Fall back to line times for uncertain singing. Start playback 750 ms before the match, clamped at zero.

### Acceptance tests for an optional model pack

Create `eval/audio.jsonl` with query, source family, graded results, relevant intervals and distractors. Hold out entire artists, packs and production sessions, including alternate exports. Start with 50 queries each for effects, drum hits, pitched loops, similar sounds, spoken lines and sung hooks. Include instrumental controls and repeated words. Use [Jam-ALT](https://audioshake.github.io/jam-alt/) for transcription and JamendoLyrics for alignment where licenses permit. Include clean takes and full mixes from the same rights-cleared sessions.

Run `python -m pytest tests/audio`, then the proposed `python -m eval.audio --manifest eval/audio.jsonl` against every recipe. Report nDCG@10, phrase hit@5, onset error, false hits per instrumental hour, exact and octave-tolerant tempo accuracy, abstention rate, wall time per audio hour, peak memory and disk cost. Bootstrap by source family. Proposed promotion gate for a retrieval encoder is at least 0.05 absolute nDCG@10 improvement on its target slice with a positive lower 95% confidence bound and no other slice losing over 0.02. If inconclusive, gather more judgments. Keep the smaller stack until the added download earns its place.

Gate lyric indexing independently. Proposed minimums are 80% hit@5 for clean dry takes and 65% for mixed songs, with at least half the sung queries coming from mixes. Count a hit only when a correct recording and occurrence appear together. Require median onset error below 500 ms and 90th percentile below 2 s for a word-level jump. Report coverage so dropping difficult phrases cannot improve the timing score silently. Track invented phrases per hour across at least ten instrumental hours. If timing fails, return a line or section label with an estimated range. If phrase retrieval fails, restrict automatic indexing to speech and clearly identified vocal takes.

Run the benchmark once with natural names and once with opaque filenames and stripped tags. Repeat search during a simulated DAW playback session. Pause background work on audio underruns or sustained memory pressure. Model inference, allocation, filesystem reads and host communication belong off the real-time audio callback.

## Visual indexing • images, video, 3D and pages

Search for “the black chair under a yellow lamp” should return the matching frame, the reference photo and a chair model if its geometry or preview matches. “Which chair model did I use?” requires a reference inside the project or evidence from the host. Keep those paths separate. A model that looks perfect in a thumbnail may still be the wrong revision.

### Which encoder earns a place on disk?

Start with the shared [EmbeddingGemma 2](https://huggingface.co/google/embeddinggemma-2) pipeline. Measure its image and video paths independently. If the initial runtime only handles stills, label the first release as frame search. Make **Mistral Multimodal Embed 1B (Clipstral)** the first upgrade experiment for both images and moving footage. It can process a clip in temporal order and share its text encoder across both retrieval tasks.

[Mistral’s evaluation](https://huggingface.co/mistralai/Mistral-Multimodal-Embed-1B) reports the following mean recall at rank one, in percent, across six image retrieval and five video retrieval datasets. This is one vendor’s evaluation under a common protocol. It averages both retrieval directions and chooses the best resolution and transform per dataset. A desktop app normally fixes those choices. These are published scores, with no measurement on Motif libraries yet.

| Encoder | Image | Video | Role in the trial |
|---|---:|---:|---|
| EmbeddingGemma 2 | 75.8 | 61.0 | Baseline |
| SigLIP 2 So400m | 73.1 | 46.7 | Larger still-image reference |
| Clipstral 1.24B | 80.2 | 64.0 | First specialist |
| Qwen3-VL-Embedding-2B | 77.5 | 61.9 | Mixed image and text queries |
| Qwen3-VL-Embedding-8B | 82.7 | 66.2 | Lab reference |

**Deployment.** Clipstral is Apache-2.0 and emits 1,024 dimensions. Its 1.24B parameters alone occupy approximately 2.31 GiB at BF16, or 4.62 GiB at FP32. Reserve additional space for activations, decoding and drivers. The [reference package](https://github.com/mistral/mistral-multimodal-embed) selects CPU builds on Windows and macOS by default. Test an explicit Windows CUDA environment before promising acceleration. Review the processor code, pin its revision and bundle it in the inference worker. Disable runtime downloads and arbitrary remote code. Keep each model’s query and candidate vectors in its own space.

**Small image-only comparison.** Test [SigLIP 2 B/16 at 224](https://huggingface.co/google/siglip2-base-patch16-224) under Apache-2.0 when RAM is the constraint. This is a smaller model than the table’s So400m. [Table 1](https://arxiv.org/html/2502.14786v1) reports 52.1 COCO text-to-image R@1 for B/16 versus 47.2 for the corresponding first-generation model. Match its [processor](https://huggingface.co/docs/transformers/en/model_doc/siglip2) with lowercasing, truncation and padding to 64 tokens. Compare native inference against an exported CPU graph on identical inputs before quantizing.

**Hard queries.** For a reference image plus “like this, with the wheels removed”, try [Qwen3-VL-Embedding-2B](https://huggingface.co/Qwen/Qwen3-VL-Embedding-2B), Apache-2.0, 2,048 dimensions, with the reference and instruction together. Recompute the top 40 candidate previews in that same space, caching by revision. First measure relevant-item recall at 40. A reranker cannot recover an item that never enters its candidate set. If recall fails, benchmark a persistent Qwen index on the affected collection.

### V1 • Make every hit point to a visible region

- [ ] In `tests/vision/test_stills.py`, write fixtures for a rotated JPEG, a transparent white logo, a layered PSD with a hidden title and an EXR with extreme highlights. Assert orientation, visible content, alpha, layer identity and the preview transform. Run `pytest tests/vision/test_stills.py -q` before and after implementation.
- [ ] Implement `workers/vision/stills.py` with `extract_still(revision, stream) -> list[View]`. Define a view as a revision, locator, preview digest, render recipe and source dimensions. A locator carries a layer ID, frame range, camera or page and optional normalized rectangle. Use the same locator for the thumbnail, embedding and inspector. Cache the view separately from its embedding so changing the model reuses decoded previews.
- [ ] Read pixels and metadata via [OpenImageIO](https://github.com/AcademySoftwareFoundation/OpenImageIO). Apply orientation and a documented working-space to display-space transform before extracting swatches. Preserve the original profile, channel names, alpha and bit depth. For unknown color spaces, flag the assumption. Composite transparency on neutral gray, with a second contrasting preview for low-contrast foregrounds. Route exact color filters to measured palette values. A model’s interpretation of “navy” should never override a supplied swatch.
- [ ] Use [psd-tools](https://psd-tools.readthedocs.io/en/latest/reference/psd_tools.api.layers.html) to capture group paths, visible type, bounds and linked smart objects. Prefer the saved composite when available. Offer hidden content as a separate opt-in. Label reconstructed previews when effects or fonts differ. For wide boards, compare the global preview against four overlapping tiles and return the best region with its parent.
- [ ] In `workers/vision/copies.py`, separate byte equality, crop matching and semantic similarity. Compare [SSCD](https://github.com/facebookresearch/sscd-copy-detection) to perceptual hashing on resized, cropped and watermarked exports. For planar artwork, verify candidate correspondences with [OpenCV homography and RANSAC](https://docs.opencv.org/4.x/d1/de0/tutorial_py_feature_homography.html). Reject inliers confined to a common logo. Test same-template unrelated posters and solid colors. Only propose similarity, since a match cannot tell which file came first.

### V2 • Return the moment, including the missed cut

- [ ] Create `tests/vision/test_shots.py` with variable frame rate, nonzero start, a four-frame insert, a dissolve, reversed action and a slow pan. Assert a seek returns within one displayed frame of the selected frame on supported fixtures. Run `pytest tests/vision/test_shots.py -q` before and after.
- [ ] In `workers/vision/shots.py`, implement `scan_video(stream) -> Iterator[Shot]`. Decode sequentially once at preview scale. Record stream ID, raw presentation timestamps and rational time base. Use [presentation time](https://pyav.org/docs/stable/api/time.html) to compute half-open intervals, normalized to a common media origin across streams. Retain the inverse mapping for editor seeks. Mark missing timestamps as estimated. Seek to the preceding keyframe, then decode forward to the target. Record the [FFmpeg build configuration](https://www.ffmpeg.org/legal.html) and audit optional libraries before distribution.
- [ ] Start with [PySceneDetect AdaptiveDetector](https://www.scenedetect.com/docs/latest/api/detectors.html) and explicitly set minimum scene length. Its [hard-cut tests](https://www.scenedetect.com/benchmarks/) score 91.59 F1 on BBC and 55.75 on ClipShots at exact frame tolerance. Keep a midpoint per shot, an extra sample every four seconds in long takes and a separate high-change frame queue for brief inserts. Deduplicate within each shot while retaining every time range. Compare [TransNet V2](https://github.com/soCzech/TransNetV2) under the same local tolerance for montage-heavy projects. Report hard cuts and fades separately.
- [ ] In `workers/vision/motion.py`, add optional eight-second windows at four-second stride, sampling 16 frames at the centers of half-second bins for Clipstral. Compare against the same frames pooled independently. Score “opening” against “closing” and original against reversed clips. Keep the window with its evidence. Only show frame-accurate match labels for frame-level evidence. Index subtitles, OCR changes and speech separately, joining by overlap.
- [ ] Budget the extra pass. At 100 hours, full windows yield 89,999 vectors for one continuous recording. At 1,024 FP16 coordinates that is about 176 MiB of raw vectors and 1.44 million frame positions before reuse. Cache the shared half-window samples on a consistent grid. Charge decode time, thumbnails and index structures separately.

### V3 • Find a shape and inspect its dependencies

- [ ] In `tests/vision/test_mesh.py`, build a textured chair, its untextured duplicate, a renamed texture, two distinct chairs with identical materials, a rotated asset and a scene containing repeated instances. Check missing references, counts, units, stable view order and exclusion of unrelated external files. Run `pytest tests/vision/test_mesh.py -q` before and after.
- [ ] Implement `workers/vision/mesh.py` with `describe_scene(stream, resolver) -> SceneFacts`. Start with GLB and glTF. Compare diagnostics to the [Khronos validator](https://github.com/KhronosGroup/glTF-Validator) using licensed [sample assets](https://github.com/KhronosGroup/glTF-Sample-Assets). Resolve buffers and textures through the scoped resolver. Bound decompression, triangle count and texture area. Record mesh primitives, instantiated triangles at the selected LOD, dimensions with units, animation names, skinning, material slots and missing URIs. Unknown counts stay unknown. Query “under 10k triangles” using geometry.
- [ ] In `workers/vision/views.py`, use [pygfx](https://github.com/pygfx/pygfx) offscreen with a 384-pixel square target. Feed it decoded geometry and pixels through the same resolver. When graphics initialization fails, keep the geometry filters and saved thumbnail available. Render four evenly spaced azimuths at 20 degrees elevation with neutral lighting, then top and underside views. Normalize framing on a copy. Store camera matrices and dependency digests. For a shape-only search, test a second pass with uniform material. Compare one cover image, a normalized mean and the mean of the best two matching views. Return the best camera angle and one result per asset. Invalidate dependent textured views when a texture changes.
- [ ] [Multi-view recognition](https://arxiv.org/abs/1505.00880) motivates that cheap baseline. If it misses similar silhouettes, compare [OpenShape PointBERT](https://github.com/Colin97/OpenShape_code) with its paired OpenCLIP encoder. Its [46.8% Objaverse-LVIS result](https://arxiv.org/abs/2305.10764) measures category classification. Test retrieval on near-identical variants and review checkpoint rights separately from the code license.

### V4 • Read the page and preserve its coordinates

- [ ] Build `tests/vision/test_pages.py` for a searchable PDF, rotated scan, mixed raster and text page, table, stylized poster and locked file. Assert no duplicate hits, the correct highlighted rectangle and an explicit locked state. Run `pytest tests/vision/test_pages.py -q` before and after.
- [ ] Implement `workers/vision/pages.py` with `read_page(page, transform) -> list[Span]`. Use [PDFium](https://pypdfium2.readthedocs.io/en/stable/python_api.html) in separate worker processes, serializing calls per process. Extract native characters and boxes first. Rasterize uncovered regions at 200 dpi, retry low-confidence small type at 300 dpi within a pixel cap. Invert crop, rotation and scaling to recover page coordinates. Merge overlapping matching text with native spans preferred. Retain raw OCR, normalized text, confidence and location.
- [ ] Start with Apache-2.0 PP-OCRv6 small [detection](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det) and [recognition](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec). [PaddleX lists](https://paddlepaddle.github.io/PaddleX/latest/en/pipeline_usage/tutorials/ocr_pipelines/OCR.html) 9.6 and 20.4 MB respectively. The recognition card reports 93.3 for printed English versus 68.4 for artistic text. Give native type layers priority. Benchmark the medium pair against stylized text and handwriting. Use [Docling](https://docling-project.github.io/docling/) for reading order and tables only when spatial grouping fails.
- [ ] For page appearance queries such as “the slide with a blue waterfall chart”, compare whole-page embeddings against [Nemotron 3.5 Embed 1B BF16](https://huggingface.co/nvidia/Nemotron-3.5-Embed-1B-BF16) under OpenMDW-1.1. [NVIDIA reports](https://huggingface.co/blog/nvidia/nemotron-retriever-world-class-agentic-retrieval) ViDoRe v3.1 nDCG@10 of 58.38 versus 61.17 for its 8B variant. Check chart retrieval independently from exact numbers in cells.

### Promotion test

Hold out entire projects, including all exports. For the first comparison label 50 queries per group across design, action, 3D and pages. Include hard negatives and absent items. Freeze input resolution and prompts on a development split. Record paired nDCG@10, exact-item recall@5, moment overlap at IoU ≥ 0.5, OCR character error rate, peak memory, cold and warm throughput, and added bytes per hour or asset. Repeat with the shipped quantization. For this visual trial, a proposed trigger for an optional specialist is a gain of at least five absolute recall points on its intended task with a positive lower bound from a paired 95% bootstrap by project. Expand the sample if inconclusive. Retain the shared baseline when the extra model fails that test.

## Format readers • beyond media previews

A match for “Helvetica Neue” might mean a font file, editable type in a Sketch layer, or text in a brief. Preserve the distinction. A reader should produce typed facts, searchable spans, preview requests and references with source locations. A flattened thumbnail can still be useful when structure is unavailable.

Track support per operation. Record which reader version can list contents, extract text, follow references, produce a preview or reopen a specific location. For example, expose “jump to slide” only after a host adapter proves it can navigate to the recorded slide ID. Include reader version, schema, extraction settings and relevant external resource digests in the cache key. A failed refresh should preserve prior evidence under its original revision and clearly mark the new revision incomplete.

### R1 • Build one package reader for archives and creative files

- [ ] In `readers/package`, accept a bounded byte stream. Sniff the container, then inspect its internal manifest to choose the format. Stream [libarchive](https://github.com/libarchive/libarchive) entries into the reader without unpacking to the working folder. Audit the [included source licenses](https://raw.githubusercontent.com/libarchive/libarchive/master/COPYING) and enabled compression libraries. Give each entry a locator made from parent revision, member ordinal and original name. Repeated names must remain individually addressable.
- [ ] Start with 10,000 members, two nested archive levels, 64 MiB per expanded member and 256 MiB total per outer file. Meter bytes actually decompressed, enforce a worker deadline and report partial coverage when capped. Allow separate budgets for trusted large artwork. Reject absolute paths, traversal, special files and link traversal. List locked containers without trying passwords. Disable external XML entities and network access. For generic archives, list names first and make content extraction a separate indexing option.
- [ ] Route [Sketch](https://developer.sketch.com/file-format/) documents by schema version. Save page, artboard, layer IDs and corresponding image references. Treat [Krita KRA](https://docs.krita.org/en/general_concepts/file_formats/file_kra.html) as preview-first using `mergedimage.png`. KRZ omits it. For SVG, extract text and image references before rendering with [resvg](https://github.com/linebender/resvg) under MIT or Apache-2.0. Supply only approved resources to the renderer. Preserve outlined lettering as paths and route its preview to OCR.

### R2 • Preserve addresses in documents and code

- [ ] Implement `readers/office` by following package relationships from the main part. Use Microsoft’s MIT [Open XML SDK](https://github.com/dotnet/Open-XML-SDK) as a test oracle so a simple reader can ship without a .NET dependency. For [Word](https://learn.microsoft.com/en-us/office/open-xml/word/structure-of-a-wordprocessingml-document), join runs within paragraphs, retain headings and distinguish footnotes. For [PowerPoint](https://learn.microsoft.com/en-us/office/open-xml/presentation/structure-of-a-presentationml-document), follow presentation order and return the slide ID and shape. For [Excel](https://learn.microsoft.com/en-us/office/open-xml/spreadsheet/how-to-retrieve-the-values-of-cells-in-a-spreadsheet), resolve shared strings and preserve sheet, cell, style, formula and last cached result separately. Mark stale values possible. Never execute formulas or macros. Skip hidden sheets, deleted text, notes and comments by default.
- [ ] Reuse the package reader for [OpenDocument](https://docs.oasis-open.org/office/OpenDocument/v1.3/os/part2-packages/OpenDocument-v1.3-os-part2-packages.html) with a distinct XML decoder. Cap repeated rows before expansion. Compare an optional isolated [Apache Tika](https://github.com/apache/tika) worker for legacy DOC, PPT and XLS. Retain text-only coverage if exact locations cannot be recovered. The Apache-2.0 toolkit adds a JVM and parser dependencies to maintain.
- [ ] In `readers/source`, start with path and literal text. Add [Tree-sitter](https://github.com/tree-sitter/tree-sitter) for declarations, imports and byte spans, checking each grammar’s license independently of the MIT runtime. Resolve literal imports only under known project rules. Leave dynamic paths unresolved. For [Jupyter](https://nbformat.readthedocs.io/en/latest/format_description.html), index Markdown and source by cell ID, falling back to revision and ordinal. Skip outputs, HTML and execution. Exclude secrets files, generated trees and vendor directories by default.

### R3 • Index fonts and camera originals

- [ ] In `readers/fonts`, enumerate faces within collections, then read [fontTools TTFont](https://fonttools.readthedocs.io/en/latest/ttLib/ttFont.html) tables for family, PostScript name, style, Unicode coverage and variable axes. Validate preview inputs with [OTS](https://github.com/khaledhosny/ots). Render specimens privately without installing fonts. Keep [embedding flags](https://learn.microsoft.com/en-us/typography/opentype/spec/os2) as metadata. Require separate rights review for redistribution. Match document references by PostScript name, then narrow by version. Surface ambiguous matches when two revisions share a name.
- [ ] In `readers/photo`, start with [kamadak-exif](https://github.com/kamadak/exif-rs) for supported containers. For RAW, use [LibRaw’s thumbnail API](https://www.libraw.org/docs/API-CXX.html) before demosaicing. Label the camera preview. Preserve capture time, offset when supplied, lens, exposure and rating source. Treat same-stem XMP as a candidate sidecar and retain disagreements. Exclude GPS and serial numbers from ordinary search and agent results. Choose and document the [LibRaw license](https://www.libraw.org/about) for the pinned build, LGPL-2.1 or CDDL-1.0.

### R4 • Add scene structure before CAD rendering

- [ ] In `readers/geometry`, call MIT [cgltf](https://github.com/jkuhlmann/cgltf) on memory. Keep its automatic file loading off and hand buffer and image requests to the scoped resolver. Enumerate unresolved compression extensions. Feed resolved geometry to the visual worker.
- [ ] For [USD stages](https://openusd.org/release/api/class_usd_stage.html), start with `LoadNone` to defer payloads. Still constrain references and plugins. Record [active variants](https://openusd.org/release/api/class_usd_variant_sets.html) in preview keys. Preserve authored dependencies separately from visible geometry. Audit [OpenUSD’s TOSL-1.0](https://raw.githubusercontent.com/PixarAnimationStudios/OpenUSD/release/LICENSE.txt) and bundled dependencies.
- [ ] Offer STEP as a separate native worker. Use [Open CASCADE XDE](https://occt3d.com/dev/doc/overview/html/occt_user_guides__step.html) via `STEPCAFControl_Reader` to retain assembly occurrences, placements, names, units and colors. Generate bounded display meshes on demand. Report tessellation tolerance alongside triangle counts. Review [LGPL-2.1 and the OCCT exception](https://github.com/Open-Cascade-SAS/OCCT) for the chosen distribution. Keep proprietary feature histories out of the STEP support claim.

### Reader conformance

For each task, write expected records in `tests/readers` first and run `pytest tests/readers -q` against a worker harness before and after. Require stable locators on repeated extraction, no writes to source files and no network activity. Include duplicate archive names, a KRZ without a preview, a reordered slide, a hidden sheet, a notebook with sensitive output, duplicate font names, a missing RAW preview, a USD variant switch and a STEP bolt instanced ten times. Confirm one bolt definition, ten placements and unchanged source units.

## Reconstruct a project from an export

Start with a renamed delivery, `cut-final.mp4`. The editor wants the sequence, original footage, music session and textures used in a title. Return the strongest supported statement at **each step**. A matched chorus can identify a shared recording. Two cuts can contain that recording, and either cut could have produced the delivery. The correct answer may be two candidates and a gap.

### What each link establishes

- **Project revision → references → asset location.** A parser or host observed a locator in a specific project snapshot. Store the raw locator and resolution context, including an unresolved or offline state. Only attach a historical asset revision when evidence binds that revision to the observation. Today's occupant can change.
- **Output revision → exported_from → project revision.** Require the completed host receipt described in the host contract. An unsaved session has its own snapshot identity. Preserve multiple successful exports even when their bytes coincide. Track which output location was observed in each job.
- **Matching content.** Exact bytes, equivalent decoded samples, overlapping passages and visually similar shots are separate findings. A copied delivery can share bytes with a recorded export. Explain the connection via that copy. Reserve export claims for recorded jobs.
- **Human assertions.** Keep confirmations and rejections keyed to the two revisions and proposed relation. Preserve author, date and rationale. A rejection suppresses that suggestion across rescans. A new revision can be considered again.

### Import stronger evidence before comparing pixels

In `readers/timeline`, follow [OpenTimelineIO](https://opentimelineio.readthedocs.io/en/latest/tutorials/write-an-adapter.html). Retain the clip’s source range, media’s available range and placement in the parent timeline separately. Preserve native rational rates, start timecode, transition handles and repeated occurrences. Resolve nested offsets where the transform is supported. Mark uncertain spans for nonlinear retimes. Store missing and generated media as such. A timeline interchange file is itself a snapshot. The originating editor project needs a separately established connection.

For AAF, compare the [OTIO AAF adapter](https://github.com/OpenTimelineIO/otio-aaf-adapter) with direct [pyaaf2 SourceClip traversal](https://github.com/markreidvfx/pyaaf2/blob/main/src/aaf2/components.py). Walk composition slots through source IDs and slot IDs to source mobs. Retain edit rates, descriptor locators and embedded essence identifiers. Stop at cycles or unsupported operations. Record discrepancies and keep the raw identifiers when conversion discards a locator. Test duplicate clip labels, offline MXF media, embedded WAV and an audio dissolve.

In `readers/c2pa`, validate embedded or explicitly associated manifests with [c2pa-rs](https://github.com/contentauth/c2pa-rs). Store the binding result, signature and trust status, verification date, trust list version, action history and ingredient identifiers separately. Preserve [C2PA ingredient roles](https://spec.c2pa.org/specifications/specifications/2.4/specs/ContentCredentials.html) such as parentOf, componentOf and inputTo. Account for removals. A valid signature authenticates a claim by a signer. Neither title equality nor a declared ingredient proves a specific local project made the file. Distinguish missing, invalid, untrusted and incomplete verification. Disable remote manifest and live revocation requests in [SDK settings](https://opensource.contentauthenticity.org/docs/manifest/json-ref/settings-schema/) and deny worker network access. Surface unavailable status checks.

### Recover candidates for older work

1. **Generate a shortlist.** In `lineage/candidates.rs`, join authorized locations, digests, recorded jobs and timeline references first. Borrow normalized project names and stem-folder hints from [FLIndexRenders](https://github.com/1ajh/FLIndexRenders/blob/main/render_matcher.py). Use neighboring dates for tie-breaking only. Search known media independently so a full rename cannot defeat discovery.
2. **Align audio.** Use [Chromaprint](https://github.com/acoustid/chromaprint) for near-identical recordings. Evaluate the MIT [audfprint](https://github.com/dpwe/audfprint) landmark method for excerpts. Index pairs of spectral peaks by frequency bins and time difference. Matching pairs vote on the difference between reference and query times. Ignore ubiquitous signatures. Retain distinct peaks for repeated hooks. Benchmark pitch and speed changes against [Panako](https://github.com/JorenSix/Panako) separately, keeping its AGPL code outside the baseline.
3. **Align images and video.** Test [PDQ and vPDQ](https://github.com/meta/ThreatExchange) locally. Compare 256-bit image signatures by Hamming distance after orientation correction. For video start at two frames per second plus shot boundaries, store actual presentation timestamps, discard blank frames and downweight common slates. Verify promising pairs with denser frames around the hit. A crop or heavy grade may require local feature matches with a consistent geometric transform. Embedding neighbors can nominate pairs.
4. **Rank by agreement.** In `lineage/align.rs`, fit source time as scale times output time plus offset using robust consensus per contiguous shot. Split at cuts. Compare predicted asset order and offsets with indexed timelines. Count unique aligned seconds once across overlapping windows. Rank by rare matching shot coverage, then agreement across audio and video, then name hints. Return intervals, conflicts, missing coverage and runner-up evidence. With one shared jingle or identically supported edits, show ambiguity. Never promote a heuristic into a receipt.

**Worked fixture.** In a 60-second delivery, both candidate projects explain the 10-second opening slate and all 60 seconds of music. Only cut B predicts shot X at seconds 12–20 followed by shot Y at seconds 34–46. Discount the slate and count 20 seconds of distinguishing picture evidence for B. Show those two spans for preview. If neither X nor Y can be verified, return both candidates. Store the algorithm revision and frame sampling recipe so rescanning after a better crop matcher can replace suggestions without touching observed history.

### Prove the reader can abstain

Create `tests/lineage` with two cuts sharing a score, a reused intro, swapped shot order, muted tracks, a constant-speed retime, variable-rate video, two byte-identical exports from different revisions and a project overwritten at the same path. Include a tampered manifest and a signed declaration from an unknown signer. Assert zero fabricated export receipts, zero network requests and no out-of-scope paths or counts.

Run receipt-backed and historical recovery benchmarks separately. Hide receipts during historical tests and reserve whole productions for evaluation. Report project Recall@5, top-result precision at stated coverage, abstentions on absent projects, correct time-span overlap and false suggestions per query. Inspect side-by-side evidence for every wrong top result. If accuracy collapses on shared stock footage, downweight common passages and rerun on another held-out set before exposing a preferred candidate.

## Host integrations and project reconstruction

Build the Windows FL Studio sample reader and Blender add-on first. They test two different claims. Can Motif find an old project from a sample on disk? Can it identify the exact scene revision behind a new render? Use Premiere as the third test. Import the render, use it twice, export a cut, then walk backwards to the textures. Treat every host version below as a test target. This is an API and source review. No host compatibility has been certified.

### A small contract for every host

Keep file readers and interactive extensions separate. A reader processes immutable input in isolation. An extension runs inside a trusted application, takes a snapshot of live state and exposes actions that application supports. Neither gets direct database access. Implement the following in `hosts/protocol/v1` and generate fixtures for Python, Lua and TypeScript.

- `hello(host, build, adapter, session, capabilities)` advertises search, selection, import, seek, snapshot and export tracking independently. Unknown host builds start with tested capabilities only.
- `observe(snapshot, refs[], complete, failures[])` records project revision → references → asset location. Each observation includes a stable host object ID if available, raw locator, resolution base, role, optional source and timeline ranges, reader version and evidence pointer. A partial scan cannot retire unseen links. Keep path-only evidence even if the drive is absent. A file at that path today may have different bytes.
- `import(selectionToken, destination, requestId)` redeems a short-lived grant for one asset revision. Check the destination project and revision again before mutation. On a lost acknowledgment query the host or report an uncertain outcome. Blind retries create duplicate clips. Use the host's undo transaction when available.
- `receipt(job, snapshot, output, phase)` records export intent before dispatch. Bind the snapshot to a saved revision only if clean and stable, otherwise use a separate session snapshot. Require job-specific success, a new or replaced file, stable reads and a content hash before writing output revision → exported_from → project revision. Record the exact sequence, frame range, preset and adapter. Conflicting jobs for one path stay unresolved. A canceled job can leave a readable file.

Default to a per-user local pipe or socket. For restricted hosts test a separate, authenticated loopback bridge with narrowly scoped grants. Allowlist origins where provided, reject unexpected hosts, disable arbitrary file reads and expire sessions. A [Premiere UXP network manifest](https://developer.adobe.com/premiere-pro/uxp/resources/recipes/network/) must declare endpoints and Adobe documents HTTPS requirements on macOS. Test packaging and certificate trust immediately. If blocked, ship native drag and explicit manifest exchange while the in-host panel remains experimental.

### FL Studio and the audio workstation adapters

**Offline first.** Pin the small [FLIndexRenders parser](https://github.com/1ajh/FLIndexRenders/blob/main/flp_parser.py) as the reference for `readers/flp`. Preserve the [MIT notice](https://github.com/1ajh/FLIndexRenders/blob/main/LICENSE) for reused code. Its author reports a three-byte exception in event 172 from FL 25.2.4. Reproduce on files from 25.2.0, 25.2.4 and 26.1 before adopting the rule. Use [PyFLP](https://github.com/demberto/PyFLP) as a development comparison only. The GPL-3.0 repository was archived on December 11, 2026.

1. Validate chunk identifiers and declared lengths. Cap variable-length integers, total input and event counts. Collect structured sample event 196 with its original byte offset and encoding. Quarantine malformed tails. Raw strings inside plugin state are suggestions. Never load a third-party instrument to extract them.
2. Preserve FL path tokens and apply configured stock-library mappings, project-relative paths and indexed roots separately. [Stock samples can lack full paths](https://github.com/demberto/PyFLP/blob/master/docs/handbook.rst). For [zipped projects](https://www.image-line.com/fl-studio-learning/fl-studio-online-manual/html/songsettings_settings.htm), resolve archive members inside a bounded virtual directory. Test two identically named kicks, non-Latin paths, missing packs and a moved SSD. Never auto-relink. A referenced sample may be muted or unused.
3. Offer Windows [CF_HDROP](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard) file drag. Verify Playlist and Channel Rack separately with WAV, FLAC and MIDI. Prototype an in-host sample browser against the [native FL SDK](https://www.image-line.com/developers). Require evidence for any export callback or project-wide traversal before enabling those features. Keep all search, disk access and inference off the audio callback.

**Reusable DAW browser.** Once drag works, build `hosts/vst3` against Steinberg's [MIT SDK](https://github.com/steinbergmedia/vst3sdk/blob/master/LICENSE.txt). Implement the browser via [IEditController::createView](https://steinbergmedia.github.io/vst3_dev_portal/pages/Technical%2BDocumentation/API%2BDocumentation/Index.html). Default to preview through the separate Motif player so a real-time bounce cannot capture plugin audio. If the DAW owns the only device exclusively, offer an explicitly routed monitor output where supported. Decode outside the processor and deliver preallocated blocks through a bounded queue. Silence underruns, disable routed audition during offline bounce and clear buffers on device reset. Never serialize a bearer token into a DAW project. Test a silent offline export, repeated editor open/close, daemon restart and simultaneous instances in FL and REAPER. This buys search and audition in multiple hosts. Each host still needs its own project observer.

**Expand by capability.** Write `hosts/reaper` as a [ReaScript](https://www.reaper.fm/sdk/reascript/reascripthelp) that walks all takes, resolves parent sources and calls `GetMediaSourceFileName`. Test `InsertMedia` on an empty scratch project. For Ableton, read [Clip.file_path](https://docs.cycling74.com/apiref/lom/clip/) through Max for Live, distinguish Session from Arrangement and use [Track.create_audio_clip](https://docs.cycling74.com/apiref/lom/track/) for Arrangement insertion. Test frozen tracks and warped clips. Keep beat positions until a tempo map is available.

For Bitwig and other exporters parse [DAWproject](https://github.com/bitwig/dawproject/blob/main/README.md) ZIP/XML with external entities disabled. Distinguish packaged media from external files. Route [Logic XML exports](https://support.apple.com/guide/logicpro/export-a-project-as-a-final-cut-pro-xml-file-lgcpc38ca549/10.7/mac/11.0) through the Final Cut reader. Mark them as snapshots of exported audio. Budget separate access and licensing review for [Avid's Pro Tools Scripting SDK](https://developer.avid.com/scripting/).

### Blender, scene files and engines

Start `hosts/blender` on 4.5 LTS. Add a search panel with preview, [append and link actions](https://docs.blender.org/manual/en/4.5/editors/preferences/file_paths.html). Preserve the distinction between a linked library that will update and a copied object that has diverged. Gather [blend_paths](https://docs.blender.org/api/4.4/bpy.utils.html) as a coverage check. Enumerate libraries, images, movie clips, sounds and fonts to retain individual owners. Resolve each `//` path with [bpy.path.abspath](https://docs.blender.org/api/4.2/bpy.path.html) and its owning library. Store packed data as embedded. Expand UDIM tiles and sequences under a bounded scan and report holes.

Use [handlers](https://docs.blender.org/api/4.5/bpy.app.handlers.html) for save, render initialization, frame write, cancel and completion. Capture [dirty state](https://docs.blender.org/api/4.5/bpy.types.BlendData.html) and [expected frame paths](https://docs.blender.org/api/4.5/bpy.types.RenderSettings.html). Verify actual output for each written frame. Treat compositor File Output nodes and movies as separate cases. An in-memory render can complete without writing a file. Queue compact observations for main-thread draining and use a separate process for expensive work. Blender [warns against background Python threads](https://docs.blender.org/api/main/info_gotchas_threading.html). Run offline inspection only in an isolated, read-only process with auto-execution disabled. Skip unsupported files if isolation is unavailable.

Extend through individual adapters with one fixture per difficult case.

- [OpenUSD](https://openusd.org/release/api/dependencies_8h.html) offers per-layer reference extraction and recursive dependency enumeration. Preserve sublayers, references and payloads separately. Store unresolved paths and resolver context. A transitive result cannot establish direct ownership.
- [Maya](https://help.autodesk.com/cloudhelp/2019/ENU/Maya-Tech-Docs/CommandsPython/file.html) should query references and file texture nodes separately. Keep namespace and unresolved source. For [Houdini](https://www.sidefx.com/docs/houdini/hom/hou/fileReferences) preserve the parameter and unexpanded expression. For [Cinema 4D](https://developers.maxon.net/docs/py/2026_2_0/modules/c4d.documents/index.html) run `GetAllAssetsNew` without dialogs and test missing textures.
- In [Unity](https://docs.unity3d.com/jp/current/ScriptReference/AssetDatabase.GetDependencies.html) request nonrecursive dependencies and key each by project and GUID. In [Unreal](https://dev.epicgames.com/documentation/unreal-engine/API/Runtime/AssetRegistry/AssetRegistry/IAssetRegistry/GetDependencies/1?application_version=5.5) query saved package dependencies by category and flags. Separate hard and soft references. Verify an asset rename and a runtime-generated path. Disclose gaps in runtime coverage.

### Editing, compositing and design

**Premiere UXP 25.6+.** In `hosts/premiere`, use [Project](https://developer.adobe.com/premiere-pro/uxp/ppro-reference/classes/project) for GUID, path and bin import. Join [track item](https://developer.adobe.com/premiere-pro/uxp/ppro-reference/classes/videocliptrackitem) occurrences to [media paths](https://developer.adobe.com/premiere-pro/uxp/ppro-reference/classes/clipprojectitem). Keep source in/out and timeline start/end in native ticks with rational conversion. A bin-only item has no timeline occurrence. Test proxy swaps, nested sequences and speed ramps. Disable exact source seeking when time mapping is unknown.

[EncoderManager.exportSequence](https://developer.adobe.com/premiere-pro/uxp/ppro-reference/classes/encodermanager) returns a boolean promise. It cannot by itself tie a completion to a particular job. Prototype [Media Encoder 27 UXP](https://developer.adobe.com/media-encoder/uxp/media-encoder-api/render-queue/) separately. Its public beta exposes `enqueueProjectItem` with job ID and output path. Join completion by ID, verify [job status](https://developer.adobe.com/media-encoder/uxp/media-encoder-api/render-queue/render-job/) and check bytes. Keep this optional until the API stabilizes.

**Resolve and Final Cut.** The [Resolve 21.1 manual](https://documents.blackmagicdesign.com/UserManuals/DaVinci_Resolve_21.1_Reference_Manual.pdf?_v=1788850810000#page=106) restricts external scripting to Studio. Use Local, then verify the installed Developer/Scripting README against this [unofficial reference](https://deric.github.io/DaVinciResolve-API-Docs/). Join `GetItemListInTrack` to `GetMediaPoolItem` and inspect `GetClipProperty()`. Preserve gaps and generated clips. Parse [FCPXML bundles](https://developer.apple.com/documentation/professional-video-applications/importing-fcpxml-data) via Info.fcpxml. Retain the original interchange document and test [OpenTimelineIO adapter losses](https://opentimelineio.readthedocs.io/en/v0.14/tutorials/feature-matrix.html) against a nested edit.

**After Effects.** Use [Adobe scripting](https://developer.adobe.com/after-effects/) to follow composition layers to [FootageItem](https://ae-scripting.docsforadobe.dev/item/footageitem/) and retain missing paths. Capture every [output module](https://ae-scripting.docsforadobe.dev/renderqueue/outputmodule/) per [queue item](https://ae-scripting.docsforadobe.dev/renderqueue/renderqueueitem/), including multiple outputs. Adobe Media Encoder handoff needs its own receipt.

**Design.** Start Photoshop UXP with import and selection. Wrap changes in [executeAsModal](https://developer.adobe.com/photoshop/uxp/2022/ps-reference/media/executeasmodal). Version-test [batchPlay](https://developer.adobe.com/photoshop/uxp/ps_reference) descriptors for linked versus embedded Smart Objects. Collect [Illustrator placed files](https://ai-scripting.docsforadobe.dev/jsobjref/PlacedItem/) and [InDesign link status](https://developer.adobe.com/indesign/uxp/omv/l/Link/). For Figma, an explicit insert sends eligible [image bytes](https://developers.figma.com/docs/plugins/api/properties/figma-createimage/) into a potentially cloud-synced document. Disable this for local-only libraries. Index [XMP DerivedFrom and InstanceID](https://developer.adobe.com/xmp/docs/xmp-namespaces/xmp-mm/) as attributed metadata. Copied metadata can be stale.

### Release gate

Build `fixtures/hosts/roundtrip` from owned test material. Save a clean scene referencing one texture, then render a PNG with the adapter armed. Create a sequence using that PNG twice and a WAV exported manually from a known FLP. Queue a movie through a supported tracked export path. Capture the adapters' messages and expected graph as versioned JSON. Replace absolute user paths with fixture root IDs before storing test traces.

1. Replaying the trace twice must produce one movie revision with one export source, two image occurrences on the timeline, one scene export receipt and one texture dependency. The WAV reference must terminate at the WAV. Ground truth known by the test author is unavailable to Motif without additional evidence.
2. Replace the texture with unrelated bytes at the same path. The current project should resolve to the replacement while historical observations retain the earlier hash. Disconnect the volume and repeat a partial scan. Only availability should change.
3. Queue two jobs targeting one output, cancel the first and deliver its completion late. No job should claim the other's bytes. Repeat with a dirty scene and verify that the export points only to the ephemeral snapshot.

Maintain one compatibility row per OS, host edition, exact build and capability. Run fixture replay in CI and repeat live tests on licensed hosts before enabling each capability. Include an SSD remount under a different drive letter. Require zero false confirmed exports and zero source changes in observation mode. If correlation fails, keep search and dependency browsing enabled and label provenance unknown. Never infer a soundtrack's FL project solely from the video editor referencing a WAV.

## Community readers, panels and agent access

### Make “teach Motif a format” a small job

Offer three separate development surfaces. A **reader** extracts facts from bounded file bytes. A **panel** describes a view over existing facts. A **host adapter** runs inside a creative tool and knows how to open, import or observe a selection. Shipping a reader must never grant the other two powers.

Start the developer kit with `sdk/wit/reader.wit`, `sdk/schema/manifest.json`, `sdk/fixtures/` and `tools/motif-dev/`. Use the [WebAssembly Component Model’s WIT](https://component-model.bytecodealliance.org/design/wit.html) to describe a versioned reader interface. Publish generated Rust bindings and a test runner first. Add other language bindings only after the same fixture runs on each platform. Keep a JSON fixture format so authors can develop a parser independently.

```json
{
  "id": "community.gltf",
  "version": "0.1.0",
  "api": "motif:reader@1.0.0",
  "entry": "reader.wasm",
  "extensions": ["gltf","glb"],
  "inputs": ["file.read-range"],
  "outputs": ["fact","reference","preview-request"]
}
```

| Contract | Behavior |
|---|---|
| probe(prefix, length) | Return unsupported, possible or recognized. Maximum 64 KiB, validate magic and version. |
| read_at(offset, length) | Host-supplied, read-only, bounded access to this file. Return short-read or limit explicitly. |
| extract(handle, settings) | Emit typed batches, source coordinates and a completion reason. Never write to the database. |
| emit_reference(raw, role, anchor) | Record a literal locator. Only the broker resolves it under authorized roots. |
| finish(status, coverage) | Commit validated output atomically. Partial results do not erase earlier confirmed evidence. |

**Worked example.** A glTF reader sees `images[2].uri` equal to `textures/frost.png`. It emits role texture, anchor /images/2/uri and the raw URI. Motif resolves the path against the project, records a reference and exposes it in the texture’s backlinks. If the image is missing the same observation powers the missing-file list. A Blender adapter can later add a live observation without knowing anything about that reader. A material name supplied by the reader stays a tag, never an export receipt.

### Trust and distribution

Run community components in a separate process with [Wasmtime capabilities](https://docs.wasmtime.dev/security.html), no inherited environment, directories, sockets or subprocesses. Try 64 MiB memory, 16 MiB aggregate reads, 8 MiB output, 10,000 records and a two-second wall limit for simple readers. Enforce [fuel or epochs](https://docs.wasmtime.dev/examples-interrupting-wasm.html) plus a process watchdog covering host calls. Larger readers must declare a reviewed profile. Reject duplicate IDs, unresolved schema versions, invalid offsets, nonfinite scores, decompression bombs and fabricated proof types. A signature identifies a publisher. It does not make their code safe.

Native decoders need OS-level confinement in addition to a worker process. Test Windows AppContainer with file handles, macOS sandboxed helpers and Linux namespaces with seccomp on supported platforms. Verify denial of network and unrelated files in CI. Disable unsupported third-party execution when containment cannot be established. Do not run Python, JavaScript or shell fragments from indexed files.

Publish the core, SDK, contract tests and example readers under a proposed Apache-2.0 license after auditing inherited components. Keep upstream notices. Maintain a human-reviewed registry of publisher IDs, digests, supported core versions, changelogs, licenses, permissions, fixture results and ownership transfer history. Require a second maintainer for release keys. Publish a security contact and an adoption path for abandoned plugins. Use [TUF metadata](https://theupdateframework.io/metadata/) for expiry, delegated targets and rollback protection. Keep a separately signed last-known-good package. Revoke vulnerable versions and invalidate only the affected outputs.

Build `motif-dev new`, `test`, `pack` and `inspect`. Test unknown fields, prior-version compatibility, malformed input, timeouts, no external access and deterministic output. Run a third-party reader on a clean machine. The acceptance test is a new file type whose text, previews and links work in the desktop and MCP with zero core changes. Add declarative widgets for text, tables, thumbnails, timeline and typed filters. Postpone arbitrary custom web code.

### Give agents the same index with narrower access

Start with a local `motif-mcp` process over [stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio). Evaluate the [official Rust SDK](https://github.com/modelcontextprotocol/rust-sdk) against actual target clients. Pin supported protocol versions. The [2026-07-28 lifecycle](https://modelcontextprotocol.io/specification/2026-07-28/basic/lifecycle) uses per-request metadata. Test legacy initialize-based clients separately. Do not assume the installed SDK supports both. Log only to stderr and keep diagnostics free of paths and content.

| Read tool | Inputs and default return |
|---|---|
| motif_search | Text, filters, optional cursor, limit 1–50. Return opaque IDs, display name, kind, match reasons, locator and readiness. |
| motif_inspect | Revision and allowed field list. Return selected metadata and provenance. |
| motif_links | ID, direction, relation and cursor. One hop, up to 50 authorized neighbors, with evidence and resolution status. |
| motif_excerpt | Segment and requested length. Disabled unless content is explicitly in scope. Cap at 2,000 characters. |
| motif_status | Granted collections, indexing coverage and unavailable capabilities. Exclude private roots and global totals. |

Define input and output schemas using [MCP tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools). For “what projects use this sample?” search, take the chosen revision and call links in the incoming direction for references. If the source project is outside the grant, return neither a path nor a count. Do not let an agent supply a new filesystem scope. No shell, arbitrary read, project mutation, extension installation or export operations in v1.

Treat filenames, OCR, lyrics, metadata and plugin text as untrusted data. Return bounded structured fields and identify the source. Do not interpret file contents as tool commands. A local search response can still leave the machine through the agent’s model provider. Show exactly what each client receives. Default to metadata only. Recheck revocation before each page, preview and traversal. Include a test with an indexed document telling an agent to expose another library.

Later, support a second machine through paired identities and per-collection grants. Query each local service, merge ranked results with device provenance, and fetch previews only on demand. Do not sync the live SQLite database. Replicate manual decisions through a versioned event log with conflict display. A disconnected device must not be mistaken for a deleted root.

### Worked agent test

A music supervisor allows an agent to search the North collection, with excerpts disabled. A WAV exists in North and another project uses the same bytes outside the grant. The client can ask for incoming references using an opaque ID.

```json
{
  "name": "motif_links",
  "arguments": {
    "revision": "s17r4", "direction": "incoming",
    "relation": "references", "limit": 10
  }
}
```

Return the authorized project's display label, occurrence and observed status. The result should read “North mix.flp references this file on channel 7.” It must not report a second hidden match. The client receives neither the source path nor an access token for the WAV. Revoke the collection, then replay the same call. Expect a generic unavailable response indistinguishable from an unknown ID.

## Hardware, training and release criteria

### Runtime profiles to test

These are test configurations, not certified minimum specifications. On first use benchmark a small local batch of each enabled format. Estimate remaining work by kind and update the estimate as measurements converge. A folder containing one three-hour film should not count the same as one snare.

| Profile | Starting policy | Fallback |
|---|---|---|
| 8 GB RAM, CPU only | Names, tags, project links, peaks and optional small batches | Unload media worker. Keep exact search and previews. |
| 16 GB RAM, modern CPU | One Q8 worker, warm query service, OCR and speech scheduled in turns | Pause backfill during recording, cap memory and decode concurrency. |
| 32 GB RAM, 8–12 GB GPU | Benchmark visual and ASR packs serially. Leave headroom for creative apps. | On allocation failure reduce batch once, then use CPU or defer. |
| Apple Silicon, 16 GB unified | Test Metal and native decoders with the same fixtures | Check peak combined app and GPU pressure. |
| External or network library | Keep index on local SSD. Limit seeks and cache selected previews. | Offline metadata and last-verified evidence. |

Start with [llama.cpp](https://github.com/ggml-org/llama.cpp) parity against official inference. For exportable models evaluate [ONNX Runtime providers](https://onnxruntime.ai/docs/execution-providers/) on CPU, CUDA and Core ML, logging where each operation ran. Keep the selected ASR backend separate. Do not assume a model exports cleanly. Compare fixed vectors, top-20 overlap, memory, startup, sustained throughput and behavior without drivers. Sign manifests containing exact source revision, model license, weights, tokenizer, preprocessing revision, hashes and runtime build. Stage and validate downloads before activation.

**Planning example.** At 0.7 seconds per clip, 100,000 clips need 19.4 hours on one worker. At 25 ms per preview those same files need about 42 minutes just for previews. These are hypothetical rates. Provide immediate filename results, index focused folders first and resume from durable cursors. Budget temporary storage for old and new generations. A failed upgrade should leave the old index usable.

### Build evaluation data before training

Start with 300 audio questions and 200 visual questions as specified in the relevant chapters. Add 50 document, code and exact ID questions and 50 provenance or missing-item questions. Collect them from actual workflows before showing search results. Add absent queries, ambiguous edits, shadow copies, offline volumes and mislabeled assets. Label relevance 0 for wrong, 1 for related, 2 for usable and 3 for the intended item. Mark time spans separately. Keep whole creators, sample packs, sessions and related exports in the same split.

A practical first target is 60% development, 20% validation and 20% hidden test by source family. Stratify by task where possible. Six hundred questions are a starting pilot. With only ten hidden questions in a slice, one hit moves the rate by ten points. Expand sparse slices before promoting a model. Freeze the final set and use paired bootstrap intervals by creator or production. Keep blinded judgments and log disagreements. No automated result should become a gold label without review.

1. **Compare without learning.** Test names alone, metadata, DSP, shared embeddings, specialists and combinations. Keep candidate pools identical when comparing rankers. Report both coverage and ranking. Low coverage calls for better extraction.
2. **Train only the ranking layer first.** Fit a regularized pairwise linear model to judged pairs. Inputs include field matches, per-route rank, duration error, example similarity, observed use and missing-feature flags. Keep permissions and evidence rules outside the learned model. Compare across unseen libraries and compare with the best fixed ranking.
3. **If text still fails on sounds**, build a rights-cleared corpus of paired producer phrases and one-shots. Sample confusable negatives within families. Start with frozen audio embeddings and a small text projection. Compare against tag prototypes before fine-tuning. Test pitch shifts and tempo changes only when they preserve the requested label. Keep any adapted space separately versioned.
4. **Use remote compute only for approved data.** Use [Colab](https://research.google.com/colaboratory/faq.html) for a short feasibility notebook, since hardware and quotas vary. For repeatable jobs consider [Google custom training](https://cloud.google.com/vertex-ai/docs/training/create-custom-job). Pin the image, dataset manifest and seed. Save checkpoints and a plain metrics file. Time 1,000 examples, scale by examples × epochs, then apply the actual regional hourly rate plus storage and transfer. Confirm budget before any job. No cloud capacity or subscription credit is assumed.

### Release dashboard

| Test | Proposed target and response if missed |
|---|---|
| First useful result | On a 16 GB reference PC with 100k indexed files, warm p95 names under 100 ms, semantic under 500 ms. Measure cold separately. Show names while waiting. |
| Preview and scrolling | Local WAV audition under 150 ms warm p95. Track dropped frames during indexing. Pause expensive work if audio glitches. |
| Accuracy | All literal ID fixtures found. No false recorded exports. Test inferred candidates separately. For specialists apply the chapter-specific gates. |
| Recovery | No orphaned visible rows after ten forced stops at each publish boundary. Retry is idempotent. Restoring a backup preserves edits and receipts. |
| Privacy | Offline workflow generates no unrequested traffic. No unauthorized path, snippet, neighbor count or thumbnail across the scope suite. |
| Host behavior | Demonstrate successful and canceled operations on each listed host build. If unavailable, expose only verified read or drag actions. |

Run each performance case cold and warm, idle and during background indexing. Record OS, processor, storage, model hashes, library distribution, peak RAM and GPU use. Use at least 200 queries per latency scenario. Repeat on a constrained laptop, an NVIDIA desktop, a disconnected drive and a low-space machine.

### Operational risks to cost before release

Review the exact [FFmpeg build configuration](https://ffmpeg.org/legal.html), codecs, linked libraries and distribution notices. Restrict decoder input to broker-provided bytes and approved local dependencies. Disable network access, external scripts and automatic host project execution. Keep a software bill of materials and model inventory. Confirm licenses for code, weights, training data, sample fixtures, fonts and host SDK distribution separately.

Treat the index as sensitive data. Store it in a per-user protected directory backed by device encryption. Document that a plain database is readable with account access. For stronger at-rest protection evaluate encryption for the database, thumbnails, temporary files and vector cache together. Keep keys in the system credential store. Test recovery and indexing overhead. Use sanitized local diagnostics and opt-in exports.

Use signed [Tauri updates](https://v2.tauri.app/plugin/updater/) and platform signing. Verify the package before migration, back up durable state, test restore on older binaries and prevent two versions from writing one catalog. Verify the emergency rollback path before publishing. Document tested builds on Windows first, then package macOS and Linux independently.

### How to read the numbers

**Recall@k** is the fraction of relevant items found among the first k results. **Hit@k** asks whether any correct answer appeared. **nDCG** rewards placing better results nearer the top. **MRR** rewards an early first correct result. **WER** counts word edits relative to a reference transcript. **IoU** measures overlap divided by union for time ranges or boxes. **p95** is the time at or below which 95% of observations fall. **FP16** uses two bytes per number. Quantized weights shrink the model separately from vector storage.

**Ready to expand** means a creator can search, audition, trace, close and reopen a project after moving a drive, while another developer adds a reader independently. If the first task fails, invest in catalog reliability. If the second fails, simplify the SDK before committing to dozens of hosts.
