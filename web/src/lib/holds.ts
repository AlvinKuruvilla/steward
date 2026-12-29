/** Placing and removing holds, and the words the interface uses for them. */

import { useMutation, useQueryClient } from "@tanstack/react-query";

import { put, remove, since, type Held, type Standing, type Until } from "@/api";

/** Whether a pull request is set aside now. A lifted hold sets nothing aside. */
export function onHold({ hold }: Standing): boolean {
  return Boolean(hold && !hold.lifted_at);
}

export function waitingFor(until: Until): string {
  switch (until.kind) {
    case "version":
      return `until ${until.version} is tagged`;
    case "pull":
      return `until #${until.number} is merged or closed`;
    case "reply":
      return `until ${until.login} replies`;
  }
}

const reactions: Record<string, string> = {
  THUMBS_UP: "👍",
  THUMBS_DOWN: "👎",
  LAUGH: "😄",
  HOORAY: "🎉",
  CONFUSED: "😕",
  HEART: "❤️",
  ROCKET: "🚀",
  EYES: "👀",
};

/** What lifted a hold, or `null` while it stands. */
export function liftedBy({ until, lifted_at, lifted_by }: Held): string | null {
  if (!lifted_at || !lifted_by) return null;
  const ago = `${since(lifted_at)} ago`;
  switch (until.kind) {
    case "version":
      return `${lifted_by} tagged ${ago}`;
    case "pull":
      return lifted_by === "MERGED"
        ? `#${until.number} merged ${ago}`
        : `#${until.number} closed without merging ${ago}`;
    case "reply":
      if (lifted_by === "comment") return `${until.login} commented ${ago}`;
      if (lifted_by === "review") return `${until.login} reviewed ${ago}`;
      return `${until.login} reacted ${reactions[lifted_by] ?? lifted_by} ${ago}`;
  }
}

/** Place and remove the hold on one pull request. */
export function useHold(owner: string, name: string, number: number) {
  const client = useQueryClient();
  const path = `/api/repositories/${owner}/${name}/pulls/${number}/hold`;
  // The inbox and the pull request's page each show the hold.
  const onSuccess = () =>
    Promise.all([
      client.invalidateQueries({ queryKey: ["pulls", owner, name] }),
      client.invalidateQueries({
        queryKey: ["pull", owner, name, String(number)],
      }),
    ]);
  return {
    place: useMutation({
      mutationFn: (until: Until) => put<Held>(path, { until }),
      onSuccess,
    }),
    clear: useMutation({ mutationFn: () => remove(path), onSuccess }),
  };
}
