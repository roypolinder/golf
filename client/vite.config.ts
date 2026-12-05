import { defineConfig } from "vite";

// Dev: `npm run dev` (port 5173) proxies the API and the game socket to the Rust server on 3200.
// Build: writes straight into server/public, which Laravel serves.
export default defineConfig({
  build: { outDir: "../server/public", emptyOutDir: true, target: "es2022", chunkSizeWarningLimit: 900 },
  server: {
    proxy: {
      "/api": "http://127.0.0.1:3200",
      "/ws": { target: "ws://127.0.0.1:3200", ws: true },
    },
  },
});
