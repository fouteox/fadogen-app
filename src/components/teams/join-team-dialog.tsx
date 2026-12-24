import { useState, useEffect, useRef } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { type UnlistenFn } from "@tauri-apps/api/event";
import { events } from "@/bindings";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useCountdown } from "@/hooks/use-countdown";
import { Spinner } from "@/components/ui/spinner";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { FormError } from "@/components/ui/form-error";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { getErrorMessage } from "@/lib/utils";
import { useSelectTeam, useJoinTeam, useConfirmJoin } from "@/hooks/queries/use-teams";
import { useSettings } from "@/hooks/queries/use-settings";

type Step = "input" | "connecting" | "code" | "confirm" | "result";

interface JoinTeamDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function JoinTeamDialog({ open, onOpenChange }: JoinTeamDialogProps) {
  const { t } = useTranslation();

  const [step, setStep] = useState<Step>("input");
  const [inviteCode, setInviteCode] = useState("");
  const [verificationCode, setVerificationCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [offerId, setOfferId] = useState<string | null>(null);
  const [joinedTeamId, setJoinedTeamId] = useState<string | null>(null);
  // The admin rejecting the join emits `inviteJoinRejected` and also rejects the
  // long-running mutation. The event carries the actual reason, so it is the
  // single source of truth; the mutation's generic onError must not overwrite it.
  const rejectedRef = useRef(false);

  const { data: settings } = useSettings();
  const userName = settings?.userName;
  const selectTeam = useSelectTeam();
  const joinTeamMutation = useJoinTeam();
  const confirmJoinMutation = useConfirmJoin();

  const [deadline, setDeadline] = useState<number | null>(null);
  const { formatted, isExpired } = useCountdown(deadline);

  useDialogReset(open, () => {
    setStep("input");
    setInviteCode("");
    setVerificationCode("");
    setDeadline(null);
    setError(null);
    setOfferId(null);
    setJoinedTeamId(null);
    rejectedRef.current = false;
    joinTeamMutation.reset();
    confirmJoinMutation.reset();
  });

  useEffect(() => {
    if (!open) return;

    let cancelled = false;
    const unlisteners: UnlistenFn[] = [];

    const register = (promise: Promise<UnlistenFn>) => {
      promise.then((fn) => {
        if (cancelled) fn();
        else unlisteners.push(fn);
      });
    };

    register(
      events.inviteVerificationCode.listen((event) => {
        setVerificationCode(event.payload.code);
        setDeadline(Date.now() + event.payload.timeoutSecs * 1000);
        setStep("code");
      }),
    );

    register(
      events.inviteJoinRejected.listen((event) => {
        rejectedRef.current = true;
        setError(event.payload.reason);
        setStep("input");
      }),
    );

    return () => {
      cancelled = true;
      for (const fn of unlisteners) fn();
    };
  }, [open]);

  function stepDescription(): string {
    switch (step) {
      case "input":
        return t("Paste the invitation code you received from a team admin.");
      case "connecting":
        return t("Connecting to the team admin...");
      case "code":
        return t("Tell the admin this code so they can verify your identity.");
      case "confirm":
        return t(
          "Join only once the admin tells you, in person or on a call, that their app accepted this code. If they received nothing, cancel: this answer comes from someone else.",
        );
      case "result":
        return t("You have successfully joined the team!");
    }
  }

  const handleJoin = () => {
    const trimmed = inviteCode.trim();
    if (!trimmed || !userName) return;

    setError(null);
    rejectedRef.current = false;
    setStep("connecting");

    // This is a long-running command, during which events update the UI.
    joinTeamMutation.mutate(
      { inviteCode: trimmed, userName },
      {
        onSuccess: (offer) => {
          setOfferId(offer);
          setStep("confirm");
        },
        onError: (err) => {
          void logError(`Failed to join team: ${err}`);
          // A rejection event already surfaced the authoritative reason; don't
          // clobber it with the generic mutation error.
          if (rejectedRef.current) return;
          setError(getErrorMessage(err, t("Failed to join team")));
          setStep("input");
        },
      },
    );
  };

  const handleConfirm = () => {
    if (!offerId) return;
    setError(null);
    confirmJoinMutation.mutate(offerId, {
      onSuccess: (teamId) => {
        setJoinedTeamId(teamId);
        setStep("result");
      },
      onError: (err) => {
        void logError(`Failed to join team: ${err}`);
        setError(getErrorMessage(err, t("Failed to join team")));
        setStep("input");
      },
    });
  };

  const isLoading = joinTeamMutation.isPending;
  const isConfirming = confirmJoinMutation.isPending;

  const handleClose = () => {
    if ((isLoading && step === "connecting") || isConfirming) return;
    if (joinedTeamId) {
      selectTeam.mutate(joinedTeamId);
    }
    onOpenChange(false);
  };

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Join a team")}</DialogTitle>
          <DialogDescription>{stepDescription()}</DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-4 py-4">
          {(step === "input" || step === "connecting") && (
            <>
              <div className="flex flex-col gap-2">
                <Label htmlFor="join-code">
                  {t("Invitation code")} <span className="text-destructive">*</span>
                </Label>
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
                <div className="flex items-center gap-2 text-sm text-muted-foreground">
                  <Spinner />
                  {t("Connecting...")}
                </div>
              )}
            </>
          )}

          {((step === "code" && !isExpired) || step === "confirm") && (
            <div className="flex flex-col items-center gap-3 py-4">
              <p className="text-sm text-muted-foreground">{t("Your verification code")}</p>
              <p className="text-4xl font-mono tracking-[0.5em] font-bold">{verificationCode}</p>
              {step === "code" && (
                <div className="flex items-center gap-2 text-sm text-muted-foreground mt-2">
                  <Spinner />
                  {t("Waiting for admin confirmation...")}
                  <span className="ml-auto font-mono tabular-nums">{formatted}</span>
                </div>
              )}
            </div>
          )}

          {step === "code" && isExpired && (
            <p className="text-sm text-destructive">{t("Invitation expired.")}</p>
          )}

          {step === "result" && (
            <p className="text-sm text-muted-foreground">
              {t("You can now access the team's shared resources.")}
            </p>
          )}

          {step === "input" && settings && !userName && (
            <FormError
              message={t("A profile name is required to join a team. Enter yours in Settings.")}
            />
          )}
          <FormError message={error} />
        </div>

        <DialogFooter>
          {step === "result" ? (
            <Button onClick={handleClose}>{t("Close")}</Button>
          ) : (
            <>
              <Button
                variant="outline"
                onClick={handleClose}
                disabled={(isLoading && step !== "code") || isConfirming}
              >
                {t("Cancel")}
              </Button>
              {step === "input" && (
                <Button onClick={handleJoin} disabled={!inviteCode.trim() || !userName}>
                  {t("Join")}
                </Button>
              )}
              {step === "confirm" && (
                <Button onClick={handleConfirm} disabled={isConfirming}>
                  {isConfirming && <Spinner className="mr-2" />}
                  {t("The admin accepted my code")}
                </Button>
              )}
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
