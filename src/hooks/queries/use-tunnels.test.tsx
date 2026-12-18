import { afterEach, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { TunnelState } from "@/bindings";
import { tunnelKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { useStopTunnel, useTunnelState } from "./use-tunnels";

afterEach(() => clearMocks());

function Tunnel() {
  const state = useTunnelState("local");
  const stop = useStopTunnel();
  return <button onClick={() => stop.mutate("local")}>{state.status}</button>;
}

const active: TunnelState = { status: "running", url: "https://preview.example" };

async function beginStop() {
  const client = testQueryClient();
  const stopped = Promise.withResolvers<null>();
  mockIPC((cmd) => (cmd === "stop_quick_tunnel" ? stopped.promise : null));
  client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
    local: active,
    other: active,
  });
  await renderWithProviders(<Tunnel />, { client });
  fireEvent.click(screen.getByText("running"));
  await screen.findByText("stopping");
  return {
    client,
    finish: async () => {
      stopped.resolve(null);
      await waitFor(() => expect(client.isMutating()).toBe(0));
    },
  };
}

test("a tunnel already gone emits no event and a successful stop clears the pending state", async () => {
  const { client, finish } = await beginStop();
  await finish();
  expect(client.getQueryData(tunnelKeys.statuses())).toEqual({
    local: { status: "idle" },
    other: active,
  });
  await screen.findByText("idle");
});

const events: TunnelState[] = [
  { status: "running", url: "https://another.example" },
  { status: "failed", error: "Tunnel exited" },
  { status: "starting" },
  { status: "idle" },
];

for (const event of events) {
  test(`a late stop response preserves a newer ${event.status} event`, async () => {
    const { client, finish } = await beginStop();
    await act(async () => {
      client.setQueryData(tunnelKeys.statuses(), { local: event, other: active });
    });
    await screen.findByText(event.status);
    await finish();
    expect(client.getQueryData(tunnelKeys.statuses())).toEqual({ local: event, other: active });
  });
}

test("a late stop response cannot finish a later stop of a replacement tunnel", async () => {
  const { client, finish } = await beginStop();
  await act(async () => {
    client.setQueryData(tunnelKeys.statuses(), { local: active, other: active });
    client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
      local: { status: "stopping" },
      other: active,
    });
  });
  await finish();
  expect(client.getQueryData(tunnelKeys.statuses())).toEqual({
    local: { status: "stopping" },
    other: active,
  });
});
