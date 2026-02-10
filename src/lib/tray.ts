import i18n from "i18next";
import { Menu } from "@tauri-apps/api/menu";
import { TrayIcon } from "@tauri-apps/api/tray";

export async function updateTrayMenu(): Promise<void> {
  const tray = await TrayIcon.getById("main");
  if (!tray) return;

  const menu = await Menu.new({
    items: [
      { id: "show", text: i18n.t("Show") },
      { id: "quit", text: i18n.t("Quit") },
    ],
  });
  await tray.setMenu(menu);
  await tray.setVisible(true);
}
