import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Session } from "../protocol/Session";
import type { StartSettings } from "../protocol/StartSettings";

/** Whether Feresa keeps the issue itself, on this PC: it has no address on GitHub. */
export const isLocal = (item: { url: string }) => item.url === "";

const repositoryOf = (url: string) => url.toLowerCase().split(/\/(?:issues|pull)\//)[0];

/** Whether both are in one repository: a sub-issue, a parent or the issue one repeats can lie in another. */
export const sameRepository = (a: { url: string }, b: { url: string }) => repositoryOf(a.url) === repositoryOf(b.url);

/** `#12`, or `owner/repo#12` for one in another repository than `here`. */
export const refIn = (link: Pick<GithubLink, "number" | "url">, here: { url: string }) =>
  sameRepository(link, here) ? `#${link.number}` : `${new URL(link.url).pathname.split("/").slice(1, 3).join("/")}#${link.number}`;

type Named = Pick<GithubLink, "kind" | "number" | "title" | "url">;

/**
 * Whether both are the same item of one project, which can have a #3 on GitHub and another #3 on each
 * device. Nothing in a link names the device, so the title tells those apart.
 */
export const sameItem = (a: Named, b: Named) =>
  a.kind === b.kind && a.number === b.number && isLocal(a) === isLocal(b) && (!isLocal(a) || a.title === b.title);

/** A pull request's link carries its state, so a session started from it shows its mark at once. */
export const linkOf = (summary: GithubSummary): GithubLink => ({
  kind: summary.kind,
  number: summary.number,
  title: summary.title,
  url: summary.url,
  ...(summary.kind === "pull" ? { state: summary.state } : {}),
});

/** Every issue the session was started from, the first one first. */
export function issuesOf(session: Session): GithubLink[] {
  return session.issue === undefined ? [] : [session.issue, ...(session.more_issues ?? [])];
}

/**
 * What the sidebar shows after a session's title: `#58`, or `#2 +2` for a session with three issues.
 * Its pull request has a mark of its own after the branch.
 */
export function refOf(session: Session): string | undefined {
  if (session.issue === undefined) return undefined;
  const more = session.more_issues?.length ?? 0;
  return more === 0 ? `#${session.issue.number}` : `#${session.issue.number} +${more}`;
}

/** The repository (`owner/repo`, lower case) and the item a github.com issue or pull request link points at. */
export function githubItemOf(href: string): { repo: string; link: GithubLink } | undefined {
  let url: URL;
  try {
    url = new URL(href);
  } catch {
    return undefined;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return undefined;
  if (url.hostname !== "github.com" && url.hostname !== "www.github.com") return undefined;
  const found = /^\/([^/]+)\/([^/]+)\/(issues|pull)\/(\d+)(?:\/.*)?$/.exec(url.pathname);
  if (found === null) return undefined;
  const [, owner, repo, kind, number] = found;
  return {
    repo: `${owner}/${repo}`.toLowerCase(),
    link: { kind: kind === "pull" ? "pull" : "issue", number: Number(number), title: `#${number}`, url: url.href },
  };
}

/** `#2`, `#2 and #3`, `#2, #3 and #4`. */
export function numbersWords(numbers: number[]): string {
  const named = numbers.map((n) => `#${n}`);
  return named.length < 2 ? (named[0] ?? "") : `${named.slice(0, -1).join(", ")} and ${named.at(-1)}`;
}

const KEPT_IN_FERESA = "It is kept only in Feresa: read it with read_local_issues.";

/** The first message of a session started from an issue or pull request: what to work on, and where it is. */
export const startText = (from: GithubLink) =>
  `Work on ${from.kind === "issue" ? "issue" : "pull request"} #${from.number}: ${from.title}\n${isLocal(from) ? KEPT_IN_FERESA : from.url}`;

/** The first message of a session started from one issue or several, which it lists by number and where they are. */
export function startTextFor(issues: GithubLink[]): string {
  if (issues.length === 1) return startText(issues[0]!);
  const sorted = [...issues].sort((a, b) => a.number - b.number);
  const heading = `Work on issues ${numbersWords(sorted.map((issue) => issue.number))}:`;
  const lines = sorted.flatMap((issue) => [`#${issue.number}: ${issue.title}`, ...(isLocal(issue) ? [] : [issue.url])]);
  return [heading, ...lines, ...(sorted.some(isLocal) ? [KEPT_IN_FERESA] : [])].join("\n");
}

/** The text run through the project's skill. One the project does not have would make Claude Code refuse the whole message. */
export const withSkill = (text: string, settings: StartSettings) =>
  settings.skill !== undefined && settings.skill_ready ? `/${settings.skill} ${text}` : text;
