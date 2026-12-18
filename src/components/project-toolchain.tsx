import { useId, useRef, type ReactNode } from "react";
import { Link } from "@tanstack/react-router";
import { ChevronRight, CircleCheck, TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { getErrorMessage } from "@/lib/utils";
import type { Project } from "@/types";

interface Props {
  project: Project;
  action: string;
  pending: string;
  ready: boolean;
  start: () => void;
  setup: { status: "idle" | "pending" | "success" | "error"; error: unknown };
  resolution?: { label: string; run: () => void };
  children?: ReactNode;
}

export function ProjectToolchain({
  project,
  action,
  pending,
  start,
  setup,
  ready,
  resolution,
  children,
}: Props) {
  const { t } = useTranslation();
  const label = useId();
  const prepare = useRef<HTMLButtonElement>(null);
  const busy = setup.status === "pending";
  const failed = setup.status === "error";
  return (
    <li className="@container space-y-2 px-4 py-2.5">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <Link
          to="/projects/$id"
          params={{ id: project.id }}
          search={{ space: "development" }}
          className="group flex min-w-0 flex-1 items-center justify-between gap-2 rounded-md text-sm @max-[26rem]:basis-full"
        >
          <div className="min-w-0">
            <p
              id={label}
              title={project.name}
              className="truncate font-medium group-hover:underline group-focus-visible:whitespace-normal group-focus-visible:wrap-anywhere"
            >
              {project.name}
            </p>
            <p
              title={project.path}
              className="truncate text-[0.8125rem] text-muted-foreground group-focus-visible:whitespace-normal group-focus-visible:wrap-anywhere"
            >
              {project.path}
            </p>
          </div>
          <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
        </Link>
        <span
          role="status"
          className="flex w-16 shrink-0 items-center gap-1.5 text-sm text-success @max-[26rem]:w-auto"
        >
          {busy && <span className="sr-only">{pending}</span>}
          {ready && (
            <>
              <CircleCheck aria-hidden="true" className="size-4" /> {t("Ready")}
            </>
          )}
        </span>
        <Button
          ref={prepare}
          aria-describedby={label}
          size="sm"
          variant="outline"
          className="ml-auto h-auto min-h-8 min-w-36 max-w-full whitespace-normal py-1 aria-disabled:opacity-70"
          disabled={busy}
          focusableWhenDisabled
          onClick={start}
        >
          {busy && <Spinner />}
          {busy
            ? pending
            : failed
              ? t("Retry")
              : setup.status === "success"
                ? t("Prepare again")
                : action}
        </Button>
      </div>
      {(failed || (setup.status === "success" && !ready)) && (
        <div
          role="alert"
          className="flex items-start gap-2 rounded-md bg-warning/10 p-3 text-warning"
        >
          <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
          <div className="min-w-0 space-y-2 text-sm [overflow-wrap:anywhere]">
            {failed
              ? getErrorMessage(setup.error, t("An error occurred. Please try again."))
              : children}
            {resolution && (
              <Button
                size="sm"
                aria-describedby={label}
                className="h-auto min-h-8 max-w-full whitespace-normal py-1"
                onClick={() => {
                  // The warning and its button disappear when preparation resumes.
                  prepare.current?.focus();
                  resolution.run();
                }}
              >
                {resolution.label}
              </Button>
            )}
          </div>
        </div>
      )}
    </li>
  );
}
