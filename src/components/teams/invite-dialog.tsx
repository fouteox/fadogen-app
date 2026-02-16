import { useState, useEffect, useCallback } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { Copy, Check, Loader2, Link } from "lucide-react";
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
  INVITE_JOIN_REQUEST,
  type InviteJoinRequestPayload,
} from "@/lib/tauri-events";
import {
  createInvitation,
  confirmInvitation,
  cancelInvitation,
} from "@/lib/api";
import { useCurrentTeamStore } from "@/stores/current-team";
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
  const [inviteLink, setInviteLink] = useState("");
  const [inviteId, setInviteId] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Verification step state
  const [joinerName, setJoinerName] = useState("");
  const [code, setCode] = useState("");

  const loadTeam = useCurrentTeamStore((s) => s.loadTeam);

  useDialogReset(open, () => {
    setStep("generate");
    setInviteLink("");
    setInviteId(null);
    setCopied(false);
    setIsLoading(false);
    setError(null);
    setJoinerName("");
    setCode("");
  });

  // Listen for join request events
  useEffect(() => {
    if (!open || !inviteId) return;

    let cancelled = false;
    let unlisten: UnlistenFn | undefined;
    listen<InviteJoinRequestPayload>(INVITE_JOIN_REQUEST, (event) => {
      if (event.payload.inviteId === inviteId) {
        setJoinerName(event.payload.displayName);
        setStep("verify");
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

  const handleClose = useCallback(() => {
    // Cancel any pending invitation
    if (inviteId) {
      void cancelInvitation(inviteId);
    }
    onOpenChange(false);
  }, [inviteId, onOpenChange]);

  const handleGenerate = async () => {
    setIsLoading(true);
    setError(null);

    try {
      const result = await createInvitation(teamId);
      setInviteLink(result.link);
      setInviteId(result.inviteId);
      setIsLoading(false);
    } catch (err: unknown) {
      void logError(`Failed to create invitation: ${err}`);
      setError(getErrorMessage(err, t("Failed to create invitation")));
      setIsLoading(false);
    }
  };

  const handleCopy = async () => {
    await navigator.clipboard.writeText(inviteLink);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  const handleVerify = async () => {
    if (!inviteId || code.length !== 4) return;

    setIsLoading(true);
    setError(null);

    try {
      await confirmInvitation(inviteId, code);
      setStep("result");
      setIsLoading(false);
      // Refresh team data
      void loadTeam(teamId);
    } catch (err: unknown) {
      void logError(`Failed to confirm invitation: ${err}`);
      if (isAppError(err) && err.kind === "invitationError") {
        setError(t("Verification code is incorrect. The invitation has been cancelled."));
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
          <DialogDescription>
            {step === "generate" && t("Generate a secure invitation link to share with the new member.")}
            {step === "verify" && t("{{name}} wants to join. Ask for their verification code.", { name: joinerName })}
            {step === "result" && t("The member has been added to the team.")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-4 py-4">
          {step === "generate" && (
            <>
              {!inviteLink ? (
                <Button onClick={handleGenerate} disabled={isLoading}>
                  {isLoading ? (
                    <>
                      <Loader2 className="size-4 animate-spin mr-2" />
                      {t("Generating...")}
                    </>
                  ) : (
                    <>
                      <Link className="size-4 mr-2" />
                      {t("Generate link")}
                    </>
                  )}
                </Button>
              ) : (
                <>
                  <div className="flex gap-2">
                    <Input
                      value={inviteLink}
                      readOnly
                      className="font-mono text-xs"
                    />
                    <Button
                      variant="outline"
                      size="icon"
                      onClick={handleCopy}
                      className="shrink-0"
                    >
                      {copied ? (
                        <Check className="size-4" />
                      ) : (
                        <Copy className="size-4" />
                      )}
                    </Button>
                  </div>
                  <div className="flex items-center gap-2 text-sm text-muted-foreground">
                    <Loader2 className="size-4 animate-spin" />
                    {t("Waiting for the invitee to connect...")}
                  </div>
                </>
              )}
            </>
          )}

          {step === "verify" && (
            <>
              <div className="flex flex-col gap-2">
                <label htmlFor="invite-code" className="text-sm font-medium">
                  {t("Enter the 4-digit code")}
                </label>
                <Input
                  id="invite-code"
                  value={code}
                  onChange={(e) => setCode(e.target.value.replace(/\D/g, "").slice(0, 4))}
                  placeholder="0000"
                  maxLength={4}
                  className="text-center text-2xl tracking-[0.5em] font-mono"
                  disabled={isLoading}
                  autoFocus
                />
              </div>
            </>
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
              {step === "verify" && (
                <Button
                  onClick={handleVerify}
                  disabled={isLoading || code.length !== 4}
                >
                  {isLoading ? (
                    <>
                      <Loader2 className="size-4 animate-spin mr-2" />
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
