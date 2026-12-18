import { useState } from "react";
import { useIsMutating, useMutation, useMutationState } from "@tanstack/react-query";
import { configureSiteDeploymentKey } from "@/lib/api";

const serverKey = (teamId: string, serverId: string) => ["deployment-key", teamId, serverId];

// SSH writes share one server slot. Their results belong only to the targeted site.
export function useInstallingDeploymentKey(teamId: string, serverId: string) {
  return useIsMutating({ mutationKey: serverKey(teamId, serverId) }) > 0;
}

export function useDeploymentKey(teamId: string, serverId: string, siteId: string) {
  const mutationKey = [...serverKey(teamId, serverId), siteId];
  const [publicKey, setPublicKey] = useState("");
  const [dismissed, setDismissed] = useState<number>();
  const { mutate } = useMutation({
    mutationKey,
    mutationFn: () => configureSiteDeploymentKey(serverId, siteId, publicKey.trim()),
    onSuccess: () => setPublicKey(""),
  });
  const result = useMutationState({
    filters: { mutationKey },
    select: ({ mutationId, state }) => ({ mutationId, status: state.status, error: state.error }),
  }).at(-1);
  return {
    publicKey,
    edit: (value: string) => {
      setDismissed(result?.mutationId);
      setPublicKey(value);
    },
    install: () => mutate(),
    result: result?.mutationId === dismissed ? undefined : result,
  };
}
