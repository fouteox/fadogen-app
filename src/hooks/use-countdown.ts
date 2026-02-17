import { useState, useEffect } from "react";

interface CountdownResult {
  remaining: number;
  formatted: string;
  isExpired: boolean;
}

export function useCountdown(deadline: number | null): CountdownResult {
  const [remaining, setRemaining] = useState(0);

  useEffect(() => {
    if (deadline == null) {
      setRemaining(0);
      return;
    }

    function tick(): number {
      const diff = Math.max(0, Math.ceil((deadline! - Date.now()) / 1000));
      setRemaining(diff);
      return diff;
    }

    if (tick() === 0) return;

    const interval = setInterval(() => {
      if (tick() === 0) clearInterval(interval);
    }, 1000);

    return () => clearInterval(interval);
  }, [deadline]);

  const minutes = Math.floor(remaining / 60);
  const secs = remaining % 60;
  const formatted = `${minutes}:${secs.toString().padStart(2, "0")}`;
  const isExpired = deadline != null && remaining === 0;

  return { remaining, formatted, isExpired };
}
