import type { GithubReactionKind } from "../protocol/GithubReactionKind";

/** GitHub's eight, in its order. */
export const REACTIONS: { kind: GithubReactionKind; emoji: string; name: string }[] = [
  { kind: "thumbs_up", emoji: "👍", name: "Thumbs up" },
  { kind: "thumbs_down", emoji: "👎", name: "Thumbs down" },
  { kind: "laugh", emoji: "😄", name: "Laugh" },
  { kind: "hooray", emoji: "🎉", name: "Hooray" },
  { kind: "confused", emoji: "😕", name: "Confused" },
  { kind: "heart", emoji: "❤️", name: "Heart" },
  { kind: "rocket", emoji: "🚀", name: "Rocket" },
  { kind: "eyes", emoji: "👀", name: "Eyes" },
];
