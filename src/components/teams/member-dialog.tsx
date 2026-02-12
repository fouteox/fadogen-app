import { useState, useEffect } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { useTranslation } from "react-i18next";
import { Copy, Check } from "lucide-react";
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
import { useCurrentTeamStore } from "@/stores/current-team";
import { isAppError, TEAM_ROLE, type Team, type TeamMember, type TeamRole } from "@/types";
import { RoleSelector } from "./role-selector";

type AddStep = "form" | "success";

interface MemberDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  team: Team;
  member?: TeamMember; // undefined = mode add, defined = mode edit
  onSuccess?: () => void;
}

export function MemberDialog({
  open,
  onOpenChange,
  team,
  member,
  onSuccess,
}: MemberDialogProps) {
  const { t } = useTranslation();
  const isEditMode = !!member;

  // Step for add mode
  const [step, setStep] = useState<AddStep>("form");

  // Form state
  const [publicKey, setPublicKey] = useState("");
  const [name, setName] = useState("");
  const [role, setRole] = useState<TeamRole>(TEAM_ROLE.MEMBER);

  // Shared state
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  // Store for the original public key in edit mode
  const [originalPublicKey, setOriginalPublicKey] = useState("");

  const addMember = useCurrentTeamStore((s) => s.addMember);
  const updateMember = useCurrentTeamStore((s) => s.updateMember);

  // Reset form when dialog opens or member changes
  useEffect(() => {
    if (open) {
      if (isEditMode && member) {
        setPublicKey(member.publicKey);
        setOriginalPublicKey(member.publicKey);
        setName(member.name);
        setRole(member.role);
      } else {
        setStep("form");
        setPublicKey("");
        setOriginalPublicKey("");
        setName("");
        setRole(TEAM_ROLE.MEMBER);
      }
      setError(null);
      setIsLoading(false);
      setCopied(false);
    }
  }, [open, member, isEditMode]);

  const handleClose = () => {
    onOpenChange(false);
  };

  const handleCopyUrl = async () => {
    if (team.syncUrl) {
      await navigator.clipboard.writeText(team.syncUrl);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    }
  };

  // === ADD ===
  const handleAddSubmit = async (e: React.FormEvent) => {
    e.preventDefault();

    const memberName = name.trim();
    if (!memberName) {
      setError(t("Name is required"));
      return;
    }

    const key = publicKey.trim();
    if (!key) {
      setError(t("Public key is required"));
      return;
    }

    if (!key.startsWith("age1")) {
      setError(t("Public key must start with 'age1'"));
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      await addMember(key, memberName, role);
      if (team.syncUrl) {
        setStep("success");
      } else {
        onSuccess?.();
        handleClose();
      }
    } catch (err: unknown) {
      void logError(`Failed to add member: ${err}`);
      if (isAppError(err)) {
        switch (err.kind) {
          case "memberAlreadyExists":
            setError(t("This member already exists in the team."));
            break;
          case "notAdmin":
            setError(t("You must be an admin to add members."));
            break;
          default:
            setError(getErrorMessage(err, t("Error adding member")));
        }
      } else {
        setError(t("Error adding member"));
      }
    } finally {
      setIsLoading(false);
    }
  };

  // === EDIT ===
  const handleEditSubmit = async (e: React.FormEvent) => {
    e.preventDefault();

    const memberName = name.trim();
    if (!memberName) {
      setError(t("Name is required"));
      return;
    }

    const key = publicKey.trim();
    if (!key) {
      setError(t("Public key is required"));
      return;
    }

    if (!key.startsWith("age1")) {
      setError(t("Public key must start with 'age1'"));
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      await updateMember(originalPublicKey, key, memberName, role);
      onSuccess?.();
      handleClose();
    } catch (err: unknown) {
      void logError(`Failed to update member: ${err}`);
      if (isAppError(err)) {
        switch (err.kind) {
          case "memberAlreadyExists":
            setError(t("A member with this public key already exists."));
            break;
          case "memberNotFound":
            setError(t("Member not found."));
            break;
          case "notAdmin":
            setError(t("You must be an admin to edit members."));
            break;
          default:
            setError(getErrorMessage(err, t("Error updating member")));
        }
      } else {
        setError(t("Error updating member"));
      }
    } finally {
      setIsLoading(false);
    }
  };

  const handleSuccessClose = () => {
    onSuccess?.();
    handleClose();
  };

  // === SUCCESS STEP (add mode only) ===
  if (!isEditMode && step === "success") {
    return (
      <Dialog open={open} onOpenChange={handleSuccessClose}>
        <DialogContent showCloseButton={false}>
          <DialogHeader>
            <DialogTitle>{t("Member added!")}</DialogTitle>
            <DialogDescription>
              {t("Share this URL with the new member so they can join the team.")}
            </DialogDescription>
          </DialogHeader>

          <div className="flex flex-col gap-4 py-4">
            <div className="flex items-center gap-2">
              <Input
                value={team.syncUrl || ""}
                readOnly
                className="font-mono text-xs"
              />
              <Button
                variant="outline"
                size="icon"
                onClick={handleCopyUrl}
                title={t("Copy")}
              >
                {copied ? (
                  <Check className="size-4 text-emerald-500" />
                ) : (
                  <Copy className="size-4" />
                )}
              </Button>
            </div>
            <p className="text-sm text-muted-foreground">
              {t("The member must use \"Join a team\" with this URL.")}
            </p>
          </div>

          <DialogFooter>
            <Button onClick={handleSuccessClose}>{t("Done")}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    );
  }

  // === FORM (both modes) ===
  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <form onSubmit={isEditMode ? handleEditSubmit : handleAddSubmit}>
          <DialogHeader>
            <DialogTitle>
              {isEditMode ? t("Edit member") : t("Add a member")}
            </DialogTitle>
            <DialogDescription>
              {isEditMode
                ? t("Edit the member information.")
                : t("Add a new member to the team using their age public key.")}
            </DialogDescription>
          </DialogHeader>

          <div className="flex flex-col gap-4 py-4">
            <div className="flex flex-col gap-2">
              <label htmlFor="member-name" className="text-sm font-medium">
                {t("Name")} <span className="text-destructive">*</span>
              </label>
              <Input
                id="member-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="John Doe"
                disabled={isLoading}
                autoFocus
              />
              <p className="text-xs text-muted-foreground">
                {t("A name to easily identify this member")}
              </p>
            </div>

            <div className="flex flex-col gap-2">
              <label htmlFor="member-publicKey" className="text-sm font-medium">
                {t("Public key")} <span className="text-destructive">*</span>
              </label>
              <Input
                id="member-publicKey"
                value={publicKey}
                onChange={(e) => setPublicKey(e.target.value)}
                placeholder="age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p"
                disabled={isLoading}
                className="font-mono text-xs"
              />
              <p className="text-xs text-muted-foreground">
                {t("The member's age public key (starts with 'age1')")}
              </p>
            </div>

            <RoleSelector
              value={role}
              onChange={setRole}
              disabled={isLoading}
            />

            {error && <p className="text-sm text-destructive">{error}</p>}
          </div>

          <DialogFooter>
            <Button
              variant="outline"
              type="button"
              onClick={handleClose}
              disabled={isLoading}
            >
              {t("Cancel")}
            </Button>
            <Button type="submit" disabled={isLoading || !name.trim() || !publicKey.trim()}>
              {isLoading
                ? isEditMode
                  ? t("Saving...")
                  : t("Adding...")
                : isEditMode
                  ? t("Save")
                  : t("Add")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
