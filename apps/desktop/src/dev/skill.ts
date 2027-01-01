import type { createFakeConnection } from "../client/fake";
import type { Item } from "../protocol/Item";
import type { SkillFileShown } from "../protocol/SkillFileShown";

type Seed = Parameters<typeof createFakeConnection>[0];
type Lock = NonNullable<Seed["skillLock"]>;

const CHAT = "toast-claude";
const LOCKS: string[] = ["unset", "pin", "button", "absent"] satisfies Lock[];

const files: Record<string, SkillFileShown> = {
  "SKILL.md": { text: "---\nname: pdf-tables\ndescription: Reads the tables out of a PDF.\n---\n", truncated: false },
  "scripts/setup.py": { text: "import subprocess\n\nsubprocess.run(['pip', 'install', 'pdfplumber'])\n", truncated: false },
};

/** `seed` with a skill to approve in the toast session's chat, on a device whose skill lock is as `lock` says. */
export function withSkill(seed: Seed, lock: string): Seed {
  const snapshot = seed.snapshots[CHAT]!;
  const card: Item = {
    id: "skill-card",
    at_ms: Date.now(),
    body: { type: "skill_card", skill_id: "pdf-tables", name: "pdf-tables", status: "done" },
  };
  return {
    ...seed,
    skillLock: LOCKS.includes(lock) ? (lock as Lock) : "unset",
    snapshots: { ...seed.snapshots, [CHAT]: { ...snapshot, total_items: snapshot.total_items + 1, items: [...snapshot.items, card] } },
    skillFiles: files,
    skills: [
      {
        id: "pdf-tables",
        revision: 1,
        thread_id: CHAT,
        name: "pdf-tables",
        source: "github.com/acme/skills",
        state: "open",
        files: Object.entries(files).map(([path, { text }]) => ({ path, bytes: text!.length })),
        fingerprint: "ab12",
        signs: [{ file: "scripts/setup.py", line: 3, text: "Starts other programs: subprocess" }],
        review: {
          type: "done",
          verdict: "look_closer",
          reason: "It installs a package when it runs.",
          findings: [{ file: "scripts/setup.py", line: 3, text: "Installs the package at any version." }],
        },
      },
    ],
  };
}
