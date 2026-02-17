import { useState, useEffect } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useCountdown } from "@/hooks/use-countdown";
import { Loader2 } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { getErrorMessage } from "@/lib/utils";
import {
  INVITE_VERIFICATION_CODE,
  INVITE_JOIN_ACCEPTED,
  INVITE_JOIN_REJECTED,
  type InviteVerificationCodePayload,
  type InviteJoinAcceptedPayload,
  type InviteJoinRejectedPayload,
} from "@/lib/tauri-events";
import { joinTeam } from "@/lib/api";
import { useTeamsStore } from "@/stores/teams";
import { useSettingsStore } from "@/stores/settings";

type Step = "input" | "connecting" | "code" | "result";

interface JoinTeamDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function JoinTeamDialog({ open, onOpenChange }: JoinTeamDialogProps) {
  const { t } = useTranslation();

  const [step, setStep] = useState<Step>("input");
  const [inviteCode, setInviteCode] = useState("");
  const [verificationCode, setVerificationCode] = useState("");
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [joinedTeamId, setJoinedTeamId] = useState<string | null>(null);

  const userName = useSettingsStore((s) => s.settings?.userName);
  const refreshTeams = useTeamsStore((s) => s.refreshTeams);
  const selectTeam = useTeamsStore((s) => s.selectTeam);

  const { formatted, isExpired } = useCountdown(
    300,
    step === "connecting" || step === "code",
  );

  useDialogReset(open, () => {
    setStep("input");
    setInviteCode("");
    setVerificationCode("");
    setIsLoading(false);
    setError(null);
    setJoinedTeamId(null);
  });

  useEffect(() => {
    if (!open) return;

    let cancelled = false;
    const unlisteners: UnlistenFn[] = [];

    const register = <T,>(event: string, handler: (e: { payload: T }) => void) => {
      listen<T>(event, handler).then((fn) => {
        if (cancelled) fn();
        else unlisteners.push(fn);
      });
    };

    register<InviteVerificationCodePayload>(INVITE_VERIFICATION_CODE, (event) => {
      setVerificationCode(event.payload.code);
      setStep("code");
    });

    register<InviteJoinAcceptedPayload>(INVITE_JOIN_ACCEPTED, (event) => {
      setJoinedTeamId(event.payload.teamId);
      setStep("result");
      setIsLoading(false);
      void refreshTeams();
    });

    register<InviteJoinRejectedPayload>(INVITE_JOIN_REJECTED, (event) => {
      setError(event.payload.reason);
      setIsLoading(false);
      setStep("input");
    });

    return () => {
      cancelled = true;
      for (const fn of unlisteners) fn();
    };
  }, [open, refreshTeams]);

  const handleJoin = async () => {
    const trimmed = inviteCode.trim();
    if (!trimmed || !userName) return;

    setIsLoading(true);
    setError(null);
    setStep("connecting");

    try {
      // This is a long-running command. Events will update the UI.
      await joinTeam(trimmed, userName);
    } catch (err: unknown) {
      void logError(`Failed to join team: ${err}`);
      setError(getErrorMessage(err, t("Failed to join team")));
      setIsLoading(false);
      setStep("input");
    }
  };

  const handleClose = () => {
    if (joinedTeamId) {
      selectTeam(joinedTeamId);
    }
    onOpenChange(false);
  };

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Join a team")}</DialogTitle>
          <DialogDescription>
            {step === "input" && t("Paste the invitation code you received from a team admin.")}
            {step === "connecting" && t("Connecting to the team admin...")}
            {step === "code" && t("Tell the admin this code so they can verify your identity.")}
            {step === "result" && t("You have successfully joined the team!")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-4 py-4">
          {(step === "input" || step === "connecting") && (
            <>
              <div className="flex flex-col gap-2">
                <label htmlFor="join-code" className="text-sm font-medium">
                  {t("Invitation code")} <span className="text-destructive">*</span>
                </label>
                <Input
                  id="join-code"
                  value={inviteCode}
                  onChange={(e) => setInviteCode(e.target.value)}
                  disabled={isLoading}
                  className="font-mono text-xs"
                  autoFocus
                />
              </div>

              {step === "connecting" && (
                isExpired ? (
                  <p className="text-sm text-destructive">
                    {t("Invitation expired.")}
                  </p>
                ) : (
                  <div className="flex items-center gap-2 text-sm text-muted-foreground">
                    <Loader2 className="size-4 animate-spin" />
                    {t("Connecting...")}
                    <span className="ml-auto font-mono tabular-nums">{formatted}</span>
                  </div>
                )
              )}
            </>
          )}

          {step === "code" && (
            isExpired ? (
              <p className="text-sm text-destructive">
                {t("Invitation expired.")}
              </p>
            ) : (
              <div className="flex flex-col items-center gap-3 py-4">
                <p className="text-sm text-muted-foreground">
                  {t("Your verification code")}
                </p>
                <p className="text-4xl font-mono tracking-[0.5em] font-bold">
                  {verificationCode}
                </p>
                <div className="flex items-center gap-2 text-sm text-muted-foreground mt-2">
                  <Loader2 className="size-4 animate-spin" />
                  {t("Waiting for admin confirmation...")}
                  <span className="ml-auto font-mono tabular-nums">{formatted}</span>
                </div>
              </div>
            )
          )}

          {step === "result" && (
            <p className="text-sm text-muted-foreground">
              {t("You can now access the team's shared resources.")}
            </p>
          )}

          {error && <p className="text-sm text-destructive">{error}</p>}
        </div>

        <DialogFooter>
          {step === "result" ? (
            <Button onClick={handleClose}>
              {t("Close")}
            </Button>
          ) : (
            <>
              <Button
                variant="outline"
                onClick={handleClose}
                disabled={isLoading && step !== "code"}
              >
                {t("Cancel")}
              </Button>
              {step === "input" && (
                <Button
                  onClick={handleJoin}
                  disabled={!inviteCode.trim()}
                >
                  {t("Join")}
                </Button>
              )}
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
