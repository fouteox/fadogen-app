import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation } from "@tanstack/react-query";
import { FolderPlus } from "lucide-react";
import { toast } from "sonner";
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
import { Label } from "@/components/ui/label";
import { ErrorBanner } from "@/components/error-banner";
import { GlassIconButton } from "@/components/glass-icon-button";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { garageApi } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";

/**
 * The gesture that creates a bucket on the native Garage and grants it to
 * the key of the page's block. Replaying it on an existing bucket is not an
 * error, and a refused name or a failure of Garage reads in its dialog.
 */
export function CreateGarageBucketButton() {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const create = useMutation({
    mutationFn: (bucket: string) => garageApi.createBucket(bucket),
    onSuccess: (_, bucket) => {
      setOpen(false);
      toast.success(t("Bucket {{name}} is ready", { name: bucket }));
    },
  });

  useDialogReset(open, () => {
    setName("");
    create.reset();
  });
  const handleClose = useGuardedDialogClose(create.isPending, setOpen);

  return (
    <>
      <GlassIconButton onClick={() => setOpen(true)} title={t("Create bucket")}>
        <FolderPlus className="size-4" />
      </GlassIconButton>
      <Dialog open={open} onOpenChange={(next) => (next ? setOpen(true) : handleClose())}>
        <DialogContent showCloseButton={false}>
          <DialogHeader>
            <DialogTitle>{t("Create bucket")}</DialogTitle>
            <DialogDescription>
              {t(
                "Creates the bucket and gives the key of the environment variables read, write and owner rights on it. A bucket that already exists keeps its content.",
              )}
            </DialogDescription>
          </DialogHeader>

          <form
            className="space-y-4"
            onSubmit={(e) => {
              e.preventDefault();
              if (!create.isPending && name.trim()) create.mutate(name.trim());
            }}
          >
            <div className="space-y-2">
              <Label htmlFor="garage-bucket-name">{t("Bucket name")}</Label>
              <Input
                id="garage-bucket-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="your-bucket-name"
                autoComplete="off"
                autoCapitalize="off"
                spellCheck={false}
                disabled={create.isPending}
              />
            </div>

            <ErrorBanner
              error={create.error ? getErrorMessage(create.error, t("Something went wrong")) : null}
            />

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                onClick={handleClose}
                disabled={create.isPending}
              >
                {t("Cancel")}
              </Button>
              <Button type="submit" disabled={create.isPending || name.trim() === ""}>
                {t("Create")}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </>
  );
}
