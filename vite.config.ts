/// <reference types="vitest/config" />
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import path from "node:path";
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [react()],

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
  resolve: {
    alias: {
      "@": path.resolve(import.meta.dirname, "src"),
      "@components": path.resolve(import.meta.dirname, "src/components"),
      "@context": path.resolve(import.meta.dirname, "src/context"),
      "@pages": path.resolve(import.meta.dirname, "src/pages"),
      "@services": path.resolve(import.meta.dirname, "src/services"),
      "@types": path.resolve(import.meta.dirname, "src/types"),
      "@utils": path.resolve(import.meta.dirname, "src/utils"),
      "@hooks": path.resolve(import.meta.dirname, "src/hooks"),
      "@assets": path.resolve(import.meta.dirname, "src/assets"),
    },
  },

  test: {
    // Components render into a DOM; the pure-logic tests don't mind having one.
    environment: "jsdom",
    setupFiles: ["src/test/setup.ts"],
  },
}));
