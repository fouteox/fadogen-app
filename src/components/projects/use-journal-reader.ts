import { useEffect, useLayoutEffect, useRef, useState } from "react";

// A rolling buffer can replace the selected text even without scrolling.
export function useJournalReader(lines: string[], name?: string, paused?: string[]) {
  const region = useRef<HTMLDivElement>(null);
  const [held, hold] = useState<{ name?: string; lines: string[] }>();
  if (held && (held.name !== name || !lines.length)) hold(undefined);
  const snapshot = lines.length
    ? (paused ?? (held?.name === name ? held?.lines : undefined))
    : undefined;
  const changed =
    snapshot && (snapshot.length !== lines.length || snapshot.some((line, i) => line !== lines[i]));
  useEffect(() => {
    const el = region.current;
    if (!el || !lines.length) return;
    function selectionChanged() {
      const selection = window.getSelection();
      if (selection && !selection.isCollapsed && el?.contains(selection.anchorNode)) {
        hold((current) => current ?? { name, lines: paused ?? lines });
      } else if (!changed) {
        hold(undefined);
      }
    }
    document.addEventListener("selectionchange", selectionChanged);
    return () => document.removeEventListener("selectionchange", selectionChanged);
  }, [lines, name, changed, paused]);

  const resuming = useRef(false);
  useLayoutEffect(() => {
    if (resuming.current && region.current) {
      region.current.scrollTop = region.current.scrollHeight;
      region.current.focus({ preventScroll: true });
    }
    resuming.current = false;
  }, [held, paused]);

  function resume() {
    const el = region.current;
    if (el) {
      if (el.contains(window.getSelection()?.anchorNode ?? null))
        window.getSelection()?.removeAllRanges();
      resuming.current = true;
    }
    hold(undefined);
  }
  return { region, visible: snapshot ?? lines, resume: changed ? resume : undefined };
}
