import { useEffect, useState } from "react";

// Keep both images compatible with the app's self-only image policy.
import logo from "@/assets/logo.svg?no-inline";
import welcome from "@/assets/welcome.svg?no-inline";

const SEEN = "fadogen-welcome-seen";

function firstVisit() {
  try {
    return localStorage.getItem(SEEN) === null;
  } catch {
    return false;
  }
}

export function WelcomeLogo() {
  const [unseen] = useState(firstVisit);
  const [source, setSource] = useState<string>();

  useEffect(() => {
    const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
    const stop = () => setSource(logo);
    const show = () => {
      if (document.hidden) return;
      document.removeEventListener("visibilitychange", show);
      if (unseen) {
        try {
          localStorage.setItem(SEEN, "1");
        } catch {
          // A full or disabled store must never interrupt onboarding.
          stop();
          return;
        }
      }
      setSource(unseen && !motion.matches ? welcome : logo);
    };

    // A window launched minimized has not shown the welcome screen yet.
    if (document.hidden) document.addEventListener("visibilitychange", show);
    else show();
    motion.addEventListener("change", stop);
    return () => {
      document.removeEventListener("visibilitychange", show);
      motion.removeEventListener("change", stop);
    };
  }, [unseen]);

  return (
    <div
      aria-hidden="true"
      className="pointer-events-none mx-auto flex h-[min(10rem,27vh)] w-full justify-center dark:bg-[radial-gradient(ellipse_closest-side,#54707e,transparent)]"
    >
      {source && (
        <img
          alt=""
          src={source}
          draggable={false}
          className="h-full w-full object-contain"
          onError={() => setSource(logo)}
        />
      )}
    </div>
  );
}
