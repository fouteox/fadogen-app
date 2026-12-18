import { sharingControls } from "@/lib/project-sharing";
import { useLayoutEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Popover } from "@base-ui/react/popover";
import { Eye, EyeOff, Globe, LoaderCircle, RefreshCw, Share } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import type { Project } from "@/bindings";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useProject, useSetSharingPassword } from "@/hooks/queries/use-projects";
import { useStartTunnel, useStopTunnel, useTunnelState } from "@/hooks/queries/use-tunnels";
import { getErrorMessage } from "@/lib/utils";
import { ShareAssets } from "./share-assets";
import { CopyButton } from "./workspace-controls";

export function ProjectAddress({
  project,
  ready,
  open,
  setup,
  onSetup,
}: {
  project: Project;
  ready: boolean;
  open: () => void;
  setup: boolean;
  onSetup: (value: boolean) => void;
}) {
  const { t } = useTranslation();
  const { id, local_url: url, sharing_password: password } = project;
  // A failed refresh leaves the previous password in the project cache.
  const { isRefetchError: unverified, isFetching, refetch } = useProject(id);
  const tunnel = useTunnelState(id);
  const stop = useStopTunnel();
  const { start, building } = useStartTunnel(id);
  const update = useSetSharingPassword(id, (error) =>
    toast.error(getErrorMessage(error, t("Failed to update password"))),
  );

  const [reveal, setReveal] = useState(false);
  useLayoutEffect(() => setReveal(false), [password]);
  const setSetup = (value: boolean) => {
    setReveal(false);
    onSetup(value);
  };
  const change = (enabled: boolean) => {
    setReveal(false);
    update.change(enabled);
  };
  const { running, pending, container, canStart } = sharingControls(
    project.mode,
    tunnel,
    ready,
    update.isPending || unverified,
  );
  const controls = unverified ? (
    <div role="alert" className="flex flex-wrap items-center gap-2">
      {t("Could not verify the sharing password.")}
      <Button size="sm" variant="outline" disabled={isFetching} onClick={() => void refetch()}>
        {t("Retry")}
      </Button>
    </div>
  ) : (
    <div className="flex flex-wrap items-center gap-1">
      <Switch
        aria-label={t("Password")}
        disabled={update.isPending}
        checked={password !== null}
        onCheckedChange={change}
      />
      <span className="px-1">{t("Password")}</span>
      {password && (
        <>
          <code className="max-w-40 truncate select-text text-xs">
            {reveal ? password : "••••••••"}
          </code>
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={update.isPending}
            aria-label={reveal ? t("Hide password") : t("Show password")}
            onClick={() => setReveal(!reveal)}
          >
            {reveal ? <EyeOff /> : <Eye />}
          </Button>
          <CopyButton text={update.isPending ? "" : password} label={t("Copy password")} />
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={update.isPending}
            onClick={() => change(true)}
            title={t("Regenerate")}
            aria-label={t("Regenerate")}
          >
            <RefreshCw className="size-3.5" />
          </Button>
        </>
      )}
    </div>
  );
  return (
    <section aria-label={t("Local URL")} className="space-y-2">
      <div className="flex h-9 items-center gap-1">
        <h2 className="min-w-0 truncate text-xl font-semibold tracking-tight">
          <Tooltip>
            <TooltipTrigger
              render={
                <button
                  className="w-full truncate-start aria-[disabled=false]:hover:underline"
                  aria-disabled={!ready}
                  title={url}
                  onClick={ready ? open : undefined}
                >
                  {url.replace(/^https?:\/\//, "")}
                </button>
              }
            />
            <TooltipContent className="wrap-anywhere">{url}</TooltipContent>
          </Tooltip>
        </h2>
        <CopyButton label={t("Copy address")} text={url} />
        {pending && (
          <span role="status" className="flex items-center gap-2 text-sm text-info">
            <LoaderCircle className="size-4 motion-safe:animate-spin" />
            {tunnel.status === "starting"
              ? building
                ? t("Preparing assets for sharing…")
                : t("Starting tunnel…")
              : t("Stopping sharing…")}
          </span>
        )}
        {!pending &&
          !running &&
          (container ? (
            <p className="text-[13px] text-muted-foreground">
              {t("Sharing requires native mode.")}
            </p>
          ) : (
            <>
              <Popover.Root open={setup} onOpenChange={setSetup}>
                <Popover.Trigger
                  disabled={!ready}
                  render={
                    <Button
                      disabled={!ready}
                      size="sm"
                      variant="outline"
                      className="ml-1 rounded-full text-[13px]"
                    >
                      <Share className="size-3.5" />
                      {t("Share")}
                    </Button>
                  }
                />
                <Popover.Portal>
                  <Popover.Positioner sideOffset={8} collisionPadding={14} className="z-50">
                    <Popover.Popup className="w-[26rem] space-y-3 rounded-xl border bg-popover p-4 text-sm text-popover-foreground shadow-xl">
                      <Popover.Title className="font-semibold">
                        {t("Share on the Internet")}
                      </Popover.Title>
                      {!unverified && (
                        <Popover.Description className="text-muted-foreground">
                          {password
                            ? t("Visitors need the username user and your password.")
                            : t("Anyone with the temporary link can access this site.")}
                        </Popover.Description>
                      )}
                      {controls}
                      <ShareAssets
                        id={id}
                        canStart={canStart}
                        onStart={(assets) => {
                          setSetup(false);
                          start(assets);
                        }}
                      />
                    </Popover.Popup>
                  </Popover.Positioner>
                </Popover.Portal>
              </Popover.Root>
              {!ready && (
                <span className="ml-2 shrink-0 text-[13px] text-muted-foreground">
                  {t("Available when the server is ready.")}
                </span>
              )}
            </>
          ))}
      </div>
      {tunnel.status === "running" && (
        <div className="rounded-lg bg-violet-500/10 px-3 py-1 text-[13px] text-violet-800 dark:text-violet-200">
          <div className="flex items-center gap-1">
            <span role="status" className="flex shrink-0 items-center gap-1.5 font-medium">
              <Globe className="size-3.5" />
              {t("Public")}
            </span>
            <button
              title={tunnel.url}
              className="ml-2 min-w-20 truncate font-medium hover:underline"
              onClick={() =>
                void openUrl(tunnel.url).catch(() => toast.error(t("Failed to open URL")))
              }
            >
              {tunnel.url.replace(/^https:\/\//, "")}
            </button>
            <CopyButton text={tunnel.url} label={t("Copy URL")} />
            <span className="flex-1" />
            <CopyButton
              label={t("Copy invitation")}
              showLabel
              text={
                update.isPending || unverified
                  ? ""
                  : password
                    ? [tunnel.url, t("Username") + ": user", t("Password") + ": " + password].join(
                        "\n",
                      )
                    : tunnel.url
              }
            />
            <Button
              variant="ghost"
              size="sm"
              className="text-[13px]"
              disabled={stop.isPending}
              onClick={() => {
                setReveal(false);
                stop.mutate(id);
              }}
            >
              {t("Stop sharing")}
            </Button>
          </div>
          <div className="flex flex-wrap items-center gap-x-4">
            {!unverified && (
              <span>{password ? t("Username") + ": user" : t("Anyone with the link")}</span>
            )}
            {controls}
          </div>
        </div>
      )}
      {tunnel.status === "failed" && (
        <p role="alert" className="text-sm wrap-anywhere text-destructive">
          {tunnel.error}
        </p>
      )}
      {stop.error && running && (
        <p role="alert" className="text-sm text-destructive">
          {getErrorMessage(stop.error, t("Operation failed"))}
        </p>
      )}
    </section>
  );
}
