import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

/** Both ports are fixed: `tauri.conf.json` and `src-tauri/src/lib.rs` name them. */
const UI_PORT = 5173;
const APP_PORT = process.env.PULLBOX_PORT ?? "5174";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { tsconfigPaths: true },
  // So a Rust error printed by `tauri dev` stays on screen.
  clearScreen: false,
  // Read off this machine's own disk, so one file is not worth splitting.
  build: { chunkSizeWarningLimit: 1024 },
  server: {
    port: UI_PORT,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
    proxy: {
      // The app only answers to its own address, so the proxy has to call it
      // by that name rather than pass on the one the window used.
      "/api": { target: `http://127.0.0.1:${APP_PORT}`, changeOrigin: true },
    },
  },
});
