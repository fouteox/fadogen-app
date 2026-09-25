import type { QueryClient, QueryKey } from "@tanstack/react-query";

/**
 * Invalidates `queryKey` for a backend event, so that every matching query
 * sees at least one read that started after the event.
 *
 * `invalidateQueries` alone lets a read already in flight absorb the event:
 * a query without data hands back the promise in flight instead of reading
 * again, and a query without observers is not refetched at all, while the
 * success of the old read clears its invalidated mark. Once such a read
 * settles, the query is invalidated again: an observed query reads anew, and
 * an unobserved one keeps its mark, so the page that mounts on it reads.
 * With no read in flight, this is exactly `invalidateQueries`.
 */
export function invalidateAfterEvent(client: QueryClient, queryKey: QueryKey): void {
  const inFlight = client
    .getQueryCache()
    .findAll({ queryKey })
    .filter((query) => query.state.fetchStatus !== "idle")
    .map((query) => ({ query, promise: query.promise }));

  void client.invalidateQueries({ queryKey });

  for (const { query, promise } of inFlight) {
    // A new read replaced the one in flight: it started after the event.
    if (promise === undefined || query.promise !== promise) continue;
    // `Query.fetch` awaited this promise before the event, so its success or
    // error lands in the state before this runs.
    const settle = () => {
      // Another read took over meanwhile, it started after the event too.
      if (query.state.fetchStatus !== "idle") return;
      void client.invalidateQueries(
        { queryKey: query.queryKey, exact: true },
        { cancelRefetch: false },
      );
    };
    promise.then(settle, settle);
  }
}
