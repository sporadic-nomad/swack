import { sveltekit } from "@sveltejs/kit/vite";
import { defineConfig } from "vitest/config";

// @ts-expect-error Vite config executes in Node but this app does not ship Node typings.
const host = process.env.TAURI_DEV_HOST;

// Vite configuration serves the Tauri frontend and the focused jsdom suite.
export default defineConfig(({ mode }) => ({
  plugins: [sveltekit()],
  clearScreen: false,
  // Vitest otherwise resolves Svelte's server entry despite jsdom. Restrict
  // this browser condition to tests so normal Vite client resolution remains
  // the framework default for development and production builds.
  ...(mode === "test" ? { resolve: { conditions: ["browser"] } } : {}),
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"]
    }
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    include: ["src/**/*.test.ts"]
  }
}));
