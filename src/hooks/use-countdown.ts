import { useEffect, useState } from "react";

interface CountdownResult {
  remaining: number;
  formatted: string;
  isExpired: boolean;
}

function secondsUntil(deadline: number | null): number {
  if (deadline === null) return 0;
  return Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
}

function formatSeconds(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  const secs = seconds % 60;
  return `${minutes}:${secs.toString().padStart(2, "0")}`;
}

export function useCountdown(deadline: number | null): CountdownResult {
  const [remaining, setRemaining] = useState(() => secondsUntil(deadline));
  const [prevDeadline, setPrevDeadline] = useState(deadline);

  if (deadline !== prevDeadline) {
    setPrevDeadline(deadline);
    setRemaining(secondsUntil(deadline));
  }

  useEffect(() => {
    if (deadline === null) return;

    const update = () => secondsUntil(deadline);

    const initial = update();
    setRemaining(initial);
    if (initial === 0) return;

    const interval = setInterval(() => {
      const value = update();
      setRemaining(value);
      if (value === 0) clearInterval(interval);
    }, 1000);

    return () => clearInterval(interval);
  }, [deadline]);

  const isExpired = deadline !== null && remaining === 0;

  return { remaining, formatted: formatSeconds(remaining), isExpired };
}
