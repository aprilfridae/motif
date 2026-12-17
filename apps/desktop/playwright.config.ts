import { defineConfig } from "@playwright/test";
export default defineConfig({
  testDir: "tests",
  use: {
    baseURL: "http://127.0.0.1:5273",
    viewport: { width: 1440, height: 920 },
  },
  webServer: {
    command: "npm run dev -- --port 5273 --strictPort",
    url: "http://127.0.0.1:5273",
    env: { VITE_API_BASE: "" },
  },
});
