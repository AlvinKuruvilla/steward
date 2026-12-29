import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, ExternalLink } from "lucide-react";
import type { ReactNode } from "react";
import { Link, useParams } from "react-router";

import {
  get,
  githubUrl,
  since,
  type BlockedOn,
  type Conversation,
  type Episode,
  type PullRequest,
  type Standing,
} from "@/api";
import { Avatar } from "@/components/avatar";
import { Hold } from "@/components/hold";
import { Label } from "@/components/label";
import { StateMark } from "@/components/state-mark";
import { Timeline } from "@/components/timeline";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { useLabels } from "@/lib/labels";

/**
 * The page for one pull request: who it waits on now, then the timeline that
 * led there.
 */
export function Component() {
  const { owner, name, number } = useParams() as {
    owner: string;
    name: string;
    number: string;
  };
  const { data, error, isPending } = useQuery({
    queryKey: ["pull", owner, name, number],
    queryFn: () =>
      get<PullRequest>(`/api/repositories/${owner}/${name}/pulls/${number}`),
  });
  const conversation = useQuery({
    queryKey: ["conversation", owner, name, number],
    queryFn: () =>
      get<Conversation>(
        `/api/repositories/${owner}/${name}/pulls/${number}/conversation`,
      ),
    // Every answer signs its image URLs afresh, so refetching on focus would
    // reload every image each time the window came forward.
    refetchOnWindowFocus: false,
  });
  const colours = useLabels(owner, name);

  if (error) {
    return <p className="text-sm text-destructive">{error.message}</p>;
  }
  if (isPending) {
    return <Skeleton className="h-64 w-full" />;
  }

  const { standing, episodes, events } = data;
  const opened = events.find((event) => event.kind === "opened");
  const known = new Set(events.map((event) => event.id));
  const finished = standing.state === "MERGED" || standing.state === "CLOSED";
  const people = [
    ...new Set(
      events.flatMap(({ actor, actor_is_bot }) =>
        actor && !actor_is_bot ? [actor] : [],
      ),
    ),
  ];
  const unread = Object.keys(conversation.data?.texts ?? {}).filter(
    (id) => !known.has(id),
  );

  return (
    <article>
      <div className="flex items-center justify-between pb-4">
        <Button
          size="xs"
          nativeButton={false}
          variant="ghost"
          className="-ml-2 text-muted-foreground"
          render={<Link to={`/${owner}/${name}`} />}
        >
          <ArrowLeft aria-hidden />
          Inbox
        </Button>
        <Button
          size="xs"
          nativeButton={false}
          variant="outline"
          render={
            <a
              href={githubUrl(owner, name, standing.number)}
              target="_blank"
              rel="noreferrer"
            />
          }
        >
          Open on GitHub
          <ExternalLink aria-hidden />
        </Button>
      </div>

      <header className="pb-6">
        <h2 className="text-[22px] leading-tight font-semibold tracking-[-0.02em] text-balance text-foreground">
          {standing.title ?? `Pull request #${standing.number}`}
        </h2>
        <p className="flex items-center gap-2 pt-2.5 text-[13px] text-muted-foreground">
          <Avatar login={standing.author} size={18} />
          <span className="text-foreground">
            {standing.author ?? "author since deleted"}
          </span>
          <span className="font-mono tabular-nums">#{standing.number}</span>
          {opened ? <span>opened {since(opened.occurred_at)} ago</span> : null}
        </p>
      </header>

      <Verdict standing={standing} />

      {finished ? null : (
        <section aria-label="Hold" className="px-5 pt-3">
          <Hold owner={owner} name={name} standing={standing} people={people} />
        </section>
      )}

      <div className="grid gap-x-12 gap-y-8 pt-8 lg:grid-cols-[minmax(0,1fr)_13rem]">
        <section aria-label="Timeline">
          {conversation.error ? (
            <p className="pb-4 text-[13px] text-destructive">
              Comments could not be loaded. {conversation.error.message}
            </p>
          ) : null}
          <Timeline
            events={events}
            episodes={episodes}
            repository={`${owner}/${name}`}
            texts={conversation.error ? null : conversation.data?.texts}
            references={conversation.data?.references}
            commitUrl={(oid) =>
              `https://github.com/${owner}/${name}/commit/${oid}`
            }
          />
          {unread.length > 0 ? (
            <p className="pt-3 pl-9 text-[13px] text-muted-foreground">
              {unread.length === 1
                ? "1 newer comment is on GitHub."
                : `${unread.length} newer comments are on GitHub.`}{" "}
              Read the repository again to add{" "}
              {unread.length === 1 ? "it" : "them"}.
            </p>
          ) : null}
        </section>

        <aside className="flex flex-col gap-6 text-[13px]">
          <Fact title="Time spent waiting on">
            <dl className="flex flex-col gap-1.5">
              {waits(episodes).map(([holder, spent]) => (
                <div key={holder} className="flex justify-between">
                  <dt className="text-foreground">{holders[holder]}</dt>
                  <dd className="font-mono text-xs tabular-nums text-muted-foreground">
                    {spent}
                  </dd>
                </div>
              ))}
            </dl>
          </Fact>
          {standing.labels.length > 0 ? (
            <Fact title="Labels">
              <div className="flex flex-wrap gap-1.5">
                {standing.labels.map((label) => (
                  <Label key={label} name={label} hex={colours?.[label]} />
                ))}
              </div>
            </Fact>
          ) : null}
        </aside>
      </div>
    </article>
  );
}

const holders: Record<BlockedOn, string> = {
  AUTHOR: "The author",
  REVIEWER: "A reviewer",
  MERGER: "A merge",
  NOBODY: "Nobody",
  UNKNOWN: "Unknown",
};

/** Shows who a pull request waits on, for how long, and why. */
function Verdict({ standing }: { standing: Standing }) {
  const finished = standing.state === "MERGED" || standing.state === "CLOSED";
  const why = [replies(standing), because(standing)].filter(Boolean).join(" ");
  return (
    <section
      aria-label="Current state"
      className="rounded-lg border border-border bg-sidebar px-5 py-4"
    >
      <div className="flex items-baseline justify-between gap-6">
        <p className="text-base font-medium text-foreground">
          {headline(standing)}
          <span className="font-normal text-muted-foreground">
            {" "}
            {finished
              ? `${since(standing.since)} ago`
              : `for ${since(standing.since)}`}
          </span>
        </p>
        <StateMark
          state={standing.state}
          blockedOn={standing.blocked_on}
          derivation={standing.derivation}
        />
      </div>
      {why ? (
        <p className="pt-1.5 text-[13px] leading-relaxed text-pretty text-muted-foreground">
          {why}
        </p>
      ) : null}
    </section>
  );
}

function headline(standing: Standing): string {
  switch (standing.state) {
    case "MERGED":
      return "Merged";
    case "CLOSED":
      return "Closed without merging";
    case "DRAFT":
      return "Draft, with the author";
    case "CHANGES_REQUESTED":
      return "Waiting on the author to make changes";
    case "RE_REVIEW_WAIT":
      return "Waiting on another review";
    case "APPROVED":
      return "Approved and waiting to be merged";
    case "REVIEW_WAIT":
      return "Waiting on a review";
    case "UNTRIAGED":
      return standing.blocked_on === "REVIEWER"
        ? "Waiting on a review"
        : standing.blocked_on === "NOBODY"
          ? "Open, and nobody holds it"
          : "Open, with no reviewer";
  }
}

function replies({ state, maintainers_known, reply, author }: Standing): string {
  if (!maintainers_known || state === "MERGED" || state === "CLOSED") return "";
  if (!reply) return "No maintainer has replied yet.";
  const replied = `${reply.by} replied ${since(reply.at)} ago`;
  return reply.author_active_at
    ? `${replied}, and ${author ?? "the author"} was active after that, ${since(reply.author_active_at)} ago.`
    : `${replied}. Nothing from ${author ?? "the author"} since.`;
}

function because({ derivation }: Standing): string {
  switch (derivation) {
    case "UNKNOWN":
      return "Nobody was asked to review it, and no rule in steward.toml covers it.";
    case "POLICY":
      return "Nobody was asked to review it, so your rule in steward.toml decides who holds it.";
    case "EVENT":
      return "";
  }
}

/** How long each holder has held the pull request, longest first. */
function waits(episodes: Episode[]): [BlockedOn, string][] {
  const spent = new Map<BlockedOn, number>();
  for (const { start, end, state, blocked_on } of episodes) {
    // A finished pull request waits on nobody, however long ago it finished.
    if (state === "MERGED" || state === "CLOSED") continue;
    const until = end ? new Date(end).getTime() : Date.now();
    const held = until - new Date(start).getTime();
    spent.set(blocked_on, (spent.get(blocked_on) ?? 0) + held);
  }
  const epoch = new Date(0).toISOString();
  return [...spent]
    .sort(([, a], [, b]) => b - a)
    .map(([holder, ms]) => [holder, since(epoch, new Date(ms).toISOString())]);
}

function Fact({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section>
      <h3 className="pb-2 text-[11px] font-medium tracking-[0.08em] text-muted-foreground uppercase">
        {title}
      </h3>
      {children}
    </section>
  );
}
