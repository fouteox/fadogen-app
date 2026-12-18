import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import type { ManualProcess } from "@/bindings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  useEditProcess,
  useManualProcesses,
  useProcessAction,
  useProjectProcesses,
} from "@/hooks/queries/use-projects";
import { parsePort } from "@/lib/port-input";
import { getErrorMessage } from "@/lib/utils";

type Editor = { kind: "form"; original?: ManualProcess } | { kind: "remove"; name: string };

export function ManualProcesses({
  id,
  add = false,
  onDismiss,
}: {
  id: string;
  add?: boolean;
  onDismiss?: () => void;
}) {
  const { t } = useTranslation();
  const list = useManualProcesses(id);
  const views = useProjectProcesses(id);
  const action = useProcessAction(id);
  const edit = useEditProcess(id);
  // A save can refresh the list before its completion callback dismisses the form.
  const [addingFirst] = useState(add);
  const [editor, setEditor] = useState<Editor | undefined>(
    addingFirst ? { kind: "form" } : undefined,
  );
  const errorId = useId();
  const [invalid, setInvalid] = useState<{ field: string; message: string }>();
  const validation = (field: string) =>
    invalid?.field === field ? { "aria-invalid": true, "aria-describedby": errorId } : {};
  const close = () => {
    setInvalid(undefined);
    setEditor(undefined);
    edit.reset();
    if (addingFirst) onDismiss?.();
  };
  const failure = list.error ?? action.error ?? edit.error;
  const original = editor?.kind === "form" ? editor.original : undefined;
  return (
    <section className="space-y-3">
      {list.data?.map((entry) => (
        <div
          key={entry.name}
          role="group"
          aria-label={entry.name}
          className="flex flex-wrap items-center gap-2 wrap-anywhere"
        >
          <div className="min-w-0 flex-1">
            <p className="text-sm font-medium">
              {entry.name}{" "}
              {entry.port && <span className="text-muted-foreground">:{entry.port}</span>}
            </p>
            <code className="block truncate text-xs">{entry.command}</code>
            {entry.serves_domain && (
              <p className="text-xs text-muted-foreground">{t("Project domain")}</p>
            )}
          </div>
          {!views.data?.some(({ name }) => name === entry.name) && (
            <Button
              size="sm"
              variant="outline"
              disabled={action.isPending || edit.isPending}
              onClick={() => action.mutate({ start: true, name: entry.name })}
            >
              {t("Start")}
            </Button>
          )}
          <Button
            size="sm"
            variant="ghost"
            disabled={!!editor}
            aria-label={t("Edit {{name}}", entry)}
            onClick={() => setEditor({ kind: "form", original: entry })}
          >
            {t("Edit")}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={!!editor}
            aria-label={t("Remove {{name}}", entry)}
            onClick={() => setEditor({ kind: "remove", name: entry.name })}
          >
            {t("Remove")}
          </Button>
        </div>
      ))}
      {!editor && (
        <Button size="sm" variant="outline" onClick={() => setEditor({ kind: "form" })}>
          {t("Add process")}
        </Button>
      )}
      {editor?.kind === "remove" && (
        <div className="space-y-2 rounded-md border p-3">
          <p>{t("Stop and remove {{name}}?", { name: editor.name })}</p>
          <Button
            size="sm"
            disabled={edit.isPending}
            variant="destructive"
            onClick={() => edit.mutate({ remove: editor.name }, { onSuccess: close })}
          >
            {t("Confirm removal")}
          </Button>
          <Button size="sm" variant="ghost" disabled={edit.isPending} onClick={close}>
            {t("Cancel")}
          </Button>
        </div>
      )}
      {editor?.kind === "form" && (
        <form
          className="space-y-3 rounded-md border p-3 text-sm"
          noValidate
          onChange={() => setInvalid(undefined)}
          onSubmit={(event) => {
            event.preventDefault();
            if (edit.isPending) return;
            const form = new FormData(event.currentTarget);
            const name = String(form.get("name")).trim();
            const command = String(form.get("command")).trim();
            const input = String(form.get("port"));
            const port = parsePort(input);
            const serves_domain = form.has("domain");
            function reject(field: string, message: string) {
              setInvalid({ field, message });
              event.currentTarget.querySelector<HTMLInputElement>(`[name="${field}"]`)?.focus();
            }
            if (!name) return reject("name", t("This field is required."));
            if (name.startsWith("dev:") || /\p{Cc}/u.test(name))
              return reject(
                "name",
                t("Use a process name without control characters or the dev: prefix."),
              );
            if (!command) return reject("command", t("This field is required."));
            if ((input || serves_domain) && port === null)
              return reject("port", t("Enter a port between 1 and 65535."));
            edit.mutate(
              {
                previous: original?.name ?? null,
                process: { name, command, port, serves_domain },
              },
              { onSuccess: close },
            );
          }}
        >
          <fieldset disabled={edit.isPending} className="space-y-3">
            <label className="block">
              {t("Process name")}
              <Input name="name" {...validation("name")} required defaultValue={original?.name} />
            </label>
            <label className="block">
              {t("Command")}
              <Input
                name="command"
                {...validation("command")}
                required
                defaultValue={original?.command}
                placeholder="npm run dev"
              />
            </label>
            <label className="block">
              {t("Port")}
              <Input
                name="port"
                inputMode="numeric"
                {...validation("port")}
                defaultValue={original?.port ?? ""}
              />
            </label>
            <label className="flex items-center gap-2">
              <input name="domain" type="checkbox" defaultChecked={original?.serves_domain} />
              {t("Serve on the project domain")}
            </label>
          </fieldset>
          {invalid && (
            <p id={errorId} role="alert" className="text-sm text-destructive">
              {invalid.message}
            </p>
          )}
          <Button size="sm" type="submit" disabled={edit.isPending}>
            {t("Save")}
          </Button>
          <Button size="sm" type="button" variant="ghost" disabled={edit.isPending} onClick={close}>
            {t("Cancel")}
          </Button>
        </form>
      )}
      {failure && (
        <p role="alert" className="text-sm text-destructive">
          {getErrorMessage(failure, t("An error occurred. Please try again."))}
        </p>
      )}
    </section>
  );
}
