import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";

export function useTauriEvent<T>(eventName: string, handler: (payload: T) => void) {
  const handlerRef = useRef(handler);
  handlerRef.current = handler;

  useEffect(() => {
    const unlisten = listen<T>(eventName, (event) => handlerRef.current(event.payload));
    return () => {
      unlisten.then((fn) => fn()).catch(() => {});
    };
  }, [eventName]);
}
