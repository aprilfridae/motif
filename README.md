# Motif

Local-first creative media catalog, audio audition, timbre similarity, and provenance tracker built with Rust, SQLite WAL/FTS5, React/TypeScript, and Tauri 2.

## Desktop App (macOS, Windows, Linux)

Motif packages its Rust/SQLite catalog engine (`motif-service`) **directly inside the Tauri 2 desktop binary** — launching the app automatically starts the local catalog in your OS app data folder (`~/Library/Application Support/Motif`, `%APPDATA%\Motif`, or `~/.local/share/motif`) with no separate background daemon needed.

### Develop & Customize Locally

1. **Install frontend dependencies:**
   ```bash
   cd apps/desktop
   npm install
   ```
2. **Run as a native desktop app with live UI reload (HMR):**
   ```bash
   cd apps/desktop
   npm run tauri:dev
   ```
3. **Build native desktop installers on your current OS:**
   ```bash
   cd apps/desktop
   npm run tauri:build
   ```
   Outputs go to `apps/desktop/src-tauri/target/release/bundle/`:
   - **macOS:** `.dmg` + `.app` (`npm run tauri:build -- --target universal-apple-darwin` for Apple Silicon + Intel)
   - **Windows:** `*-setup.exe` (NSIS) + `*.msi`
   - **Linux:** `*.AppImage` + `*.deb` (requires `libwebkit2gtk-4.1-dev libgtk-3-dev libappindicator3-dev librsvg2-dev patchelf`)

### Automated Releases for All 3 Platforms

Push a version tag (e.g. `v0.1.0`) or run **Actions → Release Desktop (macOS, Windows, Linux)** on GitHub to build and attach native installers for **macOS Universal (`.dmg`)**, **Windows x64 (`.exe` / `.msi`)**, and **Linux x64 (`.AppImage` / `.deb`)** automatically via [.github/workflows/release.yml](.github/workflows/release.yml).

### Portable Server / LAN Mode

To run Motif headless or access it across your local network:
```bash
cargo build --release -p motif-service
./target/release/motifd --port 47291 --db ~/.local/share/motif/catalog.db --demo-north ~/.local/share/motif/sample-workspace --seed-if-empty --static-dir apps/desktop/dist
```

## Testing

```bash
cargo test --workspace
cd apps/desktop && npm run typecheck && npm run build && npx playwright test
```
