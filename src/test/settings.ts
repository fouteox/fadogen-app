import { DEV_MODE, type Settings } from "@/types";

export const SETTINGS: Settings = {
  onboardingCompleted: true,
  phpDefaultVersion: "8.4",
  theme: "system",
  userName: null,
  language: null,
  lastProjectMode: DEV_MODE.NATIVE,
  preferredIde: null,
  minimizeOnStartup: false,
  autostart: false,
  pkiCompleted: true,
  acmeEmail: null,
  modeDataNoticeAcknowledged: false,
};
