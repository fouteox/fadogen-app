import path from "path";
import { defineConfig } from "vite-plus";
import type { PluginOption } from "vite";
import { tanstackRouter } from "@tanstack/router-plugin/vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { FRONTEND_NOTICE } from "./scripts/bundled-licenses";

const host = process.env.TAURI_DEV_HOST;

const MOCK_IPC = {
  name: "@tauri-apps/api/mocks",
  importNames: ["mockIPC"],
  message: "Use `mockCommands` from `@/bindings`, which types every command.",
};
const MOCK_COMMANDS = {
  // Through the alias or a relative path.
  regex: "/bindings$",
  importNames: ["mockCommands"],
  allowTypeImports: true,
  message: "The backend mock is for tests only.",
};

// Typed up front: inferred inline, the three plugin return types make the
// comparison with UserConfig exceed the checker's depth limit (TS2321).
const plugins: PluginOption[] = [
  tanstackRouter({ target: "react", autoCodeSplitting: true }),
  react(),
  tailwindcss(),
];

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
      // The generated bindings carry a mock of the backend next to the commands.
      // Only the tests may reach it, so that no build ever ships it.
      "no-restricted-imports": ["error", { paths: [MOCK_IPC], patterns: [MOCK_COMMANDS] }],
    },
    overrides: [
      {
        files: ["src/**/*.test.ts", "src/**/*.test.tsx"],
        rules: { "no-restricted-imports": ["error", { paths: [MOCK_IPC] }] },
      },
      {
        files: ["src/bindings.ts"],
        rules: {
          "no-unused-vars": "off",
          "no-restricted-imports": "off",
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
      // A Markdown template that oxfmt reads as Handlebars HTML and reflows.
      "src-tauri/about.hbs",
      // Golden outputs, compared byte for byte.
      "scripts/tests/golden/**",
      "src-tauri/src/domain/servers/deployment/testdata/**",
      "src/assets/*.icon/icon.json",
    ],
  },
  plugins,
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },

  build: {
    chunkSizeWarningLimit: 1000,
    // The name, version, license and license text of every npm package that
    // ends up in the bundle, written next to the assets and copied into the
    // installers by scripts/stage-frontend-license.ts.
    license: { fileName: FRONTEND_NOTICE },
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
