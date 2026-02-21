import { useEffect } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useDownloadProgressStore } from "@/stores/download-progress";
import type { DownloadProgress, ComposerDownloadProgress, BunDownloadProgress } from "@/types";

export function useDownloadProgressListeners(): void {
  useEffect(() => {
    const unlisteners: Promise<UnlistenFn>[] = [];

    unlisteners.push(
      listen<DownloadProgress>("php-download-progress", (e) => {
        useDownloadProgressStore.setState({ phpDownloadProgress: e.payload });
      }),
    );
    unlisteners.push(
      listen("php-download-complete", () => {
        useDownloadProgressStore.setState({ phpOperating: false, phpDownloadProgress: null });
      }),
    );

    unlisteners.push(
      listen<ComposerDownloadProgress>("composer-download-progress", (e) => {
        useDownloadProgressStore.setState({ composerDownloadProgress: e.payload });
      }),
    );
    unlisteners.push(
      listen("composer-download-complete", () => {
        useDownloadProgressStore.setState({ phpOperating: false, composerDownloadProgress: null });
      }),
    );

    unlisteners.push(
      listen<DownloadProgress>("node-download-progress", (e) => {
        useDownloadProgressStore.setState({ nodeDownloadProgress: e.payload });
      }),
    );
    unlisteners.push(
      listen("node-download-complete", () => {
        useDownloadProgressStore.setState({ jsOperating: false, nodeDownloadProgress: null });
      }),
    );

    unlisteners.push(
      listen<BunDownloadProgress>("bun-download-progress", (e) => {
        useDownloadProgressStore.setState({ bunDownloadProgress: e.payload });
      }),
    );
    unlisteners.push(
      listen("bun-download-complete", () => {
        useDownloadProgressStore.setState({ jsOperating: false, bunDownloadProgress: null });
      }),
    );

    return () => {
      for (const p of unlisteners) {
        void p.then((unlisten) => unlisten());
      }
    };
  }, []);
}
