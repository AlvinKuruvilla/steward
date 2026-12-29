import {
  CircleDot,
  Eye,
  GitCommitHorizontal,
  GitMerge,
  GitPullRequestClosed,
  GitPullRequestDraft,
  Link2,
  MessageSquare,
  Pencil,
  RotateCcw,
  Tag,
  Upload,
  UserRound,
  type LucideIcon,
} from "lucide-react";
import type { ReactNode } from "react";

import { since, type Episode, type Moment } from "@/api";
import { Avatar } from "@/components/avatar";
import { StateMark } from "@/components/state-mark";

/** Consecutive events of one kind by one account, shown as one line. */
interface Run {
  kind: string;
  moments: Moment[];
}

type Entry = { run: Run } | { episode: Episode };

/** Kinds that repeat in bursts. Others keep a line each. */
const GROUPED = new Set([
  "commit",
  "force_pushed",
  "comment",
  "labeled",
  "unlabeled",
  "cross_referenced",
]);

const icons: Record<string, LucideIcon> = {
  comment: MessageSquare,
  commit: GitCommitHorizontal,
  force_pushed: Upload,
  labeled: Tag,
  unlabeled: Tag,
  cross_referenced: Link2,
  renamed: Pencil,
  review_requested: Eye,
  review_request_removed: Eye,
  review_dismissed: Eye,
  ready_for_review: CircleDot,
  convert_to_draft: GitPullRequestDraft,
  merged: GitMerge,
  closed: GitPullRequestClosed,
  reopened: RotateCcw,
  assigned: UserRound,
  unassigned: UserRound,
};

/**
 * A pull request's events in words, with each state change placed after the
 * event that caused it.
 */
export function Timeline({
  events,
  episodes,
  commitUrl,
}: {
  events: Moment[];
  episodes: Episode[];
  commitUrl: (oid: string) => string;
}) {
  return (
    <ol className="relative flex flex-col before:absolute before:inset-y-3 before:left-[11px] before:w-px before:bg-border">
      {entries(events, episodes).map((entry, index) =>
        "episode" in entry ? (
          <li key={index} className="relative flex items-center gap-3 py-2">
            <span className="z-10 flex w-6 shrink-0 justify-center bg-background py-1">
              <span className="size-2 rounded-full bg-foreground" />
            </span>
            <StateMark
              state={entry.episode.state}
              blockedOn={entry.episode.blocked_on}
              derivation={entry.episode.derivation}
            />
            <span className="h-px flex-1 bg-border" />
            <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
              {entry.episode.end
                ? `for ${since(entry.episode.start, entry.episode.end)}`
                : `${since(entry.episode.start)} so far`}
            </span>
          </li>
        ) : (
          <Line key={index} run={entry.run} commitUrl={commitUrl} />
        ),
      )}
    </ol>
  );
}

function Line({
  run,
  commitUrl,
}: {
  run: Run;
  commitUrl: (oid: string) => string;
}) {
  const last = run.moments[run.moments.length - 1];
  const spoken =
    (run.kind === "comment" || run.kind === "review" || run.kind === "opened") &&
    !last.actor_is_bot;
  const Icon = icons[run.kind] ?? CircleDot;

  return (
    <li
      className={`relative flex items-start gap-3 ${spoken ? "py-2.5" : "py-1.5"}`}
    >
      <span className="z-10 flex w-6 shrink-0 justify-center bg-background py-0.5">
        {spoken ? (
          <Avatar login={last.actor} size={22} />
        ) : (
          <Icon className="size-3.5 text-muted-foreground" aria-hidden />
        )}
      </span>
      <span
        className={`min-w-0 flex-1 leading-relaxed ${
          spoken ? "text-sm text-foreground" : "text-[13px] text-muted-foreground"
        }`}
      >
        {last.actor ? (
          <>
            <span className={spoken ? "font-medium" : ""}>{last.actor}</span>
            {spoken && last.actor_is_maintainer ? (
              <span className="ml-1.5 rounded-md border border-border px-1.5 py-px text-[11px] text-muted-foreground">
                maintainer
              </span>
            ) : null}{" "}
          </>
        ) : null}
        {says(run, commitUrl)}
      </span>
      <time
        dateTime={last.occurred_at}
        title={new Date(last.occurred_at).toLocaleString()}
        className="shrink-0 pt-1 font-mono text-[11px] tabular-nums text-muted-foreground"
      >
        {since(last.occurred_at)} ago
      </time>
    </li>
  );
}

/** What happened, to follow the actor's login. A commit has no actor. */
function says(run: Run, commitUrl: (oid: string) => string): ReactNode {
  const { payload } = run.moments[run.moments.length - 1];
  const count = run.moments.length;

  switch (run.kind) {
    case "opened":
      return payload.draft ? "opened this as a draft" : "opened this";
    case "comment":
      return count === 1 ? "commented" : `left ${count} comments`;
    case "review":
      switch (payload.state) {
        case "APPROVED":
          return "approved this";
        case "CHANGES_REQUESTED":
          return "requested changes";
        case "DISMISSED":
          return "left a review that was later dismissed";
        default:
          return "left review comments";
      }
    case "commit":
      return (
        <>
          {count === 1 ? "1 commit" : `${count} commits`}
          {count > 3 ? ", latest" : ""}
          {run.moments.slice(-3).map(({ payload: { oid } }) => (
            <a
              key={String(oid)}
              href={commitUrl(String(oid))}
              target="_blank"
              rel="noreferrer"
              className="ml-2 font-mono text-xs hover:text-foreground hover:underline"
            >
              {String(oid).slice(0, 7)}
            </a>
          ))}
        </>
      );
    case "force_pushed":
      return count === 1 ? "force-pushed" : `force-pushed ${count} times`;
    case "labeled":
      return `added ${names(run, "name")}`;
    case "unlabeled":
      return `removed ${names(run, "name")}`;
    // Not a link: the number can belong to another repository, but the event
    // does not record which one.
    case "cross_referenced":
      return `mentioned this in ${names(run, "source_number", "#")}`;
    case "renamed":
      return `changed the title from “${payload.before}”`;
    case "review_requested":
      return `asked ${payload.name ?? "a reviewer"} for a review`;
    case "review_request_removed":
      return `withdrew the review request to ${payload.name ?? "a reviewer"}`;
    case "review_dismissed":
      return "dismissed a review";
    case "assigned":
      return `assigned ${payload.name ?? "an account"}`;
    case "unassigned":
      return `unassigned ${payload.name ?? "an account"}`;
    case "ready_for_review":
      return "marked this ready for review";
    case "convert_to_draft":
      return "turned this back into a draft";
    case "merged":
      return "merged this";
    case "closed":
      return "closed this";
    case "reopened":
      return "reopened this";
    default:
      return run.kind.replace(/_/g, " ");
  }
}

function names(run: Run, field: string, prefix = ""): string {
  const all = run.moments.map(({ payload }) => prefix + String(payload[field]));
  return [...new Set(all)].join(", ");
}

function entries(reported: Moment[], episodes: Episode[]): Entry[] {
  // GitHub closes a pull request when it merges, so a close next to the merge
  // repeats it.
  const events = reported.filter(
    (moment, index) =>
      moment.kind !== "closed" ||
      (reported[index - 1]?.kind !== "merged" &&
        reported[index + 1]?.kind !== "merged"),
  );
  const found: Entry[] = [];
  let run: Run | undefined;
  let next = 0;

  events.forEach((moment, index) => {
    if (
      run &&
      GROUPED.has(moment.kind) &&
      run.kind === moment.kind &&
      run.moments[0].actor === moment.actor
    ) {
      run.moments.push(moment);
    } else {
      run = { kind: moment.kind, moments: [moment] };
      found.push({ run });
    }

    // Commits can be older than the pull request. Its first state is held back
    // until the opening, or it would sit above the line saying it was opened.
    if (next === 0 && moment.kind !== "opened") return;
    // Events can share a second, so a state waits for the last event at its
    // start time.
    const following = events[index + 1];
    while (
      next < episodes.length &&
      episodes[next].start <= moment.occurred_at &&
      (!following || following.occurred_at > episodes[next].start)
    ) {
      found.push({ episode: episodes[next] });
      next += 1;
      run = undefined;
    }
  });
  return found;
}
