import React from "react";
import ReactDOM from "react-dom/client";
import { RouterProvider, createRouter } from "@tanstack/react-router";
import { attachConsole } from "@tauri-apps/plugin-log";
import { Toaster } from "sonner";
import { StoreInitializer } from "./components/store-initializer";
import { routeTree } from "./routeTree.gen";
import "./i18n";
import "./index.css";

// Attach console to Rust logging system
attachConsole();

const router = createRouter({ routeTree });

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <StoreInitializer>
      <RouterProvider router={router} />
      <Toaster position="bottom-right" />
    </StoreInitializer>
  </React.StrictMode>,
);
