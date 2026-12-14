import { resolve } from "node:path";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The Rust server owns /api and /ws; in dev, Vite proxies to it.
const target = process.env.GRIDIRON_API ?? "http://127.0.0.1:7878";

// Two front doors:
//   /       the landing page, static HTML built with the taste kit (public/index.html,
//           its kit in public/assets), copied to dist as-is
//   /app/   the trading app (app/index.html, React)
export default defineConfig({
  plugins: [react()],
  server: {
    port: 5173,
    proxy: {
      "/api": target,
      "/img": target,
      "/ws": { target: target.replace(/^http/, "ws"), ws: true },
    },
  },
  build: {
    outDir: "dist",
    // the kit lives in /assets; the app's bundle gets its own folder
    assetsDir: "app-assets",
    chunkSizeWarningLimit: 900,
    rollupOptions: {
      input: { app: resolve(__dirname, "app/index.html") },
    },
  },
});
