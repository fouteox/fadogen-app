import path from "path";
import { defineConfig } from "vite-plus";
import { tanstackRouter } from "@tanstack/router-plugin/vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

const host = process.env.TAURI_DEV_HOST;

// https://vitejs.dev/config/
// Plain object rather than `defineConfig(async () => ({...}))`: nothing here
// awaits, and the callback form widens the literals of the `lint` block to
// `string`, which makes `lint.overrides` incompatible with UserConfig and the
// whole call fail to type (TS2769). The object form keeps the contextual type.
export default defineConfig({
  // Linter & formatter config live here: Vite+ wraps oxlint/oxfmt and does not
  // read standalone .oxlintrc.json / .oxfmtrc.json (voidzero-dev/vite-plus#1031).
  lint: {
    rules: {
      "no-unused-vars": "error",
    },
    overrides: [
      {
        files: ["src/bindings.ts"],
        rules: {
          "no-unused-vars": "off",
        },
      },
    ],
  },
  fmt: {
    // Skip machine-generated files (formatting them only churns diffs).
    ignorePatterns: [
      "src/bindings.ts",
      "src/routeTree.gen.ts",
      "src/i18n/i18next.d.ts",
      "src/i18n/resources.d.ts",
      // Golden outputs, compared byte for byte.
      "scripts/tests/golden/**",
      "src-tauri/src/domain/servers/deployment/testdata/**",
    ],
  },
  plugins: [tanstackRouter({ target: "react", autoCodeSplitting: true }), react(), tailwindcss()],
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },

  build: {
    chunkSizeWarningLimit: 1000,
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent vite from obscuring rust errors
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
      // 3. tell vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
});
