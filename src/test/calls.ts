import type { MockCall, MockCommandHandlers } from "@/bindings";

/** The arguments of each call `mockCommands` recorded for one command, oldest first. */
export const sent = (calls: readonly MockCall[], command: keyof MockCommandHandlers) =>
  calls.filter((call) => call.command === command).map(({ args }) => args);
