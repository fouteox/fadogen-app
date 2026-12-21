import { useLayoutEffect, useRef, type MouseEvent } from "react";
import { useRouter } from "@tanstack/react-router";

interface Position {
  entry?: string;
  id: string;
  index: number;
  target: string;
  offset: number;
}

// Keep one return point per router, scoped to the history entry the reader left.
const positions = new WeakMap<object, Position>();

export function useProjectBack(id: string) {
  const router = useRouter();
  return () => {
    const { history } = router;
    if (history.canGoBack()) return history.back();
    positions.set(history, { id, target: "development", offset: 0, index: 0 });
    void router.navigate({ to: "/projects", replace: true });
  };
}

export function useProjectReturn(available: boolean) {
  const { history } = useRouter();
  const restored = useRef(false);
  const list = useRef<HTMLUListElement>(null);
  function remember(event: MouseEvent<HTMLUListElement>) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey)
      return;
    const link =
      event.target instanceof Element
        ? event.target.closest<HTMLAnchorElement>("a[data-target]")
        : null;
    const row = link?.closest("li");
    const viewport = list.current?.parentElement;
    if (!row?.dataset.project || !link?.dataset.target || !viewport) return;
    positions.set(history, {
      entry: history.location.state.__TSR_key,
      id: row.dataset.project,
      index: Array.from(event.currentTarget.children).indexOf(row),
      target: link.dataset.target,
      offset: row.getBoundingClientRect().top - viewport.getBoundingClientRect().top,
    });
  }
  useLayoutEffect(() => {
    // A cached list can mount before its background refresh has settled.
    // Later unrelated invalidations must not take focus back from the reader.
    if (!available || restored.current) return;
    restored.current = true;
    const saved = positions.get(history);
    const viewport = list.current?.parentElement;
    if (!saved || !viewport || !list.current) return;
    // Forward can revisit the detail without another click on the list.
    if (saved.entry !== undefined && saved.entry !== history.location.state.__TSR_key) return;
    if (saved.entry === undefined) positions.delete(history);
    if (document.activeElement && document.activeElement !== document.body) return;
    const rows = Array.from(list.current.querySelectorAll<HTMLLIElement>("li[data-project]"));
    const row =
      rows.find((item) => item.dataset.project === saved.id) ??
      rows[Math.min(saved.index, rows.length - 1)];
    if (!row) return;
    const links = Array.from(row.querySelectorAll<HTMLAnchorElement>("a[data-target]"));
    const link = links.find((item) => item.dataset.target === saved.target) ?? links[0];
    viewport.scrollTop +=
      row.getBoundingClientRect().top - viewport.getBoundingClientRect().top - saved.offset;
    link?.focus({ preventScroll: true });
    link?.scrollIntoView?.({ block: "nearest" });
  }, [available, history]);
  return { ref: list, onClickCapture: remember };
}
