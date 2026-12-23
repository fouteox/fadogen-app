import { useState, useEffect } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { type UnlistenFn } from "@tauri-apps/api/event";
import { events } from "@/bindings";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useCopyToClipboard } from "@/hooks/use-copy-to-clipboard";
import { useCountdown } from "@/hooks/use-countdown";
import { Copy, Check, KeyRound } from "lucide-react";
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
import { InputOTP, InputOTPSlot } from "@/components/ui/input-otp";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { getErrorMessage } from "@/lib/utils";
import { cancelInvitation } from "@/lib/api";
import { useCreateInvitation, useConfirmInvitation } from "@/hooks/queries/use-teams";
import { isAppError } from "@/types";

type Step = "generate" | "verify" | "result";

interface InviteDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  teamId: string;
}

export function InviteDialog({ open, onOpenChange, teamId }: InviteDialogProps) {
  const { t } = useTranslation();

  const [step, setStep] = useState<Step>("generate");
  const [inviteCode, setInviteCode] = useState("");
  const [inviteId, setInviteId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const [joinerName, setJoinerName] = useState("");
  const [code, setCode] = useState("");

  const { hasCopied, copy, reset } = useCopyToClipboard();
  const [deadline, setDeadline] = useState<number | null>(null);
  const { formatted, isExpired } = useCountdown(deadline);
  // The device that used the invitation left: it serves no other.
  const [isAbandoned, setIsAbandoned] = useState(false);
  const isOver = isExpired || isAbandoned;

  const generateMutation = useCreateInvitation();
  const verifyMutation = useConfirmInvitation();

  const isLoading = generateMutation.isPending || verifyMutation.isPending;

  useDialogReset(open, () => {
    reset();
    setStep("generate");
    setInviteCode("");
    setInviteId(null);
    setDeadline(null);
    setIsAbandoned(false);
    setError(null);
    setJoinerName("");
    setCode("");
    generateMutation.reset();
    verifyMutation.reset();
  });

  useEffect(() => {
    if (!open || !inviteId || isExpired) return;

    let cancelled = false;
    const unlisteners: UnlistenFn[] = [];
    const register = (promise: Promise<UnlistenFn>) => {
      promise.then((fn) => {
        if (cancelled) fn();
        else unlisteners.push(fn);
      });
    };

    register(
      events.inviteJoinRequestReceived.listen((event) => {
        if (cancelled || event.payload.inviteId !== inviteId) return;
        setJoinerName(event.payload.displayName);
        setStep("verify");
        setDeadline(Date.now() + event.payload.timeoutSecs * 1000);
      }),
    );
    register(
      events.inviteAbandoned.listen((event) => {
        if (!cancelled && event.payload.inviteId === inviteId) setIsAbandoned(true);
      }),
    );

    return () => {
      cancelled = true;
      for (const fn of unlisteners) fn();
    };
  }, [open, inviteId, isExpired]);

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

  const cancelPending = (id: string) => {
    void cancelInvitation(id).catch(() => logError("Failed to cancel pending invitation"));
  };

  const handleClose = () => {
    if (isLoading) return;
    // Only cancel a still-pending invitation. Once it has been accepted
    // (step "result"), the member is finalized and must not be cancelled,
    // this also covers Escape/overlay dismissals routed through `onOpenChange`.
    if (inviteId && step !== "result") {
      cancelPending(inviteId);
    }
    onOpenChange(false);
  };

  const handleGenerate = () => {
    if (isLoading) return;
    if (inviteId) cancelPending(inviteId);
    reset();
    setInviteCode("");
    setInviteId(null);
    setCode("");
    setJoinerName("");
    setDeadline(null);
    setIsAbandoned(false);
    setStep("generate");
    setError(null);
    generateMutation.mutate(teamId, {
      onSuccess: (result) => {
        setInviteCode(result.code);
        setInviteId(result.inviteId);
        setDeadline(Date.now() + result.timeoutSecs * 1000);
        setError(null);
      },
      onError: (err) => {
        void logError(`Failed to create invitation: ${err}`);
        setError(getErrorMessage(err, t("Failed to create invitation")));
      },
    });
  };

  const handleVerify = (codeValue?: string) => {
    const finalCode = codeValue ?? code;
    if (isLoading || isOver || !inviteId || finalCode.length !== 6) return;
    setError(null);
    verifyMutation.mutate(
      { inviteId, code: finalCode },
      {
        onSuccess: () => {
          setStep("result");
          setError(null);
        },
        onError: (err) => {
          void logError(`Failed to confirm invitation: ${err}`);
          if (isAppError(err) && err.kind === "invitationError") {
            setError(t("Code incorrect, try again."));
            setCode("");
          } else {
            setError(getErrorMessage(err, t("Failed to verify invitation")));
          }
        },
      },
    );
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

          {step === "generate" && inviteCode && !isOver && (
            <>
              <div className="flex gap-2">
                <Input
                  aria-label={t("Invitation code")}
                  value={inviteCode}
                  readOnly
                  className="font-mono text-xs"
                />
                <Button
                  variant="outline"
                  size="icon"
                  aria-label={hasCopied ? t("Copied!") : t("Copy")}
                  onClick={() => copy(inviteCode)}
                  className="shrink-0"
                >
                  {hasCopied ? <Check className="size-4" /> : <Copy className="size-4" />}
                </Button>
              </div>
              <div className="flex items-center gap-2 text-sm text-muted-foreground">
                <Spinner />
                {t("Waiting for the invitee to connect...")}
                <span className="ml-auto font-mono tabular-nums">{formatted}</span>
              </div>
            </>
          )}

          {step === "verify" && !isOver && (
            <>
              <div className="flex flex-col items-center gap-2">
                <Label htmlFor="invite-code" id="invite-code-label">
                  {t("Enter the 6-digit code")}
                  <span className="sr-only">{t("Character 1 of 6")}</span>
                </Label>
                <InputOTP
                  aria-labelledby="invite-code-label"
                  length={6}
                  validationType="numeric"
                  value={code}
                  onValueChange={setCode}
                  onValueComplete={handleVerify}
                  disabled={isLoading}
                >
                  <InputOTPSlot id="invite-code" autoFocus />
                  <InputOTPSlot aria-label={t("Character 2 of 6")} />
                  <InputOTPSlot aria-label={t("Character 3 of 6")} />
                  <InputOTPSlot aria-label={t("Character 4 of 6")} />
                  <InputOTPSlot aria-label={t("Character 5 of 6")} />
                  <InputOTPSlot aria-label={t("Character 6 of 6")} />
                </InputOTP>
              </div>
              <div className="flex items-center justify-end text-sm text-muted-foreground">
                <span className="font-mono tabular-nums">{formatted}</span>
              </div>
            </>
          )}

          {(step === "generate" || step === "verify") && isOver && (
            <>
              <p role="alert" className="text-sm text-destructive">
                {isAbandoned
                  ? t("The device that used this invitation left. Please generate a new one.")
                  : t("Invitation expired. Please generate a new one.")}
              </p>
              <Button disabled={isLoading} onClick={handleGenerate}>
                {t("Generate invitation code")}
              </Button>
            </>
          )}

          {step === "result" && (
            <p role="status" className="text-sm text-muted-foreground">
              {t(
                "{{name}} has been added as a member. Tell them you accepted their code: they need it to finish joining.",
                { name: joinerName },
              )}
            </p>
          )}

          <FormError message={error} />
        </div>

        <DialogFooter>
          {step === "result" ? (
            <Button onClick={() => onOpenChange(false)}>{t("Close")}</Button>
          ) : (
            <>
              <Button variant="outline" onClick={handleClose} disabled={isLoading}>
                {t("Cancel")}
              </Button>
              {step === "verify" && !isOver && (
                <Button onClick={() => handleVerify()} disabled={isLoading || code.length !== 6}>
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
