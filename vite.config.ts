import { defineConfig } from "vite";

export default defineConfig({
  // Keeps Rust errors visible in the terminal.
  clearScreen: false,
  server: {
    // Must match devUrl in src-tauri/tauri.conf.json.
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
});
