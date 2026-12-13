import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import logoArtwork from "@/assets/logo.svg?raw";
import { startJingle, stopJingle } from "@/lib/jingle";
import { advanceCrank, crankPose, svgMatrix } from "@/lib/logo-motion";
import { cn } from "@/lib/utils";

type LogoInput = { pointer: number } | { key: string };

// TODO: decide what becomes of this animated logo and its jingle. No screen
// renders it: either give it a place in the app, or delete this component with
// `lib/jingle.ts`, `lib/logo-motion.ts` and their tests.
/** Holding the mark drives the crank; releasing it lets the shaft coast. */
export function AppLogo({ className }: { className?: string }) {
  const { t } = useTranslation();
  const id = useId();
  const artwork = useMemo(
    () => ({
      __html: logoArtwork
        .replaceAll("fadogen-", `fadogen-${id.replaceAll(":", "")}-`)
        .replace("<svg ", '<svg aria-hidden="true" focusable="false" ')
        .replace('width="1254" height="1254"', 'width="100%" height="100%"'),
    }),
    [id],
  );
  const mark = useRef<HTMLSpanElement>(null);
  const [cranking, setCranking] = useState(false);
  const held = useRef(false);
  const input = useRef<LogoInput | null>(null);
  const motion = useRef({ angle: 0, velocity: 0 });

  const start = useCallback(() => {
    if (held.current) return;
    held.current = true;
    startJingle();
    setCranking(true);
  }, []);

  const release = useCallback(() => {
    if (!held.current) return;
    held.current = false;
    input.current = null;
    stopJingle();
    setCranking(false);
  }, []);

  // A window that loses focus never delivers the pointer release, and the mark
  // going away must not leave the jingle running.
  useEffect(() => {
    const hide = () => {
      if (document.hidden) release();
    };
    window.addEventListener("blur", release);
    document.addEventListener("visibilitychange", hide);
    return () => {
      window.removeEventListener("blur", release);
      document.removeEventListener("visibilitychange", hide);
      stopJingle();
    };
  }, [release]);

  useEffect(() => {
    const arm = mark.current?.querySelector<SVGGElement>("[data-logo-arm]");
    const grip = mark.current?.querySelector<SVGGElement>("[data-logo-grip]");
    if (!arm || !grip) return;
    const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
    let frame = 0;
    let previous: number | undefined;

    const tick = (time: number) => {
      if (document.hidden || reducedMotion.matches) {
        motion.current.velocity = 0;
        return;
      }
      if (previous !== undefined) {
        // A suspended window must not jump ahead on its next visible frame.
        motion.current = advanceCrank(
          motion.current,
          held.current,
          Math.min((time - previous) / 1000, 0.05),
        );
      }
      previous = time;
      const pose = crankPose(motion.current.angle);
      arm.setAttribute("transform", svgMatrix(pose.arm));
      grip.setAttribute("transform", svgMatrix(pose.grip));
      if (held.current || motion.current.velocity > 0) frame = requestAnimationFrame(tick);
    };

    const restart = () => {
      cancelAnimationFrame(frame);
      previous = undefined;
      if (document.hidden || reducedMotion.matches) motion.current.velocity = 0;
      else if (held.current || motion.current.velocity > 0) frame = requestAnimationFrame(tick);
    };
    reducedMotion.addEventListener("change", restart);
    document.addEventListener("visibilitychange", restart);
    restart();
    return () => {
      cancelAnimationFrame(frame);
      reducedMotion.removeEventListener("change", restart);
      document.removeEventListener("visibilitychange", restart);
    };
  }, [cranking]);

  return (
    <button
      type="button"
      aria-label={t("Hold to play the jingle")}
      aria-pressed={cranking}
      onPointerDown={(event) => {
        if (!event.isPrimary || event.button !== 0 || held.current) return;
        input.current = { pointer: event.pointerId };
        event.currentTarget.setPointerCapture(event.pointerId);
        start();
      }}
      onPointerUp={(event) => {
        if (
          input.current &&
          "pointer" in input.current &&
          input.current.pointer === event.pointerId
        )
          release();
      }}
      onPointerCancel={release}
      onLostPointerCapture={release}
      onKeyDown={(event) => {
        if (event.key !== " " && event.key !== "Enter") return;
        event.preventDefault();
        if (held.current || event.repeat) return;
        input.current = { key: event.key };
        start();
      }}
      onKeyUp={(event) => {
        if (input.current && "key" in input.current && input.current.key === event.key) release();
      }}
      onBlur={release}
      className={cn(
        "w-fit touch-none rounded-lg p-1 outline-none select-none",
        "hover:bg-sidebar-accent focus-visible:ring-sidebar-ring focus-visible:ring-2",
        className,
      )}
    >
      {/* The markup is the bundled, authored SVG; it contains no user content. */}
      <span
        ref={mark}
        className="pointer-events-none block size-7"
        dangerouslySetInnerHTML={artwork}
      />
    </button>
  );
}
