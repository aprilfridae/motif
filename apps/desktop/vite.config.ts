import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

const pkg = JSON.parse(
  fs.readFileSync(new URL("./package.json", import.meta.url), "utf8"),
) as { version?: string };

function motifUiManifestPlugin(): Plugin {
  let outDir = "dist";
  return {
    name: "motif-ui-manifest",
    configResolved(cfg) {
      outDir = path.resolve(cfg.root, cfg.build.outDir);
    },
    closeBundle() {
      if (!fs.existsSync(outDir)) return;
      const files: Record<string, { sha256: string; size: number }> = {};
      const scan = (relDir: string) => {
        const fullDir = relDir ? path.join(outDir, relDir) : outDir;
        if (!fs.existsSync(fullDir)) return;
        for (const ent of fs.readdirSync(fullDir, { withFileTypes: true })) {
          const rel = relDir ? `${relDir}/${ent.name}` : ent.name;
          const full = path.join(fullDir, ent.name);
          if (ent.isDirectory()) {
            if (rel === "assets" || rel === "assets/chunks" || rel === "fonts") {
              scan(rel);
            }
          } else if (ent.isFile() && rel !== "manifest.json" && rel !== "synced.json") {
            const buf = fs.readFileSync(full);
            const sha256 = createHash("sha256").update(buf).digest("hex");
            files[rel] = { sha256, size: buf.length };
          }
        }
      };
      scan("");
      const sortedKeys = Object.keys(files).sort();
      const combined = createHash("sha256");
      const ordered: Record<string, { sha256: string; size: number }> = {};
      for (const rel of sortedKeys) {
        combined.update(`${rel}:${files[rel].sha256}\n`);
        ordered[rel] = files[rel];
      }
      const manifest = {
        ok: true,
        version: pkg.version ?? "0.1.2",
        built_at: Math.floor(Date.now() / 1000),
        hash: combined.digest("hex"),
        files: ordered,
      };
      fs.writeFileSync(
        path.join(outDir, "manifest.json"),
        JSON.stringify(manifest, null, 2),
      );
    },
  };
}

export default defineConfig({
  plugins: [react(), motifUiManifestPlugin()],
  build: {
    cssCodeSplit: false,
    rollupOptions: {
      output: {
        entryFileNames: "assets/app.js",
        chunkFileNames: (chunk) =>
          chunk.name === "AppShell"
            ? "assets/app-shell.js"
            : "assets/chunks/[name]-[hash].js",
        assetFileNames: (info) => {
          const name = info.names?.[0] ?? info.name ?? "";
          if (name.endsWith(".css")) return "assets/app.css";
          if (name.endsWith(".mjs")) return "assets/[name]-[hash].js";
          return "assets/[name]-[hash][extname]";
        },
      },
    },
  },
  server: {
    host: "0.0.0.0",
    port: 5173,
    strictPort: true,
    allowedHosts: true,
    proxy: {
      "/api": {
        target: "http://127.0.0.1:47291",
        changeOrigin: true,
      },
    },
  },
});
