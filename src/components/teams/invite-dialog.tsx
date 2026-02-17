import { useState, useEffect } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useCopyToClipboard } from "@/hooks/use-copy-to-clipboard";
import { useCountdown } from "@/hooks/use-countdown";
import { Copy, Check, KeyRound } from "lucide-react";
import { Spinner } from "@/components/ui/spinner";
import { REGEXP_ONLY_DIGITS } from "input-otp";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import {
  InputOTP,
  InputOTPGroup,
  InputOTPSlot,
} from "@/components/ui/input-otp";
import { Input } from "@/components/ui/input";
import { getErrorMessage } from "@/lib/utils";
import {
  INVITE_JOIN_REQUEST,
  type InviteJoinRequestPayload,
} from "@/lib/tauri-events";
import {
  createInvitation,
  confirmInvitation,
  cancelInvitation,
} from "@/lib/api";
import { useTeamsStore } from "@/stores/teams";
import { isAppError } from "@/types";

type Step = "generate" | "verify" | "result";

interface InviteDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  teamId: string;
}

export function InviteDialog({
  open,
  onOpenChange,
  teamId,
}: InviteDialogProps) {
  const { t } = useTranslation();

  const [step, setStep] = useState<Step>("generate");
  const [inviteCode, setInviteCode] = useState("");
  const [inviteId, setInviteId] = useState<string | null>(null);
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [joinerName, setJoinerName] = useState("");
  const [code, setCode] = useState("");

  const { hasCopied, copy } = useCopyToClipboard();
  const [deadline, setDeadline] = useState<number | null>(null);
  const { formatted, isExpired } = useCountdown(deadline);
  const loadCurrentTeam = useTeamsStore((s) => s.loadCurrentTeam);

  useDialogReset(open, () => {
    setStep("generate");
    setInviteCode("");
    setInviteId(null);
    setDeadline(null);
    setIsLoading(false);
    setError(null);
    setJoinerName("");
    setCode("");
  });

  useEffect(() => {
    if (!open || !inviteId) return;

    let cancelled = false;
    let unlisten: UnlistenFn | undefined;
    listen<InviteJoinRequestPayload>(INVITE_JOIN_REQUEST, (event) => {
      if (event.payload.inviteId === inviteId) {
        setJoinerName(event.payload.displayName);
        setStep("verify");
        setDeadline(Date.now() + event.payload.timeoutSecs * 1000);
        setIsLoading(false);
      }
    }).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [open, inviteId]);

  function stepDescription(): string {
    switch (step) {
      case "generate":
        return t("Generate a secure invitation code to share with the new member.");
      case "verify":
        return t("{{name}} wants to join. Ask for their verification code.", { name: joinerName });
      case "result":
        return t("The member has been added to the team.");
    }
  }

  const handleClose = () => {
    if (inviteId) {
      void cancelInvitation(inviteId);
    }
    onOpenChange(false);
  };

  const handleGenerate = async () => {
    setIsLoading(true);
    setError(null);

    try {
      const result = await createInvitation(teamId);
      setInviteCode(result.code);
      setInviteId(result.inviteId);
      setDeadline(Date.now() + result.timeoutSecs * 1000);
      setIsLoading(false);
    } catch (err: unknown) {
      void logError(`Failed to create invitation: ${err}`);
      setError(getErrorMessage(err, t("Failed to create invitation")));
      setIsLoading(false);
    }
  };

  const handleVerify = async () => {
    if (!inviteId || code.length !== 4) return;

    setIsLoading(true);
    setError(null);

    try {
      await confirmInvitation(inviteId, code);
      setStep("result");
      setIsLoading(false);
      void loadCurrentTeam(teamId);
    } catch (err: unknown) {
      void logError(`Failed to confirm invitation: ${err}`);
      if (isAppError(err) && err.kind === "invitationError") {
        setError(t("Code incorrect, try again."));
        setCode("");
      } else {
        setError(getErrorMessage(err, t("Failed to verify invitation")));
      }
      setIsLoading(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Invite a member")}</DialogTitle>
          <DialogDescription>{stepDescription()}</DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-4 py-4">
          {step === "generate" && !inviteCode && (
            <Button onClick={handleGenerate} disabled={isLoading}>
              {isLoading ? (
                <>
                  <Spinner className="mr-2" />
                  {t("Generating...")}
                </>
              ) : (
                <>
                  <KeyRound className="size-4 mr-2" />
                  {t("Generate invitation code")}
                </>
              )}
            </Button>
          )}

          {step === "generate" && inviteCode && (
            <>
              <div className="flex gap-2">
                <Input
                  value={inviteCode}
                  readOnly
                  className="font-mono text-xs"
                />
                <Button
                  variant="outline"
                  size="icon"
                  onClick={() => copy(inviteCode)}
                  className="shrink-0"
                >
                  {hasCopied ? (
                    <Check className="size-4" />
                  ) : (
                    <Copy className="size-4" />
                  )}
                </Button>
              </div>
              {!isExpired && (
                <div className="flex items-center gap-2 text-sm text-muted-foreground">
                  <Spinner />
                  {t("Waiting for the invitee to connect...")}
                  <span className="ml-auto font-mono tabular-nums">{formatted}</span>
                </div>
              )}
            </>
          )}

          {step === "verify" && !isExpired && (
            <>
              <div className="flex flex-col items-center gap-2">
                <label htmlFor="invite-code" className="text-sm font-medium">
                  {t("Enter the 4-digit code")}
                </label>
                <InputOTP
                  maxLength={4}
                  pattern={REGEXP_ONLY_DIGITS}
                  value={code}
                  onChange={setCode}
                  onComplete={handleVerify}
                  disabled={isLoading}
                  autoFocus
                >
                  <InputOTPGroup>
                    <InputOTPSlot index={0} />
                    <InputOTPSlot index={1} />
                    <InputOTPSlot index={2} />
                    <InputOTPSlot index={3} />
                  </InputOTPGroup>
                </InputOTP>
              </div>
              <div className="flex items-center justify-end text-sm text-muted-foreground">
                <span className="font-mono tabular-nums">{formatted}</span>
              </div>
            </>
          )}

          {(step === "generate" || step === "verify") && isExpired && (
            <p className="text-sm text-destructive">
              {t("Invitation expired. Please generate a new one.")}
            </p>
          )}

          {step === "result" && (
            <p className="text-sm text-muted-foreground">
              {t("{{name}} has been added as a member.", { name: joinerName })}
            </p>
          )}

          {error && <p className="text-sm text-destructive">{error}</p>}
        </div>

        <DialogFooter>
          {step === "result" ? (
            <Button onClick={() => onOpenChange(false)}>
              {t("Close")}
            </Button>
          ) : (
            <>
              <Button variant="outline" onClick={handleClose} disabled={isLoading}>
                {t("Cancel")}
              </Button>
              {step === "verify" && !isExpired && (
                <Button
                  onClick={handleVerify}
                  disabled={isLoading || code.length !== 4}
                >
                  {isLoading ? (
                    <>
                      <Spinner className="mr-2" />
                      {t("Verifying...")}
                    </>
                  ) : (
                    t("Verify")
                  )}
                </Button>
              )}
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
