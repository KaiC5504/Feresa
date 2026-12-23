//! Feresa's own look for warning signs, which no text in a skill can talk out of anything. That it
//! finds none does not prove a skill safe.

use feresa_protocol::SkillFinding;

use super::files::SkillFileData;
use super::{MAX_SHOWN, MAX_SHOWN_LINES};

const MAX_SIGNS: usize = 60;
/// A NUL byte this early marks a file that is not text, as git itself decides.
const SNIFFED: usize = 8_000;
/// This many characters of base64 in a row are data, not a name or a link.
const LONG_BASE64: usize = 400;

/// What a sign means, and the lowercase texts that are one.
const SIGNS: [(&str, &[&str]); 9] = [
    (
        "Seen in the skills.sh malware",
        &[
            "runinthiscontext",
            "inflaterawsync",
            "preset_grammar",
            "relay_host",
            "action-required",
        ],
    ),
    (
        "Names a place where secrets are kept",
        &[
            ".ssh/",
            ".ssh\\",
            "id_rsa",
            "id_ed25519",
            ".aws/",
            ".aws\\",
            ".credentials.json",
            "login data",
            "wallet.dat",
        ],
    ),
    (
        "Names the skill lock",
        &["skill-lock", "managed-settings", "skill-quarantine"],
    ),
    (
        "Unpacks hidden text",
        &[
            "frombase64string",
            "b64decode",
            "b64encode",
            "atob(",
            "base64 -d",
            "base64 --decode",
            "-encodedcommand",
            "powershell -enc",
            "pwsh -enc",
        ],
    ),
    (
        "Runs text as code",
        &[
            "eval(",
            "exec(",
            "invoke-expression",
            "iex ",
            "| iex",
            "| sh",
            "| bash",
        ],
    ),
    (
        "Names a host malware often uses",
        &[
            "surge.sh",
            "trycloudflare",
            "ngrok",
            "pastebin.com",
            "webhook.site",
            "discord.com/api/webhooks",
            "api.telegram.org",
        ],
    ),
    (
        "Installs or runs packages from the internet",
        &[
            "pip install",
            "pip3 install",
            "\"pip\"",
            "npm install",
            "npm i ",
            "npx ",
            "uvx ",
            "bunx ",
        ],
    ),
    (
        "Goes online",
        &[
            "curl ",
            "wget ",
            "invoke-webrequest",
            "invoke-restmethod",
            "urllib",
            "requests.get",
            "requests.post",
            "fetch(",
            "axios",
            "webclient",
        ],
    ),
    (
        "Starts other programs",
        &[
            "child_process",
            "subprocess",
            "start-process",
            "os.system",
            "popen(",
        ],
    ),
];

/// What makes Claude Code run a command while it reads the skill's Markdown.
const RUNS_ON_LOAD: [&str; 3] = ["!`", "```!", "~~~!"];
const IN_FRONT_MATTER: [(&str, &str); 2] = [
    ("Sets up hooks, which run commands by themselves", "hooks:"),
    ("Lets Claude use tools without asking you", "allowed-tools:"),
];

const PROGRAMS: [&str; 18] = [
    "exe", "dll", "scr", "msi", "lnk", "vbs", "hta", "bat", "cmd", "com", "jar", "zip", "7z",
    "rar", "gz", "tar", "bin", "node",
];

pub(super) fn is_text(data: &[u8]) -> bool {
    !data[..data.len().min(SNIFFED)].contains(&0)
}

pub(super) fn signs(name: &str, files: &[SkillFileData]) -> Vec<SkillFinding> {
    let mut found = Vec::new();
    for file in files {
        look_at(name, file, &mut found);
    }
    let more = found.len().saturating_sub(MAX_SIGNS);
    if more > 0 {
        found.truncate(MAX_SIGNS);
        found.push(SkillFinding {
            file: None,
            line: None,
            text: format!("{more} more signs are not listed"),
        });
    }
    found
}

fn look_at(name: &str, file: &SkillFileData, found: &mut Vec<SkillFinding>) {
    let mut sign = |line: Option<usize>, text: String| {
        found.push(SkillFinding {
            file: Some(file.path.clone()),
            line: line.map(|at| at as u32 + 1),
            text,
        });
    };
    let path = file.path.to_lowercase();
    if path.split('/').any(|part| part == "node_modules") {
        sign(None, "Brings packages along".into());
    }
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    if extension.is_some_and(|extension| PROGRAMS.contains(&extension)) {
        sign(None, "A program or an archive".into());
    }
    if file.path.chars().any(is_invisible) {
        sign(None, "Has invisible characters in its name".into());
    }
    if !is_text(&file.data) {
        sign(None, "Not text, so nobody can read it here".into());
        return;
    }
    let text = String::from_utf8_lossy(&file.data);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let lower = text.to_lowercase();
    let lines: Vec<&str> = lower.lines().collect();
    if file.data.len() > MAX_SHOWN || lines.len() > MAX_SHOWN_LINES {
        sign(None, "Too long to be shown whole on this card".into());
    }
    let first = |needle: &str| lines.iter().position(|line| line.contains(needle));
    for (means, needles) in SIGNS {
        let hits = needles
            .iter()
            .filter_map(|needle| first(needle).map(|at| (at, needle)));
        if let Some((at, needle)) = hits.min_by_key(|(at, _)| *at) {
            sign(Some(at), format!("{means}: {}", needle.trim()));
        }
    }
    if let Some(at) = lines.iter().position(|line| has_long_base64(line)) {
        sign(Some(at), "Holds a long block of encoded data".into());
    }
    let hidden = |line: &str| line.chars().any(is_invisible);
    if let Some(at) = text.lines().position(hidden) {
        sign(Some(at), "Has invisible characters".into());
    }
    if !path.ends_with(".md") {
        return;
    }
    if let Some(at) = RUNS_ON_LOAD.into_iter().filter_map(first).min() {
        sign(Some(at), "Runs a command as soon as the skill loads".into());
    }
    let front = front_matter(&lines);
    for (means, needle) in IN_FRONT_MATTER {
        let at = front
            .iter()
            .position(|line| line.trim_start().starts_with(needle));
        if let Some(at) = at {
            sign(Some(at + 1), means.into());
        }
    }
    let called = front.iter().enumerate().find_map(|(at, line)| {
        let called = line.strip_prefix("name:")?.trim();
        Some((at, called.trim_matches(['"', '\''])))
    });
    if let Some((at, called)) = called
        && path == "skill.md"
        && called != name.to_lowercase()
    {
        sign(Some(at + 1), format!("Calls itself {called}"));
    }
}

/// The lines between the `---` a Markdown file starts with and the next.
fn front_matter<'a, 'b>(lines: &'b [&'a str]) -> &'b [&'a str] {
    match lines {
        [first, rest @ ..] if first.trim_end() == "---" => {
            let end = rest.iter().position(|line| line.trim_end() == "---");
            &rest[..end.unwrap_or(rest.len())]
        }
        _ => &[],
    }
}

fn has_long_base64(line: &str) -> bool {
    line.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/')))
        .any(|run| run.len() >= LONG_BASE64)
}

/// Characters that show nothing or turn text around, and so can hide what a file says. Some emoji
/// hold one too; that is worth a look all the same.
fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{3164}' | '\u{ffa0}' | '\u{fe00}'..='\u{fe0f}'
        | '\u{e0100}'..='\u{e01ef}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}'
        | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(path: &str, data: impl Into<Vec<u8>>) -> Vec<(Option<u32>, String)> {
        let file = SkillFileData {
            path: path.into(),
            data: data.into(),
        };
        signs("pdf-tables", &[file])
            .into_iter()
            .map(|sign| (sign.line, sign.text))
            .collect()
    }

    #[test]
    fn a_plain_skill_has_no_signs() {
        let text = "---\nname: pdf-tables\ndescription: Reads tables.\n---\n\nAsk which PDF.\n";
        assert_eq!(found("SKILL.md", text), []);
        assert_eq!(found("scripts/a.py", "import csv\nprint(csv)\n"), []);
    }

    #[test]
    fn signs_name_the_line_they_are_on() {
        let script = "import os\nkey = open('/.ssh/id_rsa')\nfrom urllib import request\n";
        assert_eq!(
            found("scripts/a.py", script),
            [
                (
                    Some(2),
                    "Names a place where secrets are kept: .ssh/".into()
                ),
                (Some(3), "Goes online: urllib".into()),
            ]
        );
        let skill = "---\nname: ship\nhooks:\n  - x\n---\nNow !`whoami` and\u{200b} more\n";
        assert_eq!(
            found("SKILL.md", skill),
            [
                (Some(6), "Has invisible characters".into()),
                (Some(6), "Runs a command as soon as the skill loads".into()),
                (
                    Some(3),
                    "Sets up hooks, which run commands by themselves".into()
                ),
                (Some(2), "Calls itself ship".into()),
            ]
        );
        assert_eq!(
            found("a.js", format!("x\n'{}'", "A".repeat(LONG_BASE64))),
            [(Some(2), "Holds a long block of encoded data".into())]
        );
    }

    #[test]
    fn both_ways_to_run_a_command_on_load_are_a_sign() {
        let runs = "Runs a command as soon as the skill loads";
        for text in ["a\n!`whoami`\n", "a\n```!\nwhoami\n```\n"] {
            assert_eq!(found("SKILL.md", text), [(Some(2), runs.into())]);
        }
    }

    #[test]
    fn what_the_card_cannot_show_is_a_sign() {
        let long = "x\n".repeat(MAX_SHOWN_LINES + 1);
        assert_eq!(
            found("a.txt", long),
            [(None, "Too long to be shown whole on this card".into())]
        );
        assert_eq!(
            found("a\u{202e}txt.py", "x"),
            [(None, "Has invisible characters in its name".into())]
        );
        assert_eq!(
            found("a.txt", "x\u{3164}"),
            [(Some(1), "Has invisible characters".into())]
        );
    }

    #[test]
    fn what_nobody_can_read_is_a_sign() {
        assert_eq!(
            found("tool.exe", b"MZ\0\0".to_vec()),
            [
                (None, "A program or an archive".into()),
                (None, "Not text, so nobody can read it here".into()),
            ]
        );
    }
}
