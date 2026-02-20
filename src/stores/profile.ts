import { error } from "@tauri-apps/plugin-log";
import { create } from "zustand";
import { hasGitHubToken } from "@/lib/api";
import { createEventListener } from "@/lib/store-events";
import { PERSONAL_BLOB_UPDATED } from "@/lib/tauri-events";

interface ProfileState {
  githubConnected: boolean;
  initialize: () => Promise<void>;
  cleanup: () => void;
  setGithubConnected: (value: boolean) => void;
}

export const useProfileStore = create<ProfileState>()((set) => {
  const refreshGithubStatus = async () => {
    try {
      const connected = await hasGitHubToken();
      set({ githubConnected: connected });
    } catch (err) {
      void error(`Failed to check GitHub token: ${err}`);
      set({ githubConnected: false });
    }
  };

  const onPersonalBlobUpdated = createEventListener<void>(
    PERSONAL_BLOB_UPDATED,
    () => {
      void refreshGithubStatus();
    },
  );

  return {
    githubConnected: false,

    initialize: async () => {
      await refreshGithubStatus();
      await onPersonalBlobUpdated.setup();
    },

    cleanup: () => {
      onPersonalBlobUpdated.cleanup();
    },

    setGithubConnected: (value: boolean) => {
      set({ githubConnected: value });
    },
  };
});
