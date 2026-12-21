import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import welcome from "@/assets/welcome.svg?raw";

const SEEN = "fadogen-welcome-seen";
// Only the bundled artwork is inserted. Its final crank turn signals completion.
const artwork = { __html: welcome };

type Phase = "waiting" | "playing" | "done";

function initialPhase(): Phase {
  try {
    return localStorage.getItem(SEEN) === null ? "waiting" : "done";
  } catch {
    return "done";
  }
}

export function StartupScreen({ onFinish }: { onFinish: () => void }) {
  const { t } = useTranslation();
  const [phase, setPhase] = useState(initialPhase);

  useEffect(() => {
    if (phase === "done") {
      onFinish();
      return;
    }

    const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
    const finish = () => setPhase("done");
    if (phase === "playing") {
      if (motion.matches) {
        finish();
        return;
      }
      // A webview that suppresses animation events must still reach setup.
      const timeout = window.setTimeout(finish, 3500);
      motion.addEventListener("change", finish);
      return () => {
        window.clearTimeout(timeout);
        motion.removeEventListener("change", finish);
      };
    }

    const start = () => {
      if (document.hidden) return;
      try {
        localStorage.setItem(SEEN, "1");
      } catch {
        finish();
        return;
      }
      setPhase(motion.matches ? "done" : "playing");
    };
    if (document.hidden) document.addEventListener("visibilitychange", start);
    else start();
    return () => document.removeEventListener("visibilitychange", start);
  }, [phase, onFinish]);

  return (
    <div role="status" aria-label={t("Loading...")} className="grid h-screen place-items-center">
      {phase !== "waiting" && (
        <div
          aria-hidden="true"
          data-playing={phase === "playing"}
          className="h-[min(20rem,50vh)] w-full max-w-[90vw] select-none data-[playing=false]:[&_*]:animate-none!"
          onAnimationEnd={(event) => {
            if (event.animationName === "fd-turn") setPhase("done");
          }}
          dangerouslySetInnerHTML={artwork}
        />
      )}
    </div>
  );
}
