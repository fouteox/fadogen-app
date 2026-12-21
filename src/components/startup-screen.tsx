import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import welcome from "@/assets/welcome.svg?raw";

const PLAYED = "fadogen-startup-played";
// Only the bundled artwork is inserted. Its final crank turn signals completion.
const artwork = { __html: welcome };

type Phase = "waiting" | "playing" | "done";

function initialPhase(): Phase {
  try {
    return localStorage.getItem(PLAYED) === "1" ? "done" : "waiting";
  } catch {
    return "done";
  }
}

interface StartupScreenProps {
  onFinish: () => void;
  preview?: boolean;
}

export function StartupScreen({ onFinish, preview = false }: StartupScreenProps) {
  const { t } = useTranslation();
  const [phase, setPhase] = useState<Phase>(() => (preview ? "waiting" : initialPhase()));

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
            if (event.animationName !== "fd-turn" || phase !== "playing") return;
            // A reload during startup must not count as a completed playback.
            if (!preview && !document.hidden) {
              try {
                localStorage.setItem(PLAYED, "1");
              } catch {
                // Storage may be full. Setup can still proceed.
              }
            }
            setPhase("done");
          }}
          dangerouslySetInnerHTML={artwork}
        />
      )}
    </div>
  );
}
