import { useId, useLayoutEffect, useRef, useState } from "react";
import { emit } from "@tauri-apps/api/event";
import { flushSync } from "react-dom";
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
import { manualProcessEdit, manualProcessIssue, type ProcessDraft } from "@/lib/manual-process";
import { isLinux } from "@/lib/platform";
import { getErrorMessage } from "@/lib/utils";

type Editor =
  | { kind: "form"; original?: ManualProcess; draft: ProcessDraft }
  | { kind: "remove"; name: string };

function formEditor(original?: ManualProcess): Editor {
  return {
    kind: "form",
    original,
    draft: {
      name: original?.name ?? "",
      command: original?.command ?? "",
      port: original?.port?.toString() ?? "",
      serves_domain: original?.serves_domain ?? false,
    },
  };
}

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
  const [editor, setEditor] = useState<Editor | undefined>(addingFirst ? formEditor() : undefined);
  const trigger = useRef<HTMLButtonElement>(null);
  const addButton = useRef<HTMLButtonElement>(null);
  const open = (button: HTMLButtonElement, next: Editor) => {
    trigger.current = button;
    setEditor(next);
  };
  useLayoutEffect(() => {
    if (!editor && trigger.current) {
      const target = trigger.current.isConnected ? trigger.current : addButton.current;
      target?.focus();
      trigger.current = null;
    }
  }, [editor]);
  // Keep inputs outside their labels. WebKitGTK can exit when Orca
  // inspects a nested text field in the process dialog.
  const fieldId = useId();
  const errorId = useId();
  const portErrorId = useId();
  const editFailure = useRef<HTMLParagraphElement>(null);
  useLayoutEffect(() => {
    // The disabled submit button can lose focus before a write fails.
    if (edit.error && document.activeElement === document.body) editFailure.current?.focus();
  }, [edit.error]);
  const [submitted, setSubmitted] = useState(false);
  const close = () => {
    setSubmitted(false);
    setEditor(undefined);
    edit.reset();
    if (addingFirst) onDismiss?.();
  };
  const failure = edit.error ?? list.error ?? action.error;
  const form =
    editor?.kind === "form"
      ? manualProcessEdit(editor.draft, editor.original, views.isSuccess ? views.data : undefined)
      : undefined;
  const issue = form && manualProcessIssue(form);
  // Orca may skip a changed description, even when focus returns from Save.
  // On Linux the inline error and ATK share the full instruction.
  const portError = submitted && issue?.field === "port";
  const nativePortError = portError && isLinux();
  const portInstruction = t("Enter a whole number from 1 to 65535.");
  const validation = (field: string) => {
    if (!submitted || issue?.field !== field) return {};
    if (field === "port" && nativePortError) {
      return { "aria-invalid": true, "aria-errormessage": portErrorId };
    }
    return { "aria-invalid": true, "aria-describedby": field === "port" ? portErrorId : errorId };
  };
  const update = (patch: Partial<ProcessDraft>) => {
    if (editor?.kind !== "form") return;
    setEditor({ ...editor, draft: { ...editor.draft, ...patch } });
  };
  return (
    <section className="space-y-3">
      <div hidden={!!editor} className="space-y-3">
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
              aria-label={t("Edit {{name}}", entry)}
              onClick={(event) => open(event.currentTarget, formEditor(entry))}
            >
              {t("Edit")}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              aria-label={`${t("Remove")} ${entry.name}`}
              onClick={(event) => open(event.currentTarget, { kind: "remove", name: entry.name })}
            >
              {t("Remove")}
            </Button>
          </div>
        ))}
        <Button
          ref={addButton}
          size="sm"
          variant="outline"
          onClick={(event) => open(event.currentTarget, formEditor())}
        >
          {t("Add process")}
        </Button>
      </div>
      {editor?.kind === "remove" && (
        <div className="space-y-2 rounded-md border p-3">
          <p className="wrap-anywhere">{t("Stop and remove {{name}}?", { name: editor.name })}</p>
          <Button
            size="sm"
            disabled={edit.isPending}
            variant="destructive"
            onClick={() => edit.mutate({ remove: editor.name }, { onSuccess: close })}
          >
            {edit.isPending ? t("Removing...") : t("Confirm removal")}
          </Button>
          <Button autoFocus size="sm" variant="ghost" disabled={edit.isPending} onClick={close}>
            {t("Cancel")}
          </Button>
        </div>
      )}
      {editor?.kind === "form" && form && (
        <form
          className="space-y-3 rounded-md border p-3 text-sm"
          noValidate
          onSubmit={(event) => {
            event.preventDefault();
            if (edit.isPending || form.unchanged) return;
            if (issue) {
              // Screen readers need the description in the DOM before focus moves.
              flushSync(() => setSubmitted(true));
              event.currentTarget
                .querySelector<HTMLInputElement>(`[name="${issue.field}"]`)
                ?.focus();
              if (issue.field === "port" && isLinux()) {
                void emit("process:invalid-port", portInstruction).catch(() => {
                  // The inline error remains available if the native event fails.
                });
              }
              return;
            }
            edit.mutate(
              {
                previous: editor.original?.name ?? null,
                process: form.process,
              },
              { onSuccess: close },
            );
          }}
        >
          <fieldset disabled={edit.isPending} className="space-y-3">
            <div>
              <label className="block" htmlFor={`${fieldId}-name`}>
                {t("Process name")}
              </label>
              <Input
                id={`${fieldId}-name`}
                name="name"
                autoFocus
                {...validation("name")}
                aria-required="true"
                value={editor.draft.name}
                onChange={(event) => update({ name: event.target.value })}
              />
            </div>
            <div>
              <label className="block" htmlFor={`${fieldId}-command`}>
                {t("Command")}
              </label>
              <Input
                id={`${fieldId}-command`}
                name="command"
                {...validation("command")}
                aria-required="true"
                value={editor.draft.command}
                onChange={(event) => update({ command: event.target.value })}
                placeholder="npm run dev"
              />
            </div>
            <div>
              <label className="block" htmlFor={`${fieldId}-port`}>
                {t("Port")}
                {!nativePortError && <span className="text-muted-foreground"> · 1-65535</span>}
              </label>
              <Input
                id={`${fieldId}-port`}
                name="port"
                inputMode="numeric"
                {...validation("port")}
                value={editor.draft.port}
                aria-required={editor.draft.serves_domain}
                onChange={(event) => update({ port: event.target.value })}
              />
              {portError && (
                <p id={portErrorId} className="text-sm text-destructive">
                  {nativePortError
                    ? portInstruction
                    : t("Enter a whole number in the indicated range.")}
                </p>
              )}
            </div>
            <div className="flex items-center gap-2">
              <input
                id={`${fieldId}-domain`}
                name="domain"
                type="checkbox"
                checked={editor.draft.serves_domain}
                onChange={(event) => update({ serves_domain: event.target.checked })}
              />
              <label className="flex-1" htmlFor={`${fieldId}-domain`}>
                {t("Serve on the project domain")}
              </label>
            </div>
          </fieldset>
          {/* Orca announces updates to an existing alert on WebKitGTK. */}
          <p
            id={errorId}
            role="alert"
            aria-atomic="true"
            className="text-sm text-destructive empty:absolute"
          >
            {submitted &&
              issue &&
              issue.field !== "port" &&
              (issue.reason === "required"
                ? t("This field is required.")
                : t("Use a process name without control characters or the dev: prefix."))}
          </p>
          {form.stopsProcess && (
            <p role="status" className="text-sm text-warning">
              {editor.original?.serves_domain
                ? t("Saving stops this server. The project domain may become unavailable.")
                : t("Saving stops this process. Start it again to apply your changes.")}
            </p>
          )}
          <Button size="sm" type="submit" disabled={edit.isPending || form.unchanged}>
            {edit.isPending ? t("Saving...") : form.stopsProcess ? t("Save and stop") : t("Save")}
          </Button>
          <Button size="sm" type="button" variant="ghost" disabled={edit.isPending} onClick={close}>
            {t("Cancel")}
          </Button>
        </form>
      )}
      {failure && (
        <p ref={editFailure} tabIndex={-1} role="alert" className="text-sm text-destructive">
          {getErrorMessage(failure, t("An error occurred. Please try again."))}
        </p>
      )}
    </section>
  );
}
