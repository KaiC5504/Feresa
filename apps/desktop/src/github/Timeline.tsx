import { For, type JSX, Match, Show, Switch } from "solid-js";
import "../chat/DiffView.css";
import { openLink } from "../chat/links";
import { Markdown } from "../chat/Markdown";
import type { GithubComment } from "../protocol/GithubComment";
import type { GithubEvent } from "../protocol/GithubEvent";
import type { GithubReview } from "../protocol/GithubReview";
import type { GithubReviewComment } from "../protocol/GithubReviewComment";
import type { LineKind } from "../protocol/LineKind";
import type { TimelineEntry } from "../protocol/TimelineEntry";
import { useNow } from "../state/clock";
import { Avatar } from "./Avatar";
import { ago, associationWord } from "./format";
import { GithubHtml } from "./GithubHtml";
import { GhIcon, type GhIconName } from "./icons";
import { Label } from "./parts";

/** A comment card; the body of the issue or pull request is the first one. */
export function CommentCard(props: {
  author: string;
  avatar?: string;
  verb: string;
  at: number;
  html: string;
  /** The text as written, for what GitHub has not rendered; it shows instead of `html`. */
  markdown?: string;
  projectId: string;
  tag?: string;
}) {
  const now = useNow();
  return (
    <article class="gh-entry" aria-label={`${props.author} ${props.verb}`}>
      <Avatar name={props.author} url={props.avatar} />
      <div class="gh-card">
        <div class="gh-card-head">
          <b>{props.author}</b> {props.verb} {ago(props.at, now())}
          <Show when={props.tag}>{(tag) => <span class="gh-tag">{tag()}</span>}</Show>
        </div>
        <Show when={(props.markdown ?? props.html).trim() !== ""} fallback={<p class="gh-empty-body">No description.</p>}>
          <Show when={props.markdown} fallback={<GithubHtml html={props.html} projectId={props.projectId} />}>
            {(text) => (
              <div class="gh-written">
                <Markdown text={text()} done />
              </div>
            )}
          </Show>
        </Show>
      </div>
    </article>
  );
}

const eventIcons: Record<GithubEvent["kind"], GhIconName> = {
  labeled: "tag",
  unlabeled: "tag",
  assigned: "person",
  unassigned: "person",
  closed: "issueDone",
  reopened: "issue",
  referenced: "link",
  connected: "link",
  merged: "merged",
  review_requested: "eye",
};

function EventWords(props: { event: GithubEvent }) {
  const subject = () => props.event.subject ?? "";
  const label = () => <Label label={{ name: subject(), color: props.event.color ?? "" }} />;
  const self = () => props.event.subject !== undefined && props.event.subject === props.event.actor;
  return (
    <Switch>
      <Match when={props.event.kind === "labeled"}>added {label()}</Match>
      <Match when={props.event.kind === "unlabeled"}>removed {label()}</Match>
      <Match when={props.event.kind === "assigned" && self()}>assigned themselves</Match>
      <Match when={props.event.kind === "assigned"}>
        assigned <b>{subject()}</b>
      </Match>
      <Match when={props.event.kind === "unassigned"}>
        unassigned <b>{subject()}</b>
      </Match>
      <Match when={props.event.kind === "closed"}>closed this</Match>
      <Match when={props.event.kind === "reopened"}>reopened this</Match>
      <Match when={props.event.kind === "referenced"}>mentioned this in {subject()}</Match>
      <Match when={props.event.kind === "connected"}>linked {subject()}</Match>
      <Match when={props.event.kind === "merged"}>merged this</Match>
      <Match when={props.event.kind === "review_requested"}>
        asked <b>{subject()}</b> for a review
      </Match>
    </Switch>
  );
}

function EventRow(props: { event: GithubEvent }) {
  const now = useNow();
  return (
    <div class="gh-event">
      <span class="gh-event-icon">
        <GhIcon name={eventIcons[props.event.kind]} />
      </span>
      <Show when={props.event.actor}>
        {(actor) => <Avatar name={actor()} url={props.event.avatar_url} small />}
      </Show>
      <span>
        <Show when={props.event.actor}>
          {(actor) => (
            <>
              <b>{actor()}</b>{" "}
            </>
          )}
        </Show>
        <EventWords event={props.event} /> {ago(props.event.at_ms, now())}
      </span>
    </div>
  );
}

type HunkLine = { kind: LineKind; text: string; old?: number; new?: number };

/** How many lines of a review comment's hunk show: the ones just above the line it is about. */
const HUNK_TAIL = 6;

export function hunkLines(diffHunk: string): HunkLine[] {
  const [head, ...rest] = diffHunk.split("\n");
  const at = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(head ?? "");
  let old = Number(at?.[1] ?? 1);
  let now = Number(at?.[2] ?? 1);
  const lines: HunkLine[] = [];
  for (const raw of at === null ? [head ?? "", ...rest] : rest) {
    if (raw.startsWith("\\")) continue;
    if (raw.startsWith("+")) lines.push({ kind: "add", text: raw.slice(1), new: now++ });
    else if (raw.startsWith("-")) lines.push({ kind: "del", text: raw.slice(1), old: old++ });
    else lines.push({ kind: "context", text: raw.slice(1), old: old++, new: now++ });
  }
  return lines.slice(-HUNK_TAIL);
}

const signs: Record<LineKind, string> = { add: "+", del: "-", context: " " };

function ReviewThread(props: { comment: GithubReviewComment; projectId: string }) {
  return (
    <div class="gh-review-comment">
      <section class="diff-file gh-hunk" aria-label={`${props.comment.path}, ${props.comment.line === undefined ? "outdated" : `line ${props.comment.line}`}`}>
        <header class="diff-head">
          <GhIcon name="file" />
          <code class="diff-path" title={props.comment.path}>
            {props.comment.path}
          </code>
          <span class="gh-hunk-line">{props.comment.line === undefined ? "Outdated" : `line ${props.comment.line}`}</span>
        </header>
        <div class="diff-body">
          <div class="diff-lines">
            <For each={hunkLines(props.comment.diff_hunk)}>
              {(line) => (
                <div class={`diff-line diff-line-${line.kind}`}>
                  <span class="diff-num">{line.old ?? ""}</span>
                  <span class="diff-num">{line.new ?? ""}</span>
                  <span class="diff-sign">{signs[line.kind]}</span>
                  <span class="diff-text">{line.text}</span>
                </div>
              )}
            </For>
          </div>
        </div>
      </section>
      <GithubHtml html={props.comment.body_html} projectId={props.projectId} />
    </div>
  );
}

const reviewWords: Record<GithubReview["state"], string> = {
  approved: "Approved",
  changes_requested: "Changes requested",
  commented: "Commented",
  dismissed: "Dismissed",
};

function ReviewCard(props: { review: GithubReview; projectId: string }) {
  const now = useNow();
  return (
    <article class="gh-entry" aria-label={`${props.review.author} reviewed`}>
      <Avatar name={props.review.author} url={props.review.avatar_url} />
      <div class="gh-card">
        <div class="gh-card-head">
          <b>{props.review.author}</b> reviewed {ago(props.review.submitted_ms, now())}
          <span class={`gh-review-tag gh-review-${props.review.state}`}>{reviewWords[props.review.state]}</span>
        </div>
        <Show when={props.review.body_html.trim() !== ""}>
          <GithubHtml html={props.review.body_html} projectId={props.projectId} />
        </Show>
        <For each={props.review.comments}>{(comment) => <ReviewThread comment={comment} projectId={props.projectId} />}</For>
      </div>
    </article>
  );
}

function Comment(props: { comment: GithubComment; projectId: string }) {
  return (
    <CommentCard
      author={props.comment.author}
      avatar={props.comment.avatar_url}
      verb="commented"
      at={props.comment.created_ms}
      html={props.comment.body_html}
      markdown={props.comment.markdown}
      projectId={props.projectId}
      tag={associationWord(props.comment.association)}
    />
  );
}

/**
 * The body first, then comments, events and reviews oldest first, on one thread line; `afterBody`
 * (a pull request's checks) follows the body and `children` (the comment box) ends it.
 */
export function Timeline(props: {
  projectId: string;
  author: string;
  authorAvatar?: string;
  createdMs: number;
  bodyHtml: string;
  markdown?: string;
  entries: TimelineEntry[];
  /** Where the rest is, when GitHub sent only the first part. */
  moreUrl?: string;
  afterBody?: JSX.Element;
  children?: JSX.Element;
}) {
  return (
    <div class="gh-timeline">
      <CommentCard
        author={props.author}
        avatar={props.authorAvatar}
        verb="opened this"
        at={props.createdMs}
        html={props.bodyHtml}
        markdown={props.markdown}
        projectId={props.projectId}
      />
      {props.afterBody}
      <For each={props.entries}>
        {(entry) => (
          <Switch>
            <Match when={entry.type === "comment" && entry}>{(comment) => <Comment comment={comment()} projectId={props.projectId} />}</Match>
            <Match when={entry.type === "event" && entry}>{(event) => <EventRow event={event()} />}</Match>
            <Match when={entry.type === "review" && entry}>{(review) => <ReviewCard review={review()} projectId={props.projectId} />}</Match>
          </Switch>
        )}
      </For>
      <Show when={props.moreUrl}>
        {(url) => (
          <p class="gh-more-on-github">
            The rest is on GitHub.{" "}
            <button type="button" class="gh-link" onClick={() => openLink(url())}>
              Open it there
            </button>
          </p>
        )}
      </Show>
      {props.children}
    </div>
  );
}
