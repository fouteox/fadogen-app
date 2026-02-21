import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider, createRouter } from "@tanstack/react-router";
import { warn, debug, trace, info, error } from "@tauri-apps/plugin-log";
import { Toaster } from "sonner";
import { queryClient } from "./lib/query-client";
import { StoreInitializer } from "./components/store-initializer";
import { routeTree } from "./routeTree.gen";
import "./i18n";
import "./index.css";

function forwardConsole(
  fnName: "log" | "debug" | "info" | "warn" | "error",
  logger: (message: string) => Promise<void>,
) {
  console[fnName] = (message: unknown) => {
    logger(typeof message === "string" ? message : JSON.stringify(message));
  };
}

forwardConsole("log", trace);
forwardConsole("debug", debug);
forwardConsole("info", info);
forwardConsole("warn", warn);
forwardConsole("error", error);

const router = createRouter({
  routeTree,
  defaultPreload: "intent",
  context: { queryClient },
});

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <StoreInitializer>
        <RouterProvider router={router} />
        <Toaster position="bottom-right" />
      </StoreInitializer>
    </QueryClientProvider>
  </React.StrictMode>,
);
