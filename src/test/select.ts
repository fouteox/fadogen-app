import { act, fireEvent, screen, waitFor } from "@testing-library/react";

/** Open Base UI with the keyboard, then commit the option with the pointer. */
export async function chooseOption(name: string, label: RegExp) {
  const trigger = screen.getByRole("combobox", { name });
  await act(async () => {
    fireEvent.keyDown(trigger, { key: "ArrowDown" });
  });
  const option = await screen.findByRole("option", { name: label });
  await act(async () => {
    fireEvent.pointerDown(option, { pointerType: "mouse" });
    fireEvent.click(option);
  });
  await waitFor(() => {
    if (trigger.getAttribute("aria-expanded") === "true") throw new Error("Still open");
  });
}
