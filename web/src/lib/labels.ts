import { useQuery } from "@tanstack/react-query";

import { get } from "@/api";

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
    staleTime: Infinity,
    queryFn: () =>
      get<Record<string, string>>(`/api/repositories/${owner}/${name}/labels`),
  });
  return data;
}
