import { useState } from "react";
import { ArrowLeft, Loader2, Upload, Globe } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import {
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  importAgeKey,
  importUserBlobFromUrl,
  importUserBlobFromFile,
  pickBlobFile,
} from "@/lib/api";

const AGE_KEY_REGEX = /^AGE-SECRET-KEY-1[A-Z0-9]{58}$/;

function validateAgeKey(key: string): boolean {
  return AGE_KEY_REGEX.test(key.trim().toUpperCase());
}

function isValidHttpsUrl(url: string): boolean {
  if (!url.trim()) return false;
  try {
    const parsed = new URL(url);
    return parsed.protocol === "https:";
  } catch {
    return false;
  }
}

type BlobSource = "url" | "file";

interface FormState {
  privateKey: string;
  blobSource: BlobSource;
  blobUrl: string;
  blobFilePath: string | null;
  blobFileName: string | null;
  isSubmitting: boolean;
  error: string | null;
}

interface ExistingUserStepProps {
  onComplete: () => Promise<void>;
  onBack: () => void;
}

export function ExistingUserStep({ onComplete, onBack }: ExistingUserStepProps) {
  const { t } = useTranslation();
  const [formState, setFormState] = useState<FormState>({
    privateKey: "",
    blobSource: "file",
    blobUrl: "",
    blobFilePath: null,
    blobFileName: null,
    isSubmitting: false,
    error: null,
  });

  const isValidKey = validateAgeKey(formState.privateKey);
  const isValidUrl = isValidHttpsUrl(formState.blobUrl);
  const hasFile = formState.blobFilePath !== null;

  const hasBlobSource =
    formState.blobSource === "url" ? isValidUrl : hasFile;

  const canSubmit = isValidKey && hasBlobSource && !formState.isSubmitting;

  const handleSelectFile = async () => {
    try {
      const filePath = await pickBlobFile();

      if (filePath) {
        const fileName = filePath.split("/").pop() || filePath;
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
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!canSubmit) return;

    setFormState((s) => ({ ...s, isSubmitting: true, error: null }));

    try {
      // 1. Import the private key first (required for decryption)
      await importAgeKey(formState.privateKey.trim());

      // 2. Import blob from URL or file
      if (formState.blobSource === "url") {
        await importUserBlobFromUrl(formState.blobUrl.trim());
      } else if (formState.blobFilePath) {
        await importUserBlobFromFile(formState.blobFilePath);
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
        <DialogTitle>{t("Import your key")}</DialogTitle>
        <DialogDescription>
          {t("Enter your AGE private key and import your saved data.")}
        </DialogDescription>
      </DialogHeader>

      <form onSubmit={handleSubmit} className="space-y-4">
        <div className="space-y-2">
          <label htmlFor="privateKey" className="text-sm font-medium">
            {t("Private key")} <span className="text-destructive">*</span>
          </label>
          <Input
            id="privateKey"
            type="password"
            placeholder="AGE-SECRET-KEY-..."
            value={formState.privateKey}
            onChange={(e) =>
              setFormState((s) => ({ ...s, privateKey: e.target.value }))
            }
            aria-invalid={formState.privateKey.length > 0 && !isValidKey}
            autoComplete="off"
            autoFocus
          />
          {formState.privateKey.length > 0 && !isValidKey && (
            <p className="text-xs text-destructive">
              {t("Invalid format. Key must start with AGE-SECRET-KEY-")}
            </p>
          )}
        </div>

        <div className="space-y-3">
          <label className="text-sm font-medium">
            {t("Your data")} <span className="text-destructive">*</span>
          </label>

          <div className="flex gap-2">
            <Button
              type="button"
              variant={formState.blobSource === "file" ? "default" : "outline"}
              size="sm"
              onClick={() =>
                setFormState((s) => ({ ...s, blobSource: "file", error: null }))
              }
            >
              <Upload className="mr-2 size-4" />
              {t("Local file")}
            </Button>
            <Button
              type="button"
              variant={formState.blobSource === "url" ? "default" : "outline"}
              size="sm"
              onClick={() =>
                setFormState((s) => ({ ...s, blobSource: "url", error: null }))
              }
            >
              <Globe className="mr-2 size-4" />
              {t("Remote URL")}
            </Button>
          </div>

          {formState.blobSource === "file" ? (
            <div className="space-y-2">
              <Button
                type="button"
                variant="outline"
                className="w-full justify-start"
                onClick={handleSelectFile}
              >
                <Upload className="mr-2 size-4" />
                {formState.blobFileName || t("Select a .spin file")}
              </Button>
              {!hasFile && (
                <p className="text-xs text-muted-foreground">
                  {t("Select the .spin file you saved.")}
                </p>
              )}
            </div>
          ) : (
            <div className="space-y-2">
              <Input
                id="blobUrl"
                type="url"
                placeholder="https://raw.githubusercontent.com/..."
                value={formState.blobUrl}
                onChange={(e) =>
                  setFormState((s) => ({ ...s, blobUrl: e.target.value }))
                }
                aria-invalid={formState.blobUrl.length > 0 && !isValidUrl}
              />
              {formState.blobUrl.length > 0 && !isValidUrl && (
                <p className="text-xs text-destructive">
                  {t("Invalid URL. Use an HTTPS URL.")}
                </p>
              )}
            </div>
          )}
        </div>

        {formState.error && (
          <p className="text-sm text-destructive">{formState.error}</p>
        )}

        <DialogFooter className="gap-2 sm:gap-0">
          <Button type="button" variant="ghost" onClick={onBack}>
            <ArrowLeft className="mr-2 size-4" />
            {t("Back")}
          </Button>
          <Button type="submit" disabled={!canSubmit}>
            {formState.isSubmitting ? (
              <>
                <Loader2 className="mr-2 size-4 animate-spin" />
                {t("Importing...")}
              </>
            ) : (
              t("Import")
            )}
          </Button>
        </DialogFooter>
      </form>
    </>
  );
}
