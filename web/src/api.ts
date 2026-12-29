/** The shapes /api returns. Mirrors src/steward/api.py. */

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

/**
 * Where the backend is, and the token it wants. The desktop shell starts the
 * backend on a port the kernel picks and makes a token for this launch, so both
 * are asked for once and then reused.
 */
interface Backend {
  url: string;
  token: string;
}

let backend: Promise<Backend> | undefined;

function connection(): Promise<Backend> {
  // A failure is not kept: the shell may still be starting the backend, and
  // the next request should ask again rather than inherit this one's error.
  backend ??= invoke<Backend>("backend").catch((error: unknown) => {
    backend = undefined;
    throw error;
  });
  return backend;
}

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  const { url, token } = await connection();
  const response = await fetch(url + path, {
    ...init,
    headers: { ...init.headers, authorization: `Bearer ${token}` },
  });
  if (!response.ok) {
    const problem = (await response.json().catch(() => null)) as {
      detail?: string;
    } | null;
    throw new Error(problem?.detail ?? `${response.status} from ${path}`);
  }
  if (response.status === 204) return undefined as T;
  return (await response.json()) as T;
}

export function get<T>(path: string): Promise<T> {
  return request<T>(path);
}

export function post<T>(path: string, body: unknown): Promise<T> {
  return request<T>(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

export function put<T>(path: string, body: unknown): Promise<T> {
  return request<T>(path, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

export function remove(path: string): Promise<void> {
  return request<void>(path, { method: "DELETE" });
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
