import { useState } from "react";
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
import { getErrorMessage } from "@/lib/utils";

type Editor = { kind: "form"; original?: ManualProcess } | { kind: "remove"; name: string };

export function ManualProcesses({ id }: { id: string }) {
  const { t } = useTranslation();
  const list = useManualProcesses(id);
  const views = useProjectProcesses(id);
  const action = useProcessAction(id);
  const edit = useEditProcess(id);
  const [editor, setEditor] = useState<Editor>();
  const close = () => {
    setEditor(undefined);
    edit.reset();
  };
  const failure = list.error ?? action.error ?? edit.error;
  const original = editor?.kind === "form" ? editor.original : undefined;
  return (
    <section className="space-y-3">
      {list.data?.map((entry) => (
        <div key={entry.name} className="flex flex-wrap items-center gap-2">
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
              disabled={action.isPending}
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
          onSubmit={(event) => {
            event.preventDefault();
            const form = new FormData(event.currentTarget);
            const port = form.get("port");
            edit.mutate(
              {
                previous: original?.name ?? null,
                process: {
                  name: String(form.get("name")).trim(),
                  command: String(form.get("command")).trim(),
                  port: port ? Number(port) : null,
                  serves_domain: form.has("domain"),
                },
              },
              { onSuccess: close },
            );
          }}
        >
          <label className="block">
            {t("Process name")}
            <Input name="name" required defaultValue={original?.name} />
          </label>
          <label className="block">
            {t("Command")}
            <Input
              name="command"
              required
              defaultValue={original?.command}
              placeholder="npm run dev"
            />
          </label>
          <label className="block">
            {t("Port")}
            <Input
              name="port"
              type="number"
              min={1}
              max={65535}
              defaultValue={original?.port ?? ""}
            />
          </label>
          <label className="flex items-center gap-2">
            <input name="domain" type="checkbox" defaultChecked={original?.serves_domain} />
            {t("Serve on the project domain")}
          </label>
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
