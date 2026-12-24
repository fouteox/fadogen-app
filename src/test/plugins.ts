import type { BundleType } from "@tauri-apps/api/app";
import type { DownloadEvent } from "@tauri-apps/plugin-updater";

/** The plugin commands the app invokes, with the arguments and answer of each. */
type PluginHandlers = {
  "plugin:app|bundle_type": () => BundleType | null;
  "plugin:autostart|enable": () => void;
  "plugin:autostart|is_enabled": () => boolean;
  "plugin:event|emit": (args: { event: string; payload: unknown }) => void;
  "plugin:menu|new": (args: { kind: string; options: unknown }) => [number, string];
  "plugin:log|log": (args: { level: number; message: string }) => void;
  "plugin:opener|open_url": (args: { url: string }) => void;
  "plugin:opener|reveal_item_in_dir": (args: { paths: string[] }) => void;
  "plugin:process|restart": () => void;
  "plugin:resources|close": (args: { rid: number }) => void;
  "plugin:tray|get_by_id": (args: { id: string }) => number | null;
  "plugin:tray|set_menu": (args: { rid: number; menu: [number, string] }) => void;
  "plugin:tray|set_visible": (args: { rid: number; visible: boolean }) => void;
  "plugin:updater|check": () => UpdateMetadata | null;
  "plugin:updater|download": (args: { onEvent: DownloadChannel }) => number;
  "plugin:updater|install": () => void;
  "plugin:window|show": () => void;
};

type UpdateMetadata = {
  rid: number;
  version: string;
  currentVersion: string;
  rawJson: Record<string, unknown>;
};

/** An update the server offers over the running version. */
export const RELEASE: UpdateMetadata = {
  rid: 7,
  version: "2.0.0",
  currentVersion: "1.0.0",
  rawJson: {},
};

export type DownloadChannel = { onmessage: (event: DownloadEvent) => void };

type Handlers = {
  [K in keyof PluginHandlers]?: (
    ...args: Parameters<PluginHandlers[K]>
  ) => ReturnType<PluginHandlers[K]> | Promise<ReturnType<PluginHandlers[K]>>;
};

type Invoke = (cmd: string, args?: unknown, options?: unknown) => Promise<unknown>;

/**
 * Answers plugin commands on top of `mockCommands`, which must run first and
 * knows only the commands of this app. One without a handler falls through to
 * it and is refused like any other unknown command. `clearMocks` removes both.
 */
export function mockPlugins(handlers: Handlers): void {
  const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } })
    .__TAURI_INTERNALS__;
  const invokeCommand = internals.invoke;
  const byName = new Map<string, unknown>(Object.entries(handlers));
  internals.invoke = async (cmd, args, options) => {
    const handler = byName.get(cmd) as ((args: unknown) => unknown) | undefined;
    return handler ? handler(args) : invokeCommand(cmd, args, options);
  };
}
