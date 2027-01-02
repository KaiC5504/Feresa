//! What agents are told of Feresa, one record per area of its features. The list every chat gets,
//! the rules of its subagents and the guides are all built from `AREAS`; the tests here fail when
//! an area leaves something out. How to add one: docs/decisions.md §3.

use std::path::{Path, PathBuf};

use crate::issue_rules::issue_rules;

const LIST_BEGINS: &str = "What to use when in Feresa, the app the owner runs this chat in:\n";
const LIST_ENDS: &str = "Before testing a page in steps, writing an issue or cleaning up a session, read its guide once.\nGuides: ";
const AGENTS_BEGIN: &str =
    "From Feresa, the app the owner runs this chat in, to every agent at work in it:\n";
const AGENTS_END: &str = "- When Feresa stops a command, its answer names what to use: do that, and never get the same done another way.";

pub(crate) struct Area {
    #[cfg_attr(not(test), expect(dead_code, reason = "for the tests"))]
    name: &'static str,
    #[cfg_attr(not(test), expect(dead_code, reason = "for the tests"))]
    tools: &'static [&'static str],
    main: Main,
    agents: Agents,
    guide: Option<Guide>,
    /// How each reason begins that a call in this area is refused or held with.
    #[cfg_attr(not(test), expect(dead_code, reason = "for the tests"))]
    refuses: &'static [&'static str],
}

/// Where a chat's agent learns of the area before it can be refused anything there.
enum Main {
    /// A line of the list every chat gets.
    Line(When, &'static str),
    /// `guides/rules.md`.
    Rules,
    /// Another place, which this names.
    Elsewhere(#[cfg_attr(not(test), expect(dead_code, reason = "for the tests"))] &'static str),
}

/// What the agents a chat's agent starts are told, who get neither the list nor the rules.
enum Agents {
    Line(When, &'static str),
    /// Nothing, and why they can do without.
    Nothing(#[cfg_attr(not(test), expect(dead_code, reason = "for the tests"))] &'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum When {
    Always,
    /// Skills are approved in Feresa on this PC.
    SkillLock,
    /// An iPhone is paired.
    Phone,
    /// The project is a Godot game.
    Godot,
    /// The project has an iPhone app.
    Ios,
}

pub(crate) struct Guide {
    pub topic: &'static str,
    /// What it is about, for the description of the tool that opens it.
    pub about: &'static str,
    pub text: &'static str,
}

/// What holds where a text is given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Here {
    pub skill_lock: bool,
    pub phone: bool,
    pub godot: bool,
    pub ios: bool,
}

impl Here {
    fn is(self, when: When) -> bool {
        match when {
            When::Always => true,
            When::SkillLock => self.skill_lock,
            When::Phone => self.phone,
            When::Godot => self.godot,
            When::Ios => self.ios,
        }
    }
}

/// In the order they are told.
const AREAS: &[Area] = &[
    Area {
        name: "commands",
        tools: &[],
        main: Main::Rules,
        agents: Agents::Line(
            When::Always,
            "Every command: describe its purpose in plain words, no code.",
        ),
        guide: None,
        refuses: &["The owner sees what runs in the background"],
    },
    Area {
        name: "long waits",
        tools: &[],
        main: Main::Line(
            When::Always,
            "Waiting for something that can take a minute or more, such as a release that is built elsewhere: in the background, never in a loop or a sleep the chat stands still for.",
        ),
        agents: Agents::Nothing("the owner does not write to them, so they may wait"),
        guide: None,
        refuses: &["It can wait for a minute or more"],
    },
    Area {
        name: "browser",
        tools: &[
            "browser_open",
            "browser_read",
            "browser_act",
            "browser_screenshot",
            "browser_script",
            "browser_log",
        ],
        main: Main::Line(
            When::Always,
            "Opening, showing, testing or screenshotting a web page, dev server or HTML file, one you made too, or when the owner says \"the browser\": browser_open, then the other browser_ tools. Never use Start-Process, Chrome, Playwright or another browser tool, unless it fails at it or the owner names another; then say why in one line. Not for plain HTTP calls, facts or the project's own tests.",
        ),
        agents: Agents::Line(
            When::Always,
            "Opening or testing a web page, dev server or HTML file: the feresa server's browser_open, then its other browser_ tools. Not Start-Process, Chrome or Playwright, unless Feresa's browser fails at it or your task names another. Read the guide browser once before several steps. Not for plain HTTP calls or the project's own test suite.",
        ),
        guide: Some(Guide {
            topic: "browser",
            about: "using, testing and showing pages",
            text: include_str!("guides/browser.md"),
        }),
        refuses: &["it opens the page outside Feresa"],
    },
    Area {
        name: "simulator",
        tools: &["simulator_open", "simulator_look", "simulator_act"],
        main: Main::Line(
            When::Always,
            "An app in the iOS simulator on the Mac: simulator_open, then simulator_look and simulator_act. Never open Simulator.app.",
        ),
        agents: Agents::Line(
            When::Ios,
            "The iOS simulator: simulator_open, then simulator_look and simulator_act. Never open Simulator.app.",
        ),
        guide: None,
        refuses: &[
            "it opens Simulator.app",
            "the owner follows the simulator",
            "Android emulators never run on the Mac",
        ],
    },
    Area {
        name: "screen",
        tools: &["screen_open", "screen_look", "screen_act"],
        main: Main::Line(
            When::Always,
            "The screen of the owner's other computers: screen_open, then screen_look and screen_act. For commands there, the guide devices.",
        ),
        agents: Agents::Nothing("the main agent works another computer's screen itself"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "godot",
        tools: &["app_open", "app_look", "app_act"],
        main: Main::Line(
            When::Always,
            "A Godot project or its editor: app_open, then app_look and app_act. Never its window by hand; headless is fine.",
        ),
        agents: Agents::Line(
            When::Godot,
            "Running a Godot project or its editor: app_open, then app_look and app_act. Never its window by hand; headless is fine.",
        ),
        guide: None,
        refuses: &["Godot's window belongs in the session's app tab"],
    },
    Area {
        name: "writing issues",
        tools: &[
            "draft_issue",
            "update_draft_issue",
            "post_issue",
            "change_issue",
            "read_local_issues",
            "update_local_issue",
        ],
        main: Main::Line(
            When::Always,
            "Writing issues: draft_issue, which posts what you found yourself and can't fix in your work; post_issue only when the owner asks. Never gh. Without a GitHub remote: read_local_issues, update_local_issue.",
        ),
        agents: Agents::Nothing("they report what they find, and the main agent files it"),
        guide: Some(Guide {
            topic: "issues",
            about: "writing GitHub issues",
            text: concat!(include_str!("guides/issues.md"), issue_rules!()),
        }),
        refuses: &[
            "this project's issues go through Feresa",
            "the title of this project's issue",
        ],
    },
    Area {
        name: "reading issues",
        tools: &["read_issue"],
        main: Main::Line(
            When::Always,
            "Reading this project's GitHub issues and pull requests: read_issue, never gh.",
        ),
        agents: Agents::Nothing("the main agent's brief holds what the issue says"),
        guide: None,
        refuses: &["it would also give you what strangers wrote there"],
    },
    Area {
        name: "batches",
        tools: &["propose_issue_batch"],
        main: Main::Line(
            When::Always,
            "Issues to work on together: propose_issue_batch.",
        ),
        agents: Agents::Nothing("a card for the owner is the main agent's to show"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "finishing",
        tools: &["finish_session"],
        main: Main::Line(
            When::Always,
            "Work finished, or the owner asks if the session can be removed: finish_session.",
        ),
        agents: Agents::Nothing("the main agent ends the session"),
        guide: Some(Guide {
            topic: "finish",
            about: "ending the session and cleaning up",
            text: include_str!("guides/finish.md"),
        }),
        refuses: &[
            "{why}. Remove only what this session made",
            "this session still uses {path}",
            "/tmp can hold other sessions' files",
            "{why}. A move can only give a file in it another name",
            "{why}. Leave its place and name as they are",
            "it does not name the branches it {does}",
        ],
    },
    Area {
        name: "merging",
        tools: &["merge_when_passed", "propose_after_merge"],
        main: Main::Line(
            When::Always,
            "A pull request of yours that you may merge: merge_when_passed right after the push, then end your turn. Never wait for its checks. Without a GitHub remote: call it once your work is in the main branch. What must run after every merge, such as a build or the install of an iPhone app: propose_after_merge.",
        ),
        agents: Agents::Nothing("the main agent pushes and merges"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "deleting folders",
        tools: &["ask_to_delete"],
        main: Main::Line(
            When::Always,
            "Feresa stopped you from deleting a folder the owner wants gone: ask_to_delete.",
        ),
        agents: Agents::Nothing("a card for the owner is the main agent's to show"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "files for the owner",
        tools: &["open_file"],
        main: Main::Line(
            When::Always,
            "A file needs the owner, such as a key only they have or a text to check: open_file, at the line, instead of asking them.",
        ),
        agents: Agents::Nothing("the main agent asks the owner"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "programs",
        tools: &["list_programs", "stop_program"],
        main: Main::Line(
            When::Always,
            "Checking or stopping what you started: list_programs, stop_program. Never find or stop processes by name.",
        ),
        agents: Agents::Line(
            When::Always,
            "Whether something you started still runs, and stopping it: list_programs, stop_program, never a search of processes.",
        ),
        guide: None,
        refuses: &["it ends every program it finds by name"],
    },
    Area {
        name: "missing tools",
        tools: &[],
        main: Main::Line(
            When::Always,
            "A program or library is missing: say so, or install it where the project's and the owner's rules allow it. Never quietly work around it.",
        ),
        agents: Agents::Line(When::Always, "Missing tool: say so in your report."),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "skills",
        tools: &["propose_skill"],
        main: Main::Line(
            When::SkillLock,
            "Installing or updating a skill: propose_skill.",
        ),
        agents: Agents::Nothing("a card for the owner is the main agent's to show"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "the iPhone app's log",
        tools: &["phone_log"],
        main: Main::Line(When::Phone, "iPhone app problems: phone_log."),
        agents: Agents::Nothing("the main agent's brief names it when a task needs it"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "moving",
        tools: &["move_session"],
        main: Main::Line(
            When::Always,
            "Moving this session to another device: move_session, only when the owner asks.",
        ),
        agents: Agents::Nothing("the owner asks the main agent"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "heavy commands",
        tools: &[],
        main: Main::Line(
            When::Always,
            "Heavy builds or tests: start them as usual. Feresa holds one that is better off on another device and says how to run it there. If the owner names a device for them, read the guide devices first, and tell the agents you start.",
        ),
        agents: Agents::Nothing("the main agent tells them which device the owner named"),
        guide: Some(Guide {
            topic: "devices",
            about: "running heavy commands on another of the owner's devices",
            text: include_str!("guides/devices.md"),
        }),
        refuses: &["This PC is full", "Whole test runs go to the"],
    },
    Area {
        name: "progress",
        tools: &["set_progress"],
        main: Main::Rules,
        agents: Agents::Line(
            When::Always,
            "Leave set_progress alone: it is the main agent's.",
        ),
        guide: None,
        refuses: &[
            "The owner follows your work as Progress",
            "Progress has not moved for a while",
        ],
    },
    Area {
        name: "projects from a chat",
        tools: &["propose_project"],
        main: Main::Elsewhere("guides/chats.md, which a chat without a project gets"),
        agents: Agents::Nothing("a card for the owner is the main agent's to show"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "fixing what keeps failing",
        tools: &["failure_fixed"],
        main: Main::Elsewhere("the message that starts the session"),
        agents: Agents::Nothing("the main agent says when it is fixed"),
        guide: None,
        refuses: &[],
    },
    Area {
        name: "merging by itself",
        tools: &[],
        main: Main::Elsewhere("the message that starts a session which works through issues"),
        agents: Agents::Nothing("the main agent merges"),
        guide: None,
        refuses: &[
            "merge the pull request with",
            "in this session work reaches the main branch only through",
            "a push starts new checks",
            "this session may merge only the pull request of its own branch",
            "this session's branch has no pull request",
            "merge with --merge",
            "it could not see whether the checks of",
            "no check of #{number} has started yet",
            "checks of #{number}",
        ],
    },
    Area {
        name: "strangers' code",
        tools: &[],
        main: Main::Elsewhere("the question to the owner that such a command brings up"),
        agents: Agents::Nothing("their commands bring up the same question"),
        guide: None,
        refuses: &[
            "it would bring code by somebody other than the owner",
            "the session has the code of {whose}",
        ],
    },
];

/// Which tool to use when, for every chat's agent.
pub(crate) fn list(here: Here) -> String {
    let mut text = String::from(LIST_BEGINS);
    for area in AREAS {
        if let Main::Line(when, line) = area.main
            && here.is(when)
        {
            text.push_str(&format!("- {line}\n"));
        }
    }
    let topics: Vec<_> = guides().map(|guide| guide.topic).collect();
    text + LIST_ENDS + &topics.join(", ") + "."
}

/// What a subagent is told as it starts.
pub(crate) fn for_agents(here: Here) -> String {
    let mut text = String::from(AGENTS_BEGIN);
    for area in AREAS {
        if let Agents::Line(when, line) = area.agents
            && here.is(when)
        {
            text.push_str(&format!("- {line}\n"));
        }
    }
    text + AGENTS_END
}

pub(crate) fn guides() -> impl Iterator<Item = &'static Guide> {
    AREAS.iter().filter_map(|area| area.guide.as_ref())
}

/// How deep in a folder a project is looked for, and in how many folders at most.
const DEPTH: u32 = 2;
const FOLDERS: usize = 300;
pub(crate) const NEVER_IN: [&str; 5] = ["node_modules", "target", "build", "dist", "vendor"];

/// What kinds of project `folders` hold.
pub(crate) fn projects_in(folders: Vec<PathBuf>) -> Here {
    let mut here = Here::default();
    let mut found: Vec<(PathBuf, u32)> = folders.into_iter().map(|it| (it, 0)).collect();
    let mut seen = 0;
    while seen < FOLDERS && seen < found.len() && !(here.godot && here.ios) {
        let (folder, depth) = found[seen].clone();
        seen += 1;
        look_in(&folder, depth, &mut here, &mut found);
    }
    here
}

fn look_in(folder: &Path, depth: u32, here: &mut Here, found: &mut Vec<(PathBuf, u32)>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        here.godot |= name == "project.godot";
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        here.ios |= name == "ios" || name.ends_with(".xcodeproj");
        if depth < DEPTH && !name.starts_with('.') && !NEVER_IN.contains(&name.as_str()) {
            found.push((entry.path(), depth + 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::mcp::{RULES, tools};

    /// What every chat, and every subagent, is made to read stays short. Claude Code itself cuts
    /// a server's instructions off after 4,096 characters, before its version 2.1.296 after 2,048.
    const LIST_LONGEST: usize = 3000;
    const AGENTS_LONGEST: usize = 800;
    const PROJECT_LINE_LONGEST: usize = 150;

    const EVERYWHERE: Here = Here {
        skill_lock: true,
        phone: true,
        godot: true,
        ios: true,
    };

    fn words(text: &str) -> BTreeSet<&str> {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .collect()
    }

    /// `tests/told` has the whole texts, to read as an agent gets them.
    #[test]
    fn the_texts_are_as_written_down() {
        let plain = Here::default();
        let (main, agents) = (
            include_str!("../tests/told/main.md"),
            include_str!("../tests/told/agents.md"),
        );
        for (name, text, written) in [
            ("main", list(plain), main),
            ("agents", for_agents(plain), agents),
        ] {
            assert_eq!(
                text,
                written.replace("\r\n", "\n"),
                "what agents are told changed: if that is meant, change tests/told/{name}.md too"
            );
        }
    }

    #[test]
    fn what_holds_only_somewhere_is_told_only_there() {
        let lines = |text: String| text.lines().map(str::to_owned).collect::<BTreeSet<_>>();
        let more = |all: String, plain: String| {
            let (all, plain) = (lines(all), lines(plain));
            let new: Vec<_> = all.difference(&plain).cloned().collect();
            new.join("\n")
        };
        let plain = Here::default();
        let main = more(list(EVERYWHERE), list(plain));
        assert_eq!(main.lines().count(), 2, "{main}");
        assert!(main.contains("propose_skill") && main.contains("phone_log"));
        let of = |here| more(for_agents(here), for_agents(plain));
        let godot = of(Here {
            godot: true,
            ..plain
        });
        assert!(godot.contains("app_open") && godot.lines().count() == 1);
        let ios = of(Here { ios: true, ..plain });
        assert!(ios.contains("simulator_open") && ios.lines().count() == 1);
    }

    #[test]
    fn the_texts_stay_short() {
        let longest = list(EVERYWHERE).len();
        assert!(
            longest <= LIST_LONGEST,
            "the list has {longest} characters of {LIST_LONGEST}: how to use a tool goes in its \
             description, longer work in a guide, and then related areas share a line that names \
             their guide (docs/decisions.md §3, \"When a text is full\")"
        );
        let shared = for_agents(Here::default()).len();
        assert!(
            shared <= AGENTS_LONGEST,
            "every subagent is told {shared} characters of {AGENTS_LONGEST}: what only some \
             projects need gets a `When` of its own (docs/decisions.md §3)"
        );
        for area in AREAS {
            let Agents::Line(when, line) = area.agents else {
                continue;
            };
            assert!(
                when == When::Always || line.len() <= PROJECT_LINE_LONGEST,
                "{}: {} characters of {PROJECT_LINE_LONGEST}",
                area.name,
                line.len()
            );
        }
    }

    #[test]
    fn every_tool_is_in_an_area_that_names_it() {
        let tools = tools(true, true, true, true);
        let there: BTreeSet<&str> = tools.iter().filter_map(|it| it["name"].as_str()).collect();
        let mut listed = BTreeSet::from(["guide"]);
        for area in AREAS {
            let told = match area.main {
                Main::Line(_, line) => Some(line),
                Main::Rules => Some(RULES),
                Main::Elsewhere(place) => {
                    assert!(!place.is_empty(), "{}", area.name);
                    None
                }
            };
            for tool in area.tools {
                assert!(listed.insert(tool), "{tool} is in two areas");
                let named = match *tool {
                    // Their own tools lead to these.
                    "update_draft_issue" | "change_issue" => "draft_issue",
                    tool if tool.starts_with("browser_") => "browser_",
                    tool => tool,
                };
                assert!(
                    told.is_none_or(|told| words(told).contains(named)),
                    "{}: what the main agent is told does not name {tool}",
                    area.name
                );
            }
            let (Agents::Line(_, said) | Agents::Nothing(said)) = area.agents;
            assert!(!said.is_empty(), "{}", area.name);
        }
        assert_eq!(
            listed, there,
            "each tool is in one area (docs/decisions.md §3)"
        );
        let told = [RULES, &list(EVERYWHERE), &for_agents(EVERYWHERE)].join("\n");
        for word in words(&told).into_iter().filter(|it| it.contains('_')) {
            assert!(word == "browser_" || there.contains(word), "no tool {word}");
        }
    }

    /// The reasons calls are refused or held with, as the source writes them.
    fn reasons(folder: &Path, found: &mut Vec<(PathBuf, String)>) {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                reasons(&path, found);
                continue;
            }
            if path.extension().is_none_or(|it| it != "rs") || path.ends_with("areas.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path)
                .unwrap()
                .replace("\r\n", "\n");
            let code = source.split("#[cfg(test)]\nmod tests").next().unwrap();
            for begins in [
                "\"Feresa stopped this: ",
                "\"Feresa held this call; nothing is wrong with it. ",
                "\"Feresa held this command; nothing is wrong with it. ",
            ] {
                for reason in code.split(begins).skip(1) {
                    found.push((path.clone(), reason.chars().take(80).collect()));
                }
            }
        }
    }

    #[test]
    fn whatever_is_refused_belongs_to_an_area() {
        let mut found = Vec::new();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        reasons(&source, &mut found);
        let begin: Vec<&str> = AREAS.iter().flat_map(|it| it.refuses).copied().collect();
        for (path, reason) in &found {
            assert!(
                begin.iter().any(|begin| reason.starts_with(begin)),
                "{}: \"{reason}\" is in the `refuses` of no area, so an agent may learn of the \
                 rule only by being refused (docs/decisions.md §3)",
                path.display()
            );
        }
        for begin in begin {
            assert!(
                found.iter().any(|(_, reason)| reason.starts_with(begin)),
                "nothing is refused with \"{begin}\" any more"
            );
        }
    }

    #[test]
    fn a_project_is_known_by_what_is_in_it() {
        let dir = feresa_testing::tempdir().unwrap();
        let at = |path: &str| dir.path().join(path);
        for folder in [
            "plain/src",
            "game/client",
            "phone/ios",
            "deep/apps/mobile/App.xcodeproj",
            "hidden/node_modules/engine",
        ] {
            std::fs::create_dir_all(at(folder)).unwrap();
        }
        for folder in ["game/client", "hidden/node_modules/engine"] {
            std::fs::write(at(folder).join("project.godot"), "").unwrap();
        }
        let kinds = |folder: &str| {
            let here = projects_in(vec![at(folder)]);
            (here.godot, here.ios)
        };
        assert_eq!(kinds("plain"), (false, false));
        assert_eq!(kinds("game"), (true, false));
        assert_eq!(kinds("phone"), (false, true));
        assert_eq!(kinds("deep"), (false, true));
        assert_eq!(kinds("hidden"), (false, false));
        assert_eq!(kinds("missing"), (false, false));
        let both = projects_in(vec![at("game"), at("phone")]);
        assert_eq!((both.godot, both.ios), (true, true));
    }
}
