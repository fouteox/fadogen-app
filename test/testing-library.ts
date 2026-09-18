import { afterEach } from "bun:test";
import { cleanup } from "@testing-library/react";

// React only batches and flushes inside `act` when it is told it runs under
// a test: without this, an update reaching the tree from outside an event
// handler, a query cache write or a resolved promise, warns and lands after
// the assertion that was waiting for it.
declare global {
  // eslint-disable-next-line no-var
  var IS_REACT_ACT_ENVIRONMENT: boolean;
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

// Every rendered tree is unmounted between tests: Testing Library renders
// into one shared document, and a tree left mounted would answer the next
// test's queries.
afterEach(() => {
  cleanup();
});
