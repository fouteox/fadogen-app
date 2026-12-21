import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, type QueryKey, type UseQueryOptions } from "@tanstack/react-query";
import { Check, Copy } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { ErrorBanner } from "@/components/error-banner";
import { useCopyToClipboard } from "@/hooks/use-copy-to-clipboard";
import { getErrorMessage } from "@/lib/utils";
import type { ServiceCredentials } from "@/types";

/** The query of a block the backend composes. */
type CredentialsQuery<TKey extends QueryKey> = UseQueryOptions<
  ServiceCredentials,
  Error,
  ServiceCredentials,
  TKey
>;

/** Where the dialog's block comes from: written by the page for a service
 *  whose variables never change, or composed by the backend and fetched. */
export type EnvSource<Query> = { variables: string } | { query: Query };

interface EnvVariablesDialogProps<TKey extends QueryKey> {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  serviceName: string;
  env: EnvSource<CredentialsQuery<TKey>>;
  /** What the page adds under the description: a condition the block
   *  relies on that copying it does not meet. */
  note?: string;
}

export function EnvVariablesDialog<TKey extends QueryKey>({
  open,
  onOpenChange,
  serviceName,
  env,
  note,
}: EnvVariablesDialogProps<TKey>) {
  const { t } = useTranslation();

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("Environment Variables")}</DialogTitle>
          <DialogDescription>
            {t("Copy these variables to your .env file for {{service}}.", {
              service: serviceName,
            })}
          </DialogDescription>
        </DialogHeader>

        {note && <p className="text-sm text-muted-foreground">{note}</p>}

        {"query" in env ? <FetchedBlock query={env.query} /> : <Block env={env.variables} />}
      </DialogContent>
    </Dialog>
  );
}

/**
 * The block the backend composes. The portal renders the dialog's content
 * only while the dialog is open, so the query runs on opening and never for a
 * closed dialog.
 */
function FetchedBlock<TKey extends QueryKey>({ query }: { query: CredentialsQuery<TKey> }) {
  const { t } = useTranslation();
  const block = useQuery(query);

  if (block.isLoading) return <Block loading />;
  // A refetch that fails keeps the last block in the cache: it may name a
  // port or a service that no longer holds, so the error replaces it.
  if (block.isError) {
    return <Block error={getErrorMessage(block.error, t("Something went wrong"))} />;
  }
  return <Block env={block.data?.envString} />;
}

/** A block to copy, or what stands in its place: its loading, or the error
 *  that leaves nothing to copy. */
function Block({ env, error, loading }: { env?: string; error?: string; loading?: boolean }) {
  const { t } = useTranslation();
  const { hasCopied, copy, reset } = useCopyToClipboard();
  useEffect(() => reset(), [env, reset]);

  return (
    <>
      {loading ? (
        <Skeleton className="h-32 w-full" />
      ) : error ? (
        <ErrorBanner error={error} />
      ) : env ? (
        <pre className="rounded-md bg-muted p-4 text-sm font-mono overflow-x-auto whitespace-pre">
          {env}
        </pre>
      ) : null}

      <DialogFooter>
        <Button onClick={() => env && copy(env)} disabled={loading || !env}>
          {hasCopied ? (
            <>
              <Check className="size-4 text-success" />
              {t("Copied")}
            </>
          ) : (
            <>
              <Copy className="size-4" />
              {t("Copy")}
            </>
          )}
        </Button>
      </DialogFooter>
    </>
  );
}
