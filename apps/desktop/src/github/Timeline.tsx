import { createMemo, For, type JSX, Match, Show, Switch } from "solid-js";
import "../chat/DiffView.css";
import { openLink } from "../chat/links";
import type { GithubComment } from "../protocol/GithubComment";
import type { GithubEvent } from "../protocol/GithubEvent";
import type { GithubReview } from "../protocol/GithubReview";
import type { GithubReviewComment } from "../protocol/GithubReviewComment";
import type { LineKind } from "../protocol/LineKind";
import type { TimelineEntry } from "../protocol/TimelineEntry";
import { useNow } from "../state/clock";
import { Each, idOf } from "../ui/Each";
import { Avatar } from "./Avatar";
import { ago, associationWord } from "./format";
import type { GithubItem } from "./applied";
import { GhIcon, type GhIconName } from "./icons";
import { BODY, focusIfLost, type ItemTools, TITLE } from "./itemTools";
import { createOutsideText, OutsideMark, OutsideNote } from "./OutsideText";
import { Label } from "./parts";
import { TextBody, TextEditor, type Written } from "./TextBody";
import { TextMenu } from "./TextMenu";

const EMPTY = "No description.";

/** A comment or a review; the body of the issue or pull request is the first one. */
function TextCard(props: {
  text: Written & { avatar_url?: string };
  verb: string;
  at: number;
  /** At the end of its head. */
  tag?: JSX.Element;
  empty?: string;
  projectId: string;
  tools: ItemTools;
  children?: JSX.Element;
}) {
  const now = useNow();
  const outside = createOutsideText(props);
  let more: HTMLButtonElement | undefined;
  return (
    <article class="gh-entry" aria-label={`${props.text.author} ${props.verb}`}>
      <Avatar name={props.text.author} url={props.text.avatar_url} />
      <div class="gh-card" classList={{ "gh-shady": outside.shady() }}>
        <div class="gh-card-head ui-row">
          <b>{props.text.author}</b> {props.verb} {ago(props.at, now())}
          <Show when={props.text.around.edited}> · edited</Show>
          {props.tag}
          <OutsideMark text={outside} />
          <TextMenu text={props.text} tools={props.tools} ref={(button) => (more = button)} />
        </div>
        <OutsideNote text={outside} />
        <Show when={outside.unfolded()}>
          <TextBody text={props.text} projectId={props.projectId} tools={props.tools} empty={props.empty} onEdited={() => focusIfLost(more)} />
        </Show>
        {props.children}
      </div>
    </article>
  );
}

/** What each says before its subject, how the subject shows, and what comes after it. */
const events: Record<GithubEvent["kind"], { icon: GhIconName; words: string; subject?: "bold" | "label" | "plain"; after?: string }> = {
  labeled: { icon: "tag", words: "added ", subject: "label" },
  unlabeled: { icon: "tag", words: "removed ", subject: "label" },
  assigned: { icon: "person", words: "assigned ", subject: "bold" },
  unassigned: { icon: "person", words: "unassigned ", subject: "bold" },
  closed: { icon: "issueDone", words: "closed this" },
  reopened: { icon: "issue", words: "reopened this" },
  referenced: { icon: "link", words: "mentioned this in ", subject: "plain" },
  connected: { icon: "link", words: "linked ", subject: "plain" },
  merged: { icon: "merged", words: "merged this" },
  review_requested: { icon: "eye", words: "asked ", subject: "bold", after: " for a review" },
  renamed: { icon: "pencil", words: "renamed this to ", subject: "bold" },
  milestoned: { icon: "flag", words: "put this in the milestone ", subject: "bold" },
  demilestoned: { icon: "flag", words: "took this out of the milestone ", subject: "bold" },
  locked: { icon: "lock", words: "locked the conversation" },
  unlocked: { icon: "lock", words: "unlocked the conversation" },
  pinned: { icon: "pin", words: "pinned this" },
  unpinned: { icon: "pin", words: "unpinned this" },
  sub_issue_added: { icon: "subs", words: "added the sub-issue ", subject: "plain" },
  sub_issue_removed: { icon: "subs", words: "took out the sub-issue ", subject: "plain" },
};
/** One closed for another reason than that the work is done says which. */
const closedAs = { icon: "issueSkipped", words: "closed this as ", subject: "plain", after: undefined } as const;
const told = (event: GithubEvent) => (event.kind === "closed" && event.subject !== undefined ? closedAs : events[event.kind]);

function EventWords(props: { event: GithubEvent }) {
  const subject = () => props.event.subject ?? "";
  const self = () => props.event.kind === "assigned" && props.event.subject !== undefined && props.event.subject === props.event.actor;
  return (
    <Show when={!self()} fallback="assigned themselves">
      {told(props.event).words}
      <Switch>
        <Match when={told(props.event).subject === "bold"}>
          <b>{subject()}</b>
        </Match>
        <Match when={told(props.event).subject === "label"}>
          <Label label={{ name: subject(), color: props.event.color ?? "" }} />
        </Match>
        <Match when={told(props.event).subject}>{subject()}</Match>
      </Switch>
      {told(props.event).after}
    </Show>
  );
}

function EventRow(props: { event: GithubEvent }) {
  const now = useNow();
  return (
    <div class="gh-event ui-row">
      <span class="gh-event-icon ui-center">
        <GhIcon name={told(props.event).icon} />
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
  const outside = createOutsideText({
    get text() {
      return props.comment;
    },
    tools: props.tools,
  });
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
          <TextMenu text={props.comment} tools={props.tools} ref={(button) => (more = button)} />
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
      <OutsideMark text={outside} />
      <OutsideNote text={outside} />
      <Show when={outside.unfolded()}>
        <TextBody text={props.comment} projectId={props.projectId} tools={props.tools} onEdited={() => focusIfLost(more)} />
      </Show>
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
  return (
    <TextCard
      text={props.review}
      verb="reviewed"
      at={props.review.submitted_ms}
      tag={<span class={`gh-review-tag ui-inline gh-review-${props.review.state}`}>{reviewWords[props.review.state]}</span>}
      projectId={props.projectId}
      tools={props.tools}
    >
      <Each of={props.review.comments} key={idOf}>
        {(comment) => <ReviewThread comment={comment()} projectId={props.projectId} tools={props.tools} />}
      </Each>
    </TextCard>
  );
}

function Comment(props: { comment: GithubComment; projectId: string; tools: ItemTools }) {
  return (
    <TextCard
      text={props.comment}
      verb="commented"
      at={props.comment.created_ms}
      tag={<Show when={associationWord(props.comment.association)}>{(tag) => <span class="gh-tag">{tag()}</span>}</Show>}
      empty={EMPTY}
      projectId={props.projectId}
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
  const leftOut = () => {
    const count = props.item.left_out?.count;
    return count && `${summary().kind === "pull" ? "Up to " : ""}${count} ${count === 1 ? "entry is" : "entries are"} only on GitHub.`;
  };
  /** Edits of comments that somebody deleted meanwhile, whose text only the owner may throw away. */
  const orphans = createMemo(() => {
    const there = new Set([TITLE, BODY, ...idsIn(props.item.timeline)]);
    return Object.keys(props.tools.edits()).filter((id) => !there.has(id));
  });
  return (
    <div class="gh-timeline">
      <TextCard
        text={{ ...props.item, id: BODY, author: summary().author, avatar_url: summary().avatar_url }}
        verb="opened this"
        at={summary().created_ms}
        empty={EMPTY}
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
          {leftOut() ?? "The rest is on GitHub."}{" "}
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
