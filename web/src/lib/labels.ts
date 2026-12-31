import { useQuery } from "@tanstack/react-query";

import { getLabelColours } from "@/api";

/**
 * The repository's label colours, name to hex.
 *
 * Every inbox row and the pull request page call this. The query key is the
 * owner and name, so callers for the same repository share one request.
 */
export function useLabels(
  owner: string,
  name: string,
): Record<string, string> | undefined {
  const { data } = useQuery({
    queryKey: ["labels", owner, name],
    // Kept until the app closes, because nothing else remembers them.
    staleTime: Infinity,
    gcTime: Infinity,
    queryFn: () => getLabelColours(owner, name),
  });
  return data;
}
