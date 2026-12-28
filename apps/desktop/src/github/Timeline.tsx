import { createMemo, For, type JSX, Match, Show, Switch } from "solid-js";
import "../chat/DiffView.css";
import { openLink } from "../chat/links";
import type { GithubAround } from "../protocol/GithubAround";
import type { GithubComment } from "../protocol/GithubComment";
import type { GithubEvent } from "../protocol/GithubEvent";
import type { GithubReview } from "../protocol/GithubReview";
import type { GithubReviewComment } from "../protocol/GithubReviewComment";
import type { LineKind } from "../protocol/LineKind";
import type { TimelineEntry } from "../protocol/TimelineEntry";
import { useNow } from "../state/clock";
import { Avatar } from "./Avatar";
import { ago, associationWord } from "./format";
import type { GithubItem } from "./applied";
import { GhIcon, type GhIconName } from "./icons";
import { BODY, focusIfLost, type ItemTools, TITLE } from "./itemTools";
import { Each, Label } from "./parts";
import { TextBody, TextEditor } from "./TextBody";
import { TextMenu } from "./TextMenu";

/** A comment card; the body of the issue or pull request is the first one. */
function CommentCard(props: {
  id: string;
  author: string;
  avatar?: string;
  verb: string;
  at: number;
  html: string;
  markdown?: string;
  around: GithubAround;
  projectId: string;
  tag?: string;
  tools: ItemTools;
}) {
  const now = useNow();
  let more: HTMLButtonElement | undefined;
  return (
    <article class="gh-entry" aria-label={`${props.author} ${props.verb}`}>
      <Avatar name={props.author} url={props.avatar} />
      <div class="gh-card">
        <div class="gh-card-head">
          <b>{props.author}</b> {props.verb} {ago(props.at, now())}
          <Show when={props.around.edited}> · edited</Show>
          <Show when={props.tag}>{(tag) => <span class="gh-tag">{tag()}</span>}</Show>
          <TextMenu
            id={props.id}
            author={props.author}
            markdown={props.markdown}
            around={props.around}
            tools={props.tools}
            ref={(button) => (more = button)}
          />
        </div>
        <TextBody
          id={props.id}
          html={props.html}
          markdown={props.markdown}
          around={props.around}
          projectId={props.projectId}
          tools={props.tools}
          empty="No description."
          onEdited={() => focusIfLost(more)}
        />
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
  renamed: "pencil",
  milestoned: "flag",
  demilestoned: "flag",
  locked: "lock",
  unlocked: "lock",
  pinned: "pin",
  unpinned: "pin",
  sub_issue_added: "subs",
  sub_issue_removed: "subs",
};
/** One closed for another reason than that the work is done says which. */
const iconOf = (event: GithubEvent): GhIconName => (event.kind === "closed" && event.subject !== undefined ? "issueSkipped" : eventIcons[event.kind]);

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
      <Match when={props.event.kind === "closed" && props.event.subject}>closed this as {subject()}</Match>
      <Match when={props.event.kind === "closed"}>closed this</Match>
      <Match when={props.event.kind === "reopened"}>reopened this</Match>
      <Match when={props.event.kind === "referenced"}>mentioned this in {subject()}</Match>
      <Match when={props.event.kind === "connected"}>linked {subject()}</Match>
      <Match when={props.event.kind === "merged"}>merged this</Match>
      <Match when={props.event.kind === "review_requested"}>
        asked <b>{subject()}</b> for a review
      </Match>
      <Match when={props.event.kind === "renamed"}>
        renamed this to <b>{subject()}</b>
      </Match>
      <Match when={props.event.kind === "milestoned"}>
        put this in the milestone <b>{subject()}</b>
      </Match>
      <Match when={props.event.kind === "demilestoned"}>
        took this out of the milestone <b>{subject()}</b>
      </Match>
      <Match when={props.event.kind === "locked"}>locked the conversation</Match>
      <Match when={props.event.kind === "unlocked"}>unlocked the conversation</Match>
      <Match when={props.event.kind === "pinned"}>pinned this</Match>
      <Match when={props.event.kind === "unpinned"}>unpinned this</Match>
      <Match when={props.event.kind === "sub_issue_added"}>added the sub-issue {subject()}</Match>
      <Match when={props.event.kind === "sub_issue_removed"}>took out the sub-issue {subject()}</Match>
    </Switch>
  );
}

function EventRow(props: { event: GithubEvent }) {
  const now = useNow();
  return (
    <div class="gh-event">
      <span class="gh-event-icon">
        <GhIcon name={iconOf(props.event)} />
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

function ReviewThread(props: { comment: GithubReviewComment; projectId: string; tools: ItemTools }) {
  let more: HTMLButtonElement | undefined;
  return (
    <div class="gh-review-comment">
      <section class="diff-file gh-hunk" aria-label={`${props.comment.path}, ${props.comment.line === undefined ? "outdated" : `line ${props.comment.line}`}`}>
        <header class="diff-head">
          <GhIcon name="file" />
          <code class="diff-path" title={props.comment.path}>
            {props.comment.path}
          </code>
          <span class="gh-hunk-line">{props.comment.line === undefined ? "Outdated" : `line ${props.comment.line}`}</span>
          <TextMenu
            id={props.comment.id}
            author={props.comment.author}
            markdown={props.comment.markdown}
            around={props.comment.around}
            tools={props.tools}
            ref={(button) => (more = button)}
          />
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
      <TextBody
        id={props.comment.id}
        html={props.comment.body_html}
        markdown={props.comment.markdown}
        around={props.comment.around}
        projectId={props.projectId}
        tools={props.tools}
        onEdited={() => focusIfLost(more)}
      />
    </div>
  );
}

const reviewWords: Record<GithubReview["state"], string> = {
  approved: "Approved",
  changes_requested: "Changes requested",
  commented: "Commented",
  dismissed: "Dismissed",
};

function ReviewCard(props: { review: GithubReview; projectId: string; tools: ItemTools }) {
  const now = useNow();
  let more: HTMLButtonElement | undefined;
  return (
    <article class="gh-entry" aria-label={`${props.review.author} reviewed`}>
      <Avatar name={props.review.author} url={props.review.avatar_url} />
      <div class="gh-card">
        <div class="gh-card-head">
          <b>{props.review.author}</b> reviewed {ago(props.review.submitted_ms, now())}
          <Show when={props.review.around.edited}> · edited</Show>
          <span class={`gh-review-tag gh-review-${props.review.state}`}>{reviewWords[props.review.state]}</span>
          <TextMenu
            id={props.review.id}
            author={props.review.author}
            markdown={props.review.markdown}
            around={props.review.around}
            tools={props.tools}
            ref={(button) => (more = button)}
          />
        </div>
        <TextBody
          id={props.review.id}
          html={props.review.body_html}
          markdown={props.review.markdown}
          around={props.review.around}
          projectId={props.projectId}
          tools={props.tools}
          onEdited={() => focusIfLost(more)}
        />
        <Each of={props.review.comments} key={(comment) => comment.id}>
          {(comment) => <ReviewThread comment={comment()} projectId={props.projectId} tools={props.tools} />}
        </Each>
      </div>
    </article>
  );
}

function Comment(props: { comment: GithubComment; projectId: string; tools: ItemTools }) {
  return (
    <CommentCard
      id={props.comment.id}
      author={props.comment.author}
      avatar={props.comment.avatar_url}
      verb="commented"
      at={props.comment.created_ms}
      html={props.comment.body_html}
      markdown={props.comment.markdown}
      around={props.comment.around}
      projectId={props.projectId}
      tag={associationWord(props.comment.association)}
      tools={props.tools}
    />
  );
}

/** The entry when it is of that type, which TypeScript does not see through an accessor. */
const asType = <T extends TimelineEntry["type"]>(entry: TimelineEntry, type: T) =>
  entry.type === type ? (entry as Extract<TimelineEntry, { type: T }>) : undefined;

const entryKey = (entry: TimelineEntry) =>
  entry.type === "event" ? `${entry.kind} ${entry.at_ms} ${entry.actor} ${entry.subject}` : `${entry.type} ${entry.id}`;

const idsIn = (entries: TimelineEntry[]) =>
  entries.flatMap((entry) => (entry.type === "event" ? [] : entry.type === "comment" ? entry.id : [entry.id, ...entry.comments.map((comment) => comment.id)]));

/**
 * The body first, then comments, events and reviews oldest first, on one thread line; `afterBody`
 * (a pull request's checks, an issue's sub-issues) follows the body and `children` (the comment box) ends it.
 */
export function Timeline(props: { projectId: string; item: GithubItem; tools: ItemTools; afterBody?: JSX.Element; children?: JSX.Element }) {
  const summary = () => props.item.summary;
  /** Edits of comments that somebody deleted meanwhile, whose text only the owner may throw away. */
  const orphans = createMemo(() => {
    const there = new Set([TITLE, BODY, ...idsIn(props.item.timeline)]);
    return Object.keys(props.tools.edits()).filter((id) => !there.has(id));
  });
  return (
    <div class="gh-timeline">
      <CommentCard
        id={BODY}
        author={summary().author}
        avatar={summary().avatar_url}
        verb="opened this"
        at={summary().created_ms}
        html={props.item.body_html}
        markdown={props.item.markdown}
        around={props.item.around}
        projectId={props.projectId}
        tools={props.tools}
      />
      {props.afterBody}
      <Each of={props.item.timeline} key={entryKey}>
        {(entry) => (
          <Switch>
            <Match when={asType(entry(), "comment")}>
              {(comment) => <Comment comment={comment()} projectId={props.projectId} tools={props.tools} />}
            </Match>
            <Match when={asType(entry(), "event")}>{(event) => <EventRow event={event()} />}</Match>
            <Match when={asType(entry(), "review")}>
              {(review) => <ReviewCard review={review()} projectId={props.projectId} tools={props.tools} />}
            </Match>
          </Switch>
        )}
      </Each>
      <For each={orphans()}>
        {(id) => (
          <div class="gh-orphan">
            <TextEditor id={id} tools={props.tools} />
          </div>
        )}
      </For>
      <Show when={props.item.more_on_github}>
        <p class="gh-more-on-github">
          The rest is on GitHub.{" "}
          <button type="button" class="gh-link" onClick={() => openLink(summary().url)}>
            Open it there
          </button>
        </p>
      </Show>
      <Show when={props.item.details.locked}>
        <p class="gh-more-on-github">Locked: only people with write access can comment.</p>
      </Show>
      {props.children}
    </div>
  );
}
