import { useServiceOpsStore } from "@/stores/service-operations";
import { withRouter } from "@/test/router";
import { afterEach, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { toast } from "sonner";
import type { GarageStatusResponse, ReverbStatusResponse, TypesenseStatusResponse } from "@/types";
import type { ServiceCredentials } from "@/bindings";
import { datastoreKeys, modeKeys, singletonServiceKeys } from "@/lib/query-keys";
import { resetServiceOperations } from "@/test/datastore";
import { MACOS_BUILDS } from "@/test/platform";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { garagePage } from "./garage-page";
import { typesensePage } from "./typesense-page";
import { reverbPage } from "./reverb-page";

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  resetServiceOperations();
  toast.dismiss();
});
const empty: GarageStatusResponse & ReverbStatusResponse & TypesenseStatusResponse = {
  status: "not_installed",
  startupError: null,
  config: null,
  latestVersion: null,
  updateAvailable: false,
};
const button = (name: string) => screen.getByRole("button", { name });
const clickTitle = (name: string) => fireEvent.click(screen.getByTitle(name));
const closed = () => waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
function setup() {
  const client = testQueryClient();
  client.setQueryData(datastoreKeys.databases(), []);
  client.setQueryData(datastoreKeys.caches(), []);
  client.setQueryData(modeKeys.nativeBuilds(), MACOS_BUILDS);
  return client;
}
const pages = [
  ["garage", garagePage.Component, "https://garagehq.deuxfleurs.fr/"],
  ["typesense", typesensePage.Component, "https://typesense.org/"],
  ["reverb", reverbPage.Component, "https://laravel.com/docs/reverb"],
] as const;
for (const [id, Component, url] of pages) {
  test(id + " documentation opens separately and the install choice can be cancelled", async () => {
    const client = setup();
    client.setQueryData(singletonServiceKeys[id](), empty);
    mockIPC((cmd) =>
      cmd === "get_native_builds"
        ? MACOS_BUILDS
        : cmd === "validate_service_port"
          ? { status: "available" }
          : empty,
    );
    await renderWithProviders(withRouter(<Component />), { client });
    const link = screen.getByRole("link", { name: "Learn more" }) as HTMLAnchorElement;
    expect(link.target).toBe("_blank");
    expect(link.rel).toContain("noopener");
    let target = "";
    link.addEventListener(
      "click",
      (event) => {
        event.preventDefault();
        target = link.href;
      },
      { once: true },
    );
    fireEvent.click(link);
    expect(target).toBe(url);
    await act(async () => {
      clickTitle("Install");
    });
    await screen.findByRole("dialog");
    const auto = screen.getByRole("checkbox", { name: "Start automatically" });
    const start = auto.getAttribute("aria-checked");
    fireEvent.click(auto);
    expect(auto.getAttribute("aria-checked")).not.toBe(start);
    await act(async () => {
      fireEvent.click(button("Cancel"));
    });
    await closed();
  });
}
async function garage(status: "running" | "stopped") {
  const client = setup();
  const snapshot: GarageStatusResponse = {
    status,
    config: {
      version: "2.1.0",
      archiveSha256: "a".repeat(64),
      s3Port: 3900,
      autoStart: true,
      isInitialized: true,
      rpcSecret: "demo",
      installedAt: "",
    },
    startupError: null,
    latestVersion: "2.2.0",
    updateAvailable: true,
  };
  const block: ServiceCredentials = { envString: "DEMO=example", envVars: [] };
  client.setQueryData(singletonServiceKeys.garage(), snapshot);
  client.setQueryData(singletonServiceKeys.logs("garage"), []);
  client.setQueryData(singletonServiceKeys.credentials("garage"), block);
  const calls: unknown[] = [],
    commands: string[] = [];
  mockIPC((cmd, args) => {
    commands.push(cmd);
    if (cmd === "get_native_builds") return MACOS_BUILDS;
    if (cmd === "get_garage_status") return snapshot;
    if (cmd === "get_garage_logs") return [];
    if (cmd === "create_garage_bucket") {
      calls.push(args);
      if (calls.length === 1) throw new Error("bucket refused");
    }
    if (cmd === "get_garage_credentials" || cmd === "update_garage") throw new Error("offline");
    return null;
  });
  await renderWithProviders(withRouter(<garagePage.Component />), { client });
  return { calls, commands, client };
}
test("a bucket refuses blanks, retries after an error and resets when reopened", async () => {
  const { calls } = await garage("running");
  expect(screen.getByTitle("Remove").hasAttribute("disabled")).toBe(true);
  clickTitle("Create bucket");
  const name = screen.getByLabelText("Bucket name");
  fireEvent.change(name, { target: { value: "  " } });
  expect(button("Create").hasAttribute("disabled")).toBe(true);
  fireEvent.submit(name.closest("form")!);
  fireEvent.change(name, { target: { value: " demo " } });
  fireEvent.click(button("Create"));
  await screen.findByText("bucket refused");
  fireEvent.click(button("Create"));
  await closed();
  expect(calls).toEqual([{ name: "demo" }, { name: "demo" }]);
  clickTitle("Create bucket");
  expect((screen.getByLabelText("Bucket name") as HTMLInputElement).value).toBe("");
  fireEvent.click(button("Cancel"));
  await closed();
});
test("a failed refresh removes stale variables and disables copying", async () => {
  const { client } = await garage("running");
  clickTitle("Environment Variables");
  fireEvent.click(button("Copy"));
  await screen.findByText("Copied");
  expect(await navigator.clipboard.readText()).toBe("DEMO=example");
  await act(async () => {
    await client.invalidateQueries({ queryKey: singletonServiceKeys.credentials("garage") });
  });
  await screen.findByText("offline");
  expect(screen.queryByText("DEMO=example") === null).toBe(true);
  expect(button("Copy").hasAttribute("disabled")).toBe(true);
  fireEvent.click(button("Close"));
  await closed();
});
test("stopped services expose settings, removal and update controls", async () => {
  const { commands } = await garage("stopped");
  for (const name of ["Configuration", "Remove"]) {
    clickTitle(name);
    await screen.findByRole("dialog");
    await act(async () => {
      fireEvent.click(button("Cancel"));
    });
    await closed();
  }
  expect(commands.includes("remove_garage")).toBe(false);
  clickTitle("Check for updates");
  await waitFor(() => expect(commands.includes("check_garage_update")).toBe(true));
  await waitFor(() => expect(screen.getByTitle("Update").hasAttribute("disabled")).toBe(false));
  clickTitle("Update");
  await screen.findByText("offline");
  expect(commands.includes("update_garage")).toBe(true);
  fireEvent.click(button("Close"));
  await waitFor(() => expect(screen.queryByText("offline") === null).toBe(true));
});

test("Garage status, logs and progress respond to events and startup", async () => {
  const { commands, client } = await garage("stopped");
  const store = useServiceOpsStore.getState();
  await act(async () => {
    store.setDownloadProgress("garage", {
      version: "2.2.0",
      bytesDownloaded: 5,
      totalBytes: 10,
      percentage: 50,
    });
    client.setQueryData(singletonServiceKeys.logs("garage"), ["test log"]);
  });
  await screen.findByText("test log");
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("50");
  await act(async () => {
    store.clearDownloadProgress("garage");
  });
  fireEvent.click(button("Clear logs"));
  await waitFor(() => expect(commands.includes("clear_garage_logs")).toBe(true));
  fireEvent.click(button("Start"));
  await waitFor(() => expect(commands.includes("start_garage")).toBe(true));
});
