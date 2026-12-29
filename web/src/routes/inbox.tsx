import { useQuery } from "@tanstack/react-query";
import { ChevronRight, ExternalLink, MessageSquare, X } from "lucide-react";
import { useCallback, useMemo, useState } from "react";
import { Link, useNavigate, useOutletContext } from "react-router";

import {
  get,
  githubUrl,
  openInBrowser,
  since,
  type Repository,
  type Standing,
} from "@/api";
import { Avatar } from "@/components/avatar";
import { Label } from "@/components/label";
import { StateMark } from "@/components/state-mark";
import { useKeys } from "@/keys";
import { liftedBy, onHold, useHold, waitingFor } from "@/lib/holds";
import { useLabels } from "@/lib/labels";
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
} from "@/components/ui/empty";
import { Skeleton } from "@/components/ui/skeleton";

/** An open pull request from a person that is waiting on a review. */
function needsReview(s: Standing): boolean {
  return !s.author_is_bot && s.blocked_on === "REVIEWER";
}

/**
 * The queue, cut by who holds each pull request.
 *
 * A pull request waiting on a review is cut again by the last maintainer reply.
 * A comment moves the row to another group and never off the list, so one
 * answered with "will look" and then forgotten stays in view.
 *
 * A pull request on hold is in "On hold" and in no other group. That group is
 * collapsed, but its count stays in view because a hold on a version that is
 * never tagged does not lift.
 *
 * Bots are their own group and collapsed by default. Eleven dependabot bumps
 * that differ only in a package name tell a maintainer one thing, not eleven,
 * and they were burying the three rows that needed a person.
 */
const groups: {
  title: string;
  note: string;
  holds: (standing: Standing) => boolean;
  /** When the wait shown on the row began. Defaults to `standing.since`. */
  waitingSince?: (standing: Standing) => string;
  collapsed?: boolean;
}[] = [
  {
    title: "Waiting on you again",
    note: "the author has been active since the last maintainer reply",
    holds: (s) => needsReview(s) && Boolean(s.reply?.author_active_at),
    waitingSince: (s) => s.reply?.author_active_at ?? s.since,
  },
  {
    title: "Replied, nothing since",
    note: "a maintainer replied, and the review is still owed",
    holds: (s) => needsReview(s) && s.reply?.author_active_at === null,
    waitingSince: (s) => s.reply?.at ?? s.since,
  },
  {
    title: "Never answered",
    note: "no maintainer has commented or reviewed",
    holds: (s) => needsReview(s) && s.maintainers_known && !s.reply,
  },
  {
    title: "Needs a review",
    note: "your token cannot list this repository's maintainers, so replies are not tracked",
    holds: (s) => needsReview(s) && !s.maintainers_known,
  },
  {
    title: "Ready to merge",
    note: "approved and not merged",
    holds: (s) => !s.author_is_bot && s.blocked_on === "MERGER",
  },
  {
    title: "With the author",
    note: "changes were asked for, or it is a draft",
    holds: (s) => !s.author_is_bot && s.blocked_on === "AUTHOR",
  },
  {
    title: "No rule",
    note: "no review requested, and no rule in steward.toml says who should have it",
    holds: (s) => !s.author_is_bot && s.blocked_on === "UNKNOWN",
  },
  {
    title: "Nobody",
    note: "a rule in steward.toml says nobody holds these",
    holds: (s) => !s.author_is_bot && s.blocked_on === "NOBODY",
  },
  {
    title: "On hold",
    note: "set aside until a version, a pull request or a reply",
    holds: onHold,
    waitingSince: (s) => s.hold?.placed_at ?? s.since,
    collapsed: true,
  },
  {
    title: "Bots",
    note: "opened by a machine, waiting on a policy rather than a person",
    holds: (s) => s.author_is_bot,
    collapsed: true,
  },
];

export function Component() {
  const repository = useOutletContext<Repository | undefined>();
  const navigate = useNavigate();
  const [cursor, setCursor] = useState(0);
  const { data, error, isPending } = useQuery({
    queryKey: ["pulls", repository?.owner, repository?.name],
    enabled: Boolean(repository) && !repository?.syncing,
    queryFn: () =>
      get<Standing[]>(
        `/api/repositories/${repository!.owner}/${repository!.name}/pulls`,
      ),
  });

  // Longest wait first within each group.
  const filled = useMemo(
    () =>
      groups.map((group) => {
        const began = (row: Standing) =>
          new Date(group.waitingSince?.(row) ?? row.since).getTime();
        return {
          ...group,
          rows: (data ?? [])
            .filter(
              (row) =>
                group.holds(row) && (group.holds === onHold || !onHold(row)),
            )
            .sort((a, b) => began(a) - began(b)),
        };
      }),
    [data],
  );

  // Everything the keys can land on, in the order the eye reads them. Groups
  // that start collapsed are excluded: a cursor that walks into a hidden group
  // looks broken.
  const walkable = useMemo(
    () =>
      filled
        .filter((group) => !group.collapsed)
        .flatMap((group) => group.rows),
    [filled],
  );

  const at = walkable[Math.min(cursor, walkable.length - 1)];
  const move = useCallback(
    (by: number) =>
      setCursor((was) =>
        Math.max(0, Math.min(was + by, Math.max(0, walkable.length - 1))),
      ),
    [walkable.length],
  );

  useKeys(
    useMemo(
      () => ({
        next: () => move(1),
        previous: () => move(-1),
        open: () => {
          if (at && repository) {
            void navigate(
              `/${repository.owner}/${repository.name}/pulls/${at.number}`,
            );
          }
        },
        openExternally: () => {
          if (at && repository) {
            openInBrowser(
              githubUrl(repository.owner, repository.name, at.number),
            );
          }
        },
      }),
      [at, move, navigate, repository],
    ),
  );

  if (!repository) return <Welcome />;
  if (repository.syncing) return <Reading repository={repository} />;
  if (error) {
    return <p className="max-w-prose text-sm text-destructive">{error.message}</p>;
  }
  if (isPending) {
    return (
      <div className="flex flex-col gap-px">
        {[0, 1, 2, 3, 4, 5].map((row) => (
          <Skeleton key={row} className="h-11 w-full rounded-none" />
        ))}
      </div>
    );
  }

  const needing = data.filter(
    (row) =>
      !onHold(row) &&
      (needsReview(row) || (!row.author_is_bot && row.blocked_on === "MERGER")),
  ).length;

  return (
    <>
      <div className="flex items-baseline justify-between gap-4 pb-5">
        <div>
          <h2 className="text-[22px] leading-tight font-semibold tracking-[-0.02em] text-foreground">
            {needing === 0
              ? "Nothing is waiting on you"
              : `${needing} waiting on you`}
          </h2>
          <p className="pt-1.5 text-[13px] text-muted-foreground">
            {data.length} open pull requests, read from{" "}
            <span className="font-mono">
              {repository.owner}/{repository.name}
            </span>
            .
          </p>
        </div>
      </div>

      <div className="flex flex-col gap-7">
        {filled.map((group) => {
          if (group.rows.length === 0) return null;
          return (
            <Group
              key={group.title}
              title={group.title}
              note={group.note}
              rows={group.rows}
              waitingSince={group.waitingSince}
              repository={repository}
              collapsed={group.collapsed ?? false}
              cursorOn={at?.number}
            />
          );
        })}
      </div>
    </>
  );
}

function Group({
  title,
  note,
  rows,
  waitingSince,
  repository,
  collapsed,
  cursorOn,
}: {
  title: string;
  note: string;
  rows: Standing[];
  waitingSince?: (standing: Standing) => string;
  repository: Repository;
  collapsed: boolean;
  cursorOn: number | undefined;
}) {
  const [open, setOpen] = useState(!collapsed);

  return (
    <section>
      <button
        type="button"
        onClick={() => setOpen((was) => !was)}
        className="group flex w-full items-center gap-2 pb-1.5 text-left"
      >
        <ChevronRight
          aria-hidden
          className={`size-3 shrink-0 text-muted-foreground transition-transform ${
            open ? "rotate-90" : ""
          }`}
        />
        <span className="text-[11px] font-medium tracking-[0.08em] text-foreground uppercase">
          {title}
        </span>
        <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
          {rows.length}
        </span>
        <span className="truncate text-xs text-muted-foreground">{note}</span>

      </button>

      {open ? (
        <div className="overflow-hidden rounded-lg border border-border">
          {rows.map((standing, index) => (
            <Row
              key={standing.number}
              repository={repository}
              standing={standing}
              waitingSince={waitingSince?.(standing)}
              first={index === 0}
              under={standing.number === cursorOn}
            />
          ))}
        </div>
      ) : null}
    </section>
  );
}

function Row({
  repository,
  standing,
  waitingSince,
  first,
  under,
}: {
  repository: Repository;
  standing: Standing;
  waitingSince?: string;
  first: boolean;
  under: boolean;
}) {
  const labels = useLabels(repository.owner, repository.name);

  return (
    <Link
      to={`/${repository.owner}/${repository.name}/pulls/${standing.number}`}
      className={[
        "group/row grid grid-cols-[minmax(0,1fr)_10rem_2.75rem_3rem_1.75rem] items-center gap-4 px-3.5 py-2.5",
        "transition-colors hover:bg-muted",
        first ? "" : "border-t border-border",
        // A bar rather than a fill: a filled row puts muted text on a mid
        // grey and the whole line loses contrast.
        under
          ? "relative bg-accent/50 before:absolute before:inset-y-0 before:left-0 before:w-[2px] before:bg-foreground"
          : "",
      ].join(" ")}
    >
      <span className="flex min-w-0 items-center gap-2.5">
        <Avatar login={standing.author} size={22} />
        <span className="min-w-0">
        <span className="block truncate text-sm text-foreground">
          {standing.title ?? `#${standing.number}`}
        </span>
        <span className="flex min-w-0 items-center gap-1.5 pt-0.5 text-xs text-muted-foreground">
          <span className="font-mono tabular-nums">#{standing.number}</span>
          <span className="truncate">
            {standing.author ?? "author since deleted"}
          </span>
          {standing.hold ? (
            <HoldNote repository={repository} standing={standing} />
          ) : null}
          {standing.reply ? (
            <span className="truncate text-foreground">
              · {standing.reply.by} replied {since(standing.reply.at)} ago
            </span>
          ) : null}
          {standing.last_kind && !standing.hold ? (
            <span className="hidden truncate md:inline">
              · last:{" "}
              <span className="font-mono">
                {standing.last_kind.replace(/_/g, " ")}
              </span>
              {standing.last_at ? ` ${since(standing.last_at)} ago` : ""}
            </span>
          ) : null}
          {standing.labels.slice(0, 2).map((label) => (
            <Label key={label} name={label} hex={labels?.[label]} />
          ))}
        </span>
        </span>
      </span>

      <StateMark
        state={standing.state}
        blockedOn={standing.blocked_on}
        derivation={standing.derivation}
      />

      <span className="flex items-center justify-end gap-1 font-mono text-xs tabular-nums text-muted-foreground">
        {standing.comments > 0 ? (
          <>
            <MessageSquare className="size-3" aria-hidden />
            {standing.comments}
          </>
        ) : null}
      </span>

      <span
        className="text-right font-mono text-xs tabular-nums text-muted-foreground"
        title={
          waitingSince
            ? `waiting since ${new Date(waitingSince).toLocaleString()}`
            : `in ${standing.state} since ${new Date(standing.since).toLocaleString()}`
        }
      >
        {since(waitingSince ?? standing.since)}
      </span>

      {/* A button, because the row is already a link and links cannot nest. */}
      <button
        type="button"
        onClick={(event) => {
          event.preventDefault();
          openInBrowser(
            githubUrl(repository.owner, repository.name, standing.number),
          );
        }}
        title="Open on GitHub"
        className="rounded p-1 text-muted-foreground opacity-0 transition-opacity hover:bg-muted hover:text-foreground focus-visible:opacity-100 group-hover/row:opacity-100"
      >
        <ExternalLink className="size-3.5" aria-hidden />
        <span className="sr-only">Open #{standing.number} on GitHub</span>
      </button>
    </Link>
  );
}

/** What a held row waits for, or what lifted its hold and a way to dismiss that. */
function HoldNote({
  repository,
  standing,
}: {
  repository: Repository;
  standing: Standing;
}) {
  const { clear } = useHold(repository.owner, repository.name, standing.number);
  if (!standing.hold) return null;
  const lifted = liftedBy(standing.hold);
  if (!lifted) {
    return (
      <span className="shrink-0 text-foreground">
        · {waitingFor(standing.hold.until)}
      </span>
    );
  }
  return (
    <span className="flex shrink-0 items-center gap-0.5 text-foreground">
      · {lifted}
      <button
        type="button"
        disabled={clear.isPending}
        onClick={(event) => {
          // The button is inside the row's link, which a click would follow.
          event.preventDefault();
          clear.mutate();
        }}
        title={clear.error?.message ?? "Dismiss"}
        className={`rounded p-0.5 hover:bg-muted ${
          clear.error ? "text-destructive" : "text-muted-foreground"
        }`}
      >
        <X className="size-3" aria-hidden />
        <span className="sr-only">Dismiss the note on #{standing.number}</span>
      </button>
    </span>
  );
}

function Welcome() {
  return (
    <Empty className="pt-16">
      <EmptyHeader>
        <EmptyTitle>Nothing read yet</EmptyTitle>
        <EmptyDescription>
          Steward reads a repository's pull request history into an append-only
          log, then works out what is waiting on whom. It never writes to
          GitHub.
        </EmptyDescription>
        <EmptyDescription>
          Put an <span className="font-mono">owner/repo</span> in the box above.
          A few hundred pull requests take about half a minute.
        </EmptyDescription>
      </EmptyHeader>
    </Empty>
  );
}

function Reading({ repository }: { repository: Repository }) {
  return (
    <Empty className="pt-16">
      <EmptyHeader>
        <EmptyTitle>
          Reading {repository.owner}/{repository.name}
        </EmptyTitle>
        <EmptyDescription>
          <span className="font-mono tabular-nums text-foreground">
            {repository.pull_requests_read}
          </span>{" "}
          pull requests so far. Every timeline event is stored as it arrives, so
          this happens once per repository.
        </EmptyDescription>
      </EmptyHeader>
    </Empty>
  );
}
