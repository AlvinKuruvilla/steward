/** What the desktop app's commands return. Mirrors `views.rs` and `conversation.rs` in `crates/steward`. */

import { invoke } from "@tauri-apps/api/core";

export type WorkflowState =
  | "DRAFT"
  | "UNTRIAGED"
  | "REVIEW_WAIT"
  | "CHANGES_REQUESTED"
  | "RE_REVIEW_WAIT"
  | "APPROVED"
  | "MERGED"
  | "CLOSED";

export type BlockedOn =
  | "AUTHOR"
  | "REVIEWER"
  | "MERGER"
  | "NOBODY"
  | "UNKNOWN";

export type Derivation = "EVENT" | "POLICY" | "UNKNOWN";

/** A maintainer's latest comment or review. */
export interface LastReply {
  by: string;
  at: string;
  author_active_at: string | null;
}

/** What a hold waits for. */
export type Until =
  | { kind: "version"; version: string }
  | { kind: "pull"; number: number }
  | { kind: "reply"; login: string };

export interface Held {
  until: Until;
  placed_at: string;
  /** Null while the hold stands. */
  lifted_at: string | null;
  /**
   * The tag's name; `MERGED` or `CLOSED`; `comment` or `review`; or GitHub's
   * name for a reaction, such as `THUMBS_UP`.
   */
  lifted_by: string | null;
}

export interface Standing {
  number: number;
  title: string | null;
  state: WorkflowState;
  blocked_on: BlockedOn;
  derivation: Derivation;
  since: string;
  author: string | null;
  author_is_bot: boolean;
  labels: string[];
  comments: number;
  last_kind: string | null;
  last_actor: string | null;
  last_at: string | null;
  maintainers_known: boolean;
  reply: LastReply | null;
  hold: Held | null;
}

export interface Repository {
  owner: string;
  name: string;
  last_sync: string | null;
  syncing: boolean;
  pull_requests_read: number;
  sync_error: string | null;
}

export interface Episode {
  start: string;
  end: string | null;
  state: WorkflowState;
  blocked_on: BlockedOn;
  derivation: Derivation;
}

/** How many accounts left each reaction, by GitHub's name for it. */
export type Reactions = Record<string, number>;

/** A review comment on one line of the diff. */
export interface Note {
  path: string;
  line: number | null;
  html: string;
  url: string;
  reactions: Reactions;
}

/** What a person wrote in a description, a comment or a review. */
export interface Text {
  html: string;
  url: string;
  reactions: Reactions;
  notes: Note[];
}

/** The issue or pull request a mention was made in, as it is now. */
export interface Reference {
  /** `owner/name`, which can differ from the repository on screen. */
  repository: string;
  number: number;
  title: string;
  url: string;
  is_pull_request: boolean;
  state:
    | "open"
    | "draft"
    | "merged"
    | "closed"
    | "completed"
    | "not_planned"
    | "duplicate";
}

/** A pull request's texts and mentions, each keyed by event id. */
export interface Conversation {
  texts: Record<string, Text>;
  references: Record<string, Reference>;
}

export interface Moment {
  /** The key of this event in a `Conversation`. */
  id: string;
  kind: string;
  occurred_at: string;
  actor: string | null;
  actor_is_bot: boolean;
  actor_is_maintainer: boolean;
  payload: Record<string, string | number | boolean>;
}

export interface PullRequest {
  standing: Standing;
  episodes: Episode[];
  events: Moment[];
}

/** Run one of the commands in `src-tauri/src/main.rs`. */
async function call<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (problem) {
    // A command fails with a string. The interface reads `error.message`.
    throw new Error(String(problem));
  }
}

/** Every repository that has been synced, and any sync now running. */
export function getRepositories(): Promise<Repository[]> {
  return call("repositories");
}

/** Start reading a repository's history. Resolves before it is read. */
export function addRepository(
  owner: string,
  name: string,
): Promise<Repository> {
  return call("add_repository", { owner, name });
}

/** The open pull requests, the longest wait first. */
export function getQueue(owner: string, name: string): Promise<Standing[]> {
  return call("queue", { owner, name });
}

export function getPullRequest(
  owner: string,
  name: string,
  number: number,
): Promise<PullRequest> {
  return call("pull_request", { owner, name, number });
}

export function getConversation(
  owner: string,
  name: string,
  number: number,
): Promise<Conversation> {
  return call("conversation", { owner, name, number });
}

/** Hold a pull request, in place of any hold already on it. */
export function placeHold(
  owner: string,
  name: string,
  number: number,
  until: Until,
): Promise<Held> {
  return call("place_hold", { owner, name, number, until });
}

export function clearHold(
  owner: string,
  name: string,
  number: number,
): Promise<void> {
  return call("clear_hold", { owner, name, number });
}

/** The URL of an account's picture, or null if there is no such account. */
export function getAvatar(login: string): Promise<string | null> {
  return call("avatar", { login });
}

/** Every label's colour as six hex digits, by the label's name. */
export function getLabelColours(
  owner: string,
  name: string,
): Promise<Record<string, string>> {
  return call("label_colours", { owner, name });
}

/**
 * How long ago, at whatever scale reads right.
 *
 * A queue is scanned, so every value is two characters and a unit: minutes
 * under an hour, hours under two days, then days. "0h" for a seven-minute
 * episode reads like a bug.
 */
export function since(when: string, until?: string | null): string {
  const end = until ? new Date(until).getTime() : Date.now();
  const minutes = Math.max(0, (end - new Date(when).getTime()) / 60_000);
  if (minutes < 1) return "<1m";
  if (minutes < 60) return `${Math.round(minutes)}m`;
  if (minutes < 60 * 48) return `${Math.round(minutes / 60)}h`;
  return `${Math.round(minutes / 1440)}d`;
}

/**
 * Open a page in the browser.
 *
 * Not `window.open`, which does nothing in the desktop window.
 */
export function openInBrowser(url: string): void {
  void invoke("plugin:shell|open", { path: url });
}

/** Where a pull request lives on GitHub. */
export function githubUrl(
  owner: string,
  name: string,
  number: number,
): string {
  return `https://github.com/${owner}/${name}/pull/${number}`;
}
