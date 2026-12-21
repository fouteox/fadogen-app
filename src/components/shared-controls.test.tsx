import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { z } from "zod/v4";
import { renderWithProviders } from "@/test/render";
import { chooseOption } from "@/test/select";
import { useAppForm } from "@/hooks/form";
import { FieldGroup, FieldSet } from "./ui/field";
import {
  Dialog,
  DialogContent,
  DialogTrigger,
  DialogTitle,
  DialogClose,
  DialogFooter,
} from "./ui/dialog";
import {
  DropdownMenu,
  DropdownMenuTrigger,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuLabel,
  DropdownMenuCheckboxItem,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSub,
  DropdownMenuSubTrigger,
  DropdownMenuSubContent,
  DropdownMenuItem,
} from "./ui/dropdown-menu";
afterEach(() => clearMocks());
const button = (name: string) => screen.getByRole("button", { name });
test("shared dialog opens from its trigger and closes by both explicit controls", async () => {
  mockCommands();
  await renderWithProviders(
    <Dialog>
      <DialogTrigger>Open</DialogTrigger>
      <DialogContent showCloseButton={false}>
        <DialogTitle>Example</DialogTitle>
        <DialogClose>Cancel</DialogClose>
        <DialogFooter showCloseButton />
      </DialogContent>
    </Dialog>,
  );
  for (const label of ["Cancel", "Close"]) {
    fireEvent.click(button("Open"));
    await screen.findByRole("dialog");
    fireEvent.click(button(label));
    await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  }
});
test("shared switch and invalid select keep their descriptions through a form submission", async () => {
  mockCommands();
  const saved: unknown[] = [];
  function Sample() {
    const form = useAppForm({
      defaultValues: { choice: "", flag: false },
      onSubmit: ({ value }) => {
        saved.push(value);
      },
    });
    return (
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void form.handleSubmit();
        }}
      >
        <form.AppForm>
          <FieldSet>
            <FieldGroup>
              <form.AppField
                name="choice"
                validators={{ onSubmit: z.string().min(1, "Choose one") }}
                children={(field) => (
                  <field.SelectField label="Choice" options={[{ value: "demo", label: "Demo" }]} />
                )}
              />
              <form.AppField
                name="flag"
                children={(field) => <field.SwitchField label="Enable" description="Details" />}
              />
              <form.DialogActions onCancel={() => {}} label="Submit" loadingLabel="Pending" />
            </FieldGroup>
          </FieldSet>
        </form.AppForm>
      </form>
    );
  }
  await renderWithProviders(<Sample />);
  fireEvent.click(button("Submit"));
  const alert = await screen.findByRole("alert");
  expect(screen.getByRole("combobox", { name: "Choice" }).getAttribute("aria-describedby")).toBe(
    alert.id,
  );
  expect(saved.length).toBe(0);
  await chooseOption("Choice", /Demo/);
  const flag = screen.getByRole("switch", { name: "Enable" });
  expect(flag.getAttribute("aria-describedby")).toBe(screen.getByText("Details").id);
  fireEvent.click(flag);
  fireEvent.click(button("Submit"));
  await waitFor(() => expect(saved).toEqual([{ choice: "demo", flag: true }]));
});
test("shared menu groups commit checkbox, radio and nested item changes", async () => {
  mockCommands();
  const actions: unknown[] = [];
  await renderWithProviders(
    <DropdownMenu>
      <DropdownMenuTrigger>Options</DropdownMenuTrigger>
      <DropdownMenuContent>
        <DropdownMenuGroup>
          <DropdownMenuLabel>Example</DropdownMenuLabel>
          <DropdownMenuCheckboxItem closeOnClick={false} onCheckedChange={(v) => actions.push(v)}>
            Visible
          </DropdownMenuCheckboxItem>
        </DropdownMenuGroup>
        <DropdownMenuRadioGroup onValueChange={(v) => actions.push(v)}>
          <DropdownMenuRadioItem value="a" closeOnClick={false}>
            First
          </DropdownMenuRadioItem>
        </DropdownMenuRadioGroup>
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>More</DropdownMenuSubTrigger>
          <DropdownMenuSubContent>
            <DropdownMenuItem onClick={() => actions.push("nested")}>Nested</DropdownMenuItem>
          </DropdownMenuSubContent>
        </DropdownMenuSub>
      </DropdownMenuContent>
    </DropdownMenu>,
  );
  fireEvent.keyDown(button("Options"), { key: "ArrowDown" });
  await screen.findByText("Example");
  fireEvent.click(screen.getByRole("menuitemcheckbox", { name: "Visible" }));
  fireEvent.click(screen.getByRole("menuitemradio", { name: "First" }));
  fireEvent.keyDown(screen.getByRole("menuitem", { name: "More" }), { key: "ArrowRight" });
  fireEvent.click(await screen.findByRole("menuitem", { name: "Nested" }));
  expect(actions).toEqual([true, "a", "nested"]);
});
