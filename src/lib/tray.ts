import i18n from "i18next";
import { emit } from "@tauri-apps/api/event";
import { Menu } from "@tauri-apps/api/menu";
import { TrayIcon } from "@tauri-apps/api/tray";
import { isMacOS } from "@/lib/platform";

export async function updateTrayMenu(): Promise<void> {
  const show = i18n.t("Show");
  const quit = i18n.t("Quit");
  if (isMacOS()) return emit("tray-labels", { show, quit });

  const tray = await TrayIcon.getById("main");
  if (!tray) return;

  const menu = await Menu.new({
    items: [
      { id: "show", text: show },
      { id: "quit", text: quit },
    ],
  });
  await tray.setMenu(menu);
  await tray.setVisible(true);
}
