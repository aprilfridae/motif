import { createRoot } from "react-dom/client";
import "@fontsource-variable/inter";
import "./fridae/fridae.css";
import "./style.css";

const root = createRoot(document.getElementById("root")!);

async function mount(url?: string): Promise<boolean> {
  try {
    const mod = url
      ? await import(/* @vite-ignore */ url)
      : await import("./AppShell");
    if (typeof mod?.Root === "function") {
      const NextRoot = mod.Root;
      root.render(<NextRoot />);
      return true;
    }
  } catch {
    return false;
  }
  return false;
}

void mount();

declare global {
  interface Window {
    __MOTIF_HOT_SWAP__?: (hash: string) => Promise<boolean>;
  }
}

window.__MOTIF_HOT_SWAP__ = (hash: string) =>
  mount(`/assets/app-shell.js?v=${encodeURIComponent(hash)}`);
