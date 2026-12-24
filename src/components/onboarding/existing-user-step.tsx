import { useState } from "react";
import { ArrowLeft, Loader2, Upload } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { FormError } from "@/components/ui/form-error";
import { DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { useUpdateSettings } from "@/hooks/queries/use-settings";
import { importFromMnemonic, importUserBlobFromFile, pickBlobFile } from "@/lib/api";
import { UserNameField } from "./user-name-field";

interface FormState {
  userName: string;
  mnemonic: string;
  blobFilePath: string | null;
  blobFileName: string | null;
  isSubmitting: boolean;
  error: string | null;
}

interface ExistingUserStepProps {
  onComplete: () => Promise<void>;
  onBack: () => void;
}

function validateMnemonicFormat(mnemonic: string): boolean {
  const words = mnemonic.trim().split(/\s+/);
  return words.length === 12 && words.every((w) => w.length > 0);
}

/** Extracts a file's basename, handling both POSIX (`/`) and Windows (`\`) separators. */
function basename(path: string): string {
  return path.split(/[/\\]/).pop() || path;
}

export function ExistingUserStep({ onComplete, onBack }: ExistingUserStepProps) {
  const { t } = useTranslation();
  const updateSettings = useUpdateSettings();
  const [formState, setFormState] = useState<FormState>({
    userName: "",
    mnemonic: "",
    blobFilePath: null,
    blobFileName: null,
    isSubmitting: false,
    error: null,
  });

  const [imported, setImported] = useState(false);
  const [picking, setPicking] = useState(false);
  const locked = imported || formState.isSubmitting || picking;
  const isValidMnemonic = validateMnemonicFormat(formState.mnemonic);
  const hasFile = formState.blobFilePath !== null;
  const userName = formState.userName.trim();
  const canSubmit =
    (imported || (userName !== "" && isValidMnemonic && hasFile)) &&
    !formState.isSubmitting &&
    !picking;

  const handleSelectFile = async () => {
    if (locked) return;
    setPicking(true);
    try {
      const filePath = await pickBlobFile();

      if (filePath) {
        const fileName = basename(filePath);
        setFormState((s) => ({
          ...s,
          blobFilePath: filePath,
          blobFileName: fileName,
          error: null,
        }));
      }
    } catch (err) {
      setFormState((s) => ({
        ...s,
        error: err instanceof Error ? err.message : t("Error during selection"),
      }));
    } finally {
      setPicking(false);
    }
  };

  const handleSubmit = async () => {
    if (!canSubmit) return;

    setFormState((s) => ({ ...s, isSubmitting: true, error: null }));

    try {
      if (!imported && formState.blobFilePath) {
        await updateSettings.mutateAsync({ userName });
        await importFromMnemonic(formState.mnemonic.trim().toLowerCase());
        await importUserBlobFromFile(formState.blobFilePath);
        setFormState((s) => ({ ...s, mnemonic: "" }));
        setImported(true);
      }
      await onComplete();
    } catch (err) {
      setFormState((s) => ({
        ...s,
        isSubmitting: false,
        error: err instanceof Error ? err.message : t("Error during import"),
      }));
    }
  };

  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("Recovery phrase")}</DialogTitle>
        <DialogDescription>
          {t("Enter your 12-word recovery phrase and import your saved data.")}
        </DialogDescription>
      </DialogHeader>

      <form
        onSubmit={(e) => {
          e.preventDefault();
          void handleSubmit();
        }}
        className="space-y-4"
      >
        <UserNameField
          disabled={locked}
          value={formState.userName}
          onChange={(userName) => setFormState((s) => ({ ...s, userName }))}
        />

        <div className="space-y-2">
          <Label htmlFor="mnemonic">
            {t("Recovery phrase")} <span className="text-destructive">*</span>
          </Label>
          <textarea
            id="mnemonic"
            disabled={locked}
            className="flex min-h-20 w-full rounded-md border border-input bg-background px-3 py-2 text-sm font-mono ring-offset-background placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 disabled:cursor-not-allowed disabled:opacity-50"
            placeholder={t("Enter your 12-word recovery phrase")}
            value={formState.mnemonic}
            onChange={(e) => setFormState((s) => ({ ...s, mnemonic: e.target.value }))}
            aria-invalid={formState.mnemonic.trim().length > 0 && !isValidMnemonic}
            aria-describedby={
              formState.mnemonic.trim().length > 0 && !isValidMnemonic
                ? "mnemonic-error"
                : undefined
            }
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            autoComplete="off"
          />
          {formState.mnemonic.trim().length > 0 && !isValidMnemonic && (
            <p id="mnemonic-error" className="text-xs text-destructive">
              {t("Please enter exactly 12 words separated by spaces.")}
            </p>
          )}
        </div>

        <div className="space-y-2">
          <Label htmlFor="recovery-file">
            {t("Your data")} <span className="text-destructive">*</span>
          </Label>
          <Button
            type="button"
            variant="outline"
            id="recovery-file"
            disabled={locked}
            className="min-w-0 w-full justify-start"
            onClick={handleSelectFile}
          >
            <Upload className="mr-2 size-4" />
            <span className="truncate" title={formState.blobFileName || undefined}>
              {formState.blobFileName || t("Select a .fadogen file")}
            </span>
          </Button>
          {!hasFile && (
            <p className="text-xs text-muted-foreground">
              {t("Select the .fadogen file you saved.")}
            </p>
          )}
        </div>

        <FormError message={formState.error} />

        <DialogFooter className="gap-2">
          <Button type="button" variant="ghost" disabled={locked} onClick={onBack}>
            <ArrowLeft className="mr-2 size-4" />
            {t("Back")}
          </Button>
          <Button type="submit" disabled={!canSubmit}>
            {formState.isSubmitting ? (
              <>
                <Loader2 className="mr-2 size-4 animate-spin" />
                {t("Importing...")}
              </>
            ) : imported ? (
              t("Retry")
            ) : (
              t("Import")
            )}
          </Button>
        </DialogFooter>
      </form>
    </>
  );
}
