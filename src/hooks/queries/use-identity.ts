import { useQuery } from "@tanstack/react-query";
import { identityQueries } from "@/lib/queries/identity";

export function usePublicKey() {
  return useQuery(identityQueries.publicKey());
}
