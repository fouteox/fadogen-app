import { useState, useEffect } from "react";

export function useCountdown(seconds: number, active: boolean) {
  const [remaining, setRemaining] = useState(seconds);

  useEffect(() => {
    setRemaining(seconds);

    if (!active) return;

    const interval = setInterval(() => {
      setRemaining((prev) => {
        if (prev <= 1) {
          clearInterval(interval);
          return 0;
        }
        return prev - 1;
      });
    }, 1000);

    return () => clearInterval(interval);
  }, [active, seconds]);

  const minutes = Math.floor(remaining / 60);
  const secs = remaining % 60;
  const formatted = `${minutes}:${secs.toString().padStart(2, "0")}`;

  return { remaining, formatted, isExpired: active && remaining === 0 };
}
