import {
  ChevronRight,
  CircleCheck,
  CircleDot,
  CircleSlash,
  Eye,
  GitCommitHorizontal,
  GitMerge,
  GitPullRequest,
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
import { useMemo, useState, type ReactNode } from "react";

import {
  since,
  type Episode,
  type Moment,
  type Reactions,
  type Reference,
  type Text,
} from "@/api";
import { Avatar } from "@/components/avatar";
import { StateMark } from "@/components/state-mark";
import { Skeleton } from "@/components/ui/skeleton";
import { Written } from "@/components/written";

/** Consecutive events of one kind by one account, shown as one line. */
interface Run {
  kind: string;
  moments: Moment[];
}

const COLLAPSED = "steward.timeline.collapsed";

type Entry = { run: Run } | { episode: Episode };

/**
 * Kinds that repeat in bursts. Others keep a line each, and so do a person's
 * comments.
 */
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
  repository,
  texts,
  references,
  commitUrl,
}: {
  events: Moment[];
  episodes: Episode[];
  /** `owner/name`, left off the number of a mention made inside it. */
  repository: string;
  /** By event id. `undefined` while loading, `null` if they cannot be read. */
  texts: Record<string, Text> | null | undefined;
  /** By event id. `undefined` until they load, or if they cannot be read. */
  references: Record<string, Reference> | undefined;
  commitUrl: (oid: string) => string;
}) {
  const [collapsed, setCollapsed] = useState(
    () => localStorage.getItem(COLLAPSED) === "true",
  );

  return (
    <>
      <div className="flex justify-end pb-1">
        <button
          type="button"
          onClick={() => {
            localStorage.setItem(COLLAPSED, String(!collapsed));
            setCollapsed(!collapsed);
          }}
          className="rounded-md px-1.5 py-0.5 text-xs text-muted-foreground hover:bg-muted hover:text-foreground"
        >
          {collapsed ? "Expand comments" : "Collapse comments"}
        </button>
      </div>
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
            <Line
              // `collapsed` is in the key so that changing it resets every line,
              // including the ones opened or closed by hand.
              key={`${entry.run.moments[0].id}:${collapsed}`}
              run={entry.run}
              collapsed={collapsed}
              repository={repository}
              references={references}
              texts={texts}
              commitUrl={commitUrl}
            />
          ),
        )}
      </ol>
    </>
  );
}

function Line({
  run,
  collapsed,
  repository,
  references,
  texts,
  commitUrl,
}: {
  run: Run;
  collapsed: boolean;
  repository: string;
  references: Record<string, Reference> | undefined;
  texts: Record<string, Text> | null | undefined;
  commitUrl: (oid: string) => string;
}) {
  const last = run.moments[run.moments.length - 1];
  const hasText =
    run.kind === "comment" || run.kind === "review" || run.kind === "opened";
  const spoken = hasText && !last.actor_is_bot;
  // A bot's comment is mostly a status notice, so it waits for a click.
  const [open, setOpen] = useState(spoken && !collapsed);
  const Icon = icons[run.kind] ?? CircleDot;

  // There is nothing to open when the texts could not be loaded, or for an
  // empty review or description, which the backend leaves out. A comment missing
  // from `texts` still opens, to say it was deleted.
  const opens =
    hasText &&
    texts !== null &&
    run.moments.some(
      ({ id, kind }) => !texts || texts[id] || kind === "comment",
    );
  const text = texts?.[last.id];
  const preview = useMemo(() => (text ? firstWords(text) : ""), [text]);

  const mentions = run.moments.flatMap(({ id }) => references?.[id] ?? []);

  const heading = (
    <>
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
      {mentions.length > 0
        ? "mentioned this pull request"
        : says(run, commitUrl)}
    </>
  );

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
      <div
        className={`min-w-0 flex-1 leading-relaxed ${
          spoken ? "text-sm text-foreground" : "text-[13px] text-muted-foreground"
        }`}
      >
        {opens ? (
          <button
            type="button"
            aria-expanded={open}
            onClick={() => setOpen((was) => !was)}
            className="group/line flex w-full min-w-0 items-center gap-2 text-left"
          >
            <span className="shrink-0">{heading}</span>
            <ChevronRight
              aria-hidden
              className={`size-3 shrink-0 text-muted-foreground transition-transform group-hover/line:text-foreground ${
                open ? "rotate-90" : ""
              }`}
            />
            {open ? null : (
              <>
                <span className="truncate text-[13px] text-muted-foreground">
                  {preview}
                </span>
                {text ? <Reacted reactions={text.reactions} /> : null}
              </>
            )}
          </button>
        ) : (
          heading
        )}
        {mentions.map((reference) => (
          <Mention
            key={reference.url}
            reference={reference}
            repository={repository}
          />
        ))}
        {opens && open
          ? run.moments.map((moment) => (
              <Body key={moment.id} moment={moment} texts={texts} />
            ))
          : null}
      </div>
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

/** GitHub's eight reactions, in the order GitHub shows them. */
const emoji: [name: string, symbol: string][] = [
  ["+1", "👍"],
  ["-1", "👎"],
  ["laugh", "😄"],
  ["hooray", "🎉"],
  ["confused", "😕"],
  ["heart", "❤️"],
  ["rocket", "🚀"],
  ["eyes", "👀"],
];

function Reacted({
  reactions,
  className = "",
}: {
  reactions: Reactions;
  className?: string;
}) {
  const left = emoji.filter(([name]) => reactions[name]);
  if (left.length === 0) return null;
  return (
    <span className={`flex shrink-0 gap-1.5 ${className}`}>
      {left.map(([name, symbol]) => (
        <span
          key={name}
          className="rounded-full border border-border px-2 py-px text-xs text-muted-foreground"
        >
          {symbol}{" "}
          <span className="font-mono tabular-nums">{reactions[name]}</span>
        </span>
      ))}
    </span>
  );
}

/** The start of a text on one line, without the parts it quotes. */
function firstWords({ html, notes }: Text): string {
  // The added space keeps the last word of one block off the first word of the
  // next. Scripts in a parsed document do not run.
  const spaced = (html || (notes[0]?.html ?? "")).replace(
    /<(?=\/(p|li|h[1-6]|div|pre|td|th)\b|br\b)/gi,
    " <",
  );
  const { body } = new DOMParser().parseFromString(spaced, "text/html");
  for (const quote of body.querySelectorAll("blockquote")) quote.remove();
  // 200 characters is more than one line of the timeline can show.
  return (body.textContent ?? "").replace(/\s+/g, " ").trim().slice(0, 200);
}

const marks: Record<Reference["state"], [icon: LucideIcon, tone: string]> = {
  open: [CircleDot, "text-[var(--color-open)]"],
  draft: [GitPullRequestDraft, "text-[var(--color-draft)]"],
  merged: [GitMerge, "text-[var(--color-merged)]"],
  closed: [GitPullRequestClosed, "text-[var(--color-closed)]"],
  completed: [CircleCheck, "text-[var(--color-merged)]"],
  not_planned: [CircleSlash, "text-[var(--color-draft)]"],
  duplicate: [CircleSlash, "text-[var(--color-draft)]"],
};

/** An issue or pull request that mentions the one on screen. */
function Mention({
  reference,
  repository,
}: {
  reference: Reference;
  repository: string;
}) {
  const [icon, tone] = marks[reference.state];
  const Icon =
    reference.is_pull_request && reference.state === "open"
      ? GitPullRequest
      : icon;

  return (
    <a
      href={reference.url}
      target="_blank"
      rel="noreferrer"
      className="group/mention flex min-w-0 items-center gap-2 pt-1 text-sm text-foreground"
    >
      <Icon className={`size-3.5 shrink-0 ${tone}`} aria-hidden />
      <span className="sr-only">
        {reference.state.replace("_", " ")}{" "}
        {reference.is_pull_request ? "pull request" : "issue"}
      </span>
      <span className="truncate group-hover/mention:underline">
        {reference.title}
      </span>
      <span className="shrink-0 font-mono text-xs text-muted-foreground">
        {reference.repository === repository ? "" : reference.repository}#
        {reference.number}
      </span>
    </a>
  );
}

/** The text of a description, comment or review, with a review's notes. */
function Body({
  moment,
  texts,
}: {
  moment: Moment;
  texts: Record<string, Text> | null | undefined;
}) {
  const [whole, setWhole] = useState(false);

  if (texts === null) return null;
  if (texts === undefined) return <Skeleton className="mt-2 h-4 w-2/3" />;

  const text = texts[moment.id];
  if (!text) {
    // The backend leaves out empty reviews and descriptions but keeps every
    // comment, so GitHub no longer has this one.
    return moment.kind === "comment" ? (
      <p className="pt-1 text-[13px] text-muted-foreground">
        Deleted from GitHub since it was read.
      </p>
    ) : null;
  }

  // Descriptions run to several screens and would push the replies out of view.
  // 1500 characters of HTML is an arbitrary cut, about two paragraphs.
  const long = moment.kind === "opened" && text.html.length > 1500;

  return (
    <div className="pt-1.5">
      <div
        className={
          long && !whole
            ? "max-h-60 overflow-hidden mask-b-from-60%"
            : undefined
        }
      >
        <Written html={text.html} />
      </div>
      <Reacted reactions={text.reactions} className="pt-2" />
      {long ? (
        <button
          type="button"
          aria-expanded={whole}
          onClick={() => setWhole((was) => !was)}
          className="pt-1.5 text-xs text-muted-foreground underline decoration-border underline-offset-3 hover:text-foreground"
        >
          {whole ? "Show less" : "Show the whole description"}
        </button>
      ) : null}
      {text.notes.map((note) => (
        <div key={note.url} className="mt-3 border-l-2 border-border pl-3.5">
          <a
            href={note.url}
            target="_blank"
            rel="noreferrer"
            className="font-mono text-xs text-muted-foreground hover:text-foreground hover:underline"
          >
            {note.path}
            {note.line === null ? "" : `:${note.line}`}
          </a>
          <Written html={note.html} />
          <Reacted reactions={note.reactions} className="pt-2" />
        </div>
      ))}
    </div>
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
    // Shown until `references` loads, or if it cannot be read. Not a link,
    // because the number can belong to another repository, which the event does
    // not record.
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
      (moment.kind !== "comment" || moment.actor_is_bot) &&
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
