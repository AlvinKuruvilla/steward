/**
 * An account's face: an author, or the owner standing in for a repository.
 *
 * The URL is looked up rather than guessed: `github.com/<login>.png` covers
 * people and not GitHub Apps, whose login carries a `[bot]` suffix that belongs
 * to no account -- and `github-actions` has no user page at all. Initials when
 * the account is gone or the lookup fails.
 */
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";

import { getAvatar } from "@/api";

export function Avatar({
  login,
  size = 20,
}: {
  login: string | null;
  size?: number;
}) {
  const [broken, setBroken] = useState(false);
  const avatar = useQuery({
    queryKey: ["avatar", login],
    queryFn: () => getAvatar(login!),
    enabled: login !== null,
    // An avatar rarely changes, so one lookup lasts until the app closes.
    staleTime: Infinity,
    gcTime: Infinity,
    retry: false,
  });

  if (!login || broken || avatar.isError || !avatar.data) {
    return (
      <span
        aria-hidden
        className="inline-flex shrink-0 items-center justify-center rounded-full bg-muted text-[9px] font-medium text-muted-foreground"
        style={{ width: size, height: size }}
      >
        {(login ?? "?").slice(0, 1).toUpperCase()}
      </span>
    );
  }

  return (
    <img
      src={avatar.data}
      alt=""
      width={size}
      height={size}
      loading="lazy"
      onError={() => setBroken(true)}
      className="shrink-0 rounded-full bg-muted ring-1 ring-black/5"
    />
  );
}
