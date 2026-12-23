//! Commands Feresa has a tool of its own for, which the owner sees at work.

use super::reader::Reader;
use crate::commands::{Shell, Word};

const PAGE: &str = "Feresa stopped this: it opens the page outside Feresa. Use browser_open, and leave the page open if it is for the owner to see. If the owner asked for another browser, name that browser in the command.";
const ISSUE: &str = "Feresa stopped this: it posts the issue before the owner has seen it. Use draft_issue, then post_issue when they ask. For another repository, name it with -R owner/repo once the owner has agreed to the text.";

/// What the session has a tool for right now.
#[derive(Default)]
pub(super) struct Instead {
    /// A window with Feresa's browser is open.
    pub browser: bool,
    /// The project's own repository, as `owner/repo`.
    pub repo: Option<String>,
}

/// Programs that hand a page to the default browser.
pub(super) const OPENERS: [&str; 9] = [
    "start",
    "start-process",
    "saps",
    "explorer",
    "invoke-item",
    "ii",
    "open",
    "xdg-open",
    "wslview",
];
/// `Start-Process`'s options, as far as it needs them spelled, whose value is not what it starts.
const VALUED: [&str; 7] = ["-a", "-w", "-v", "-c", "-r", "-e", "-u"];

impl Reader<'_> {
    /// The first thing named is what is opened: a page, or a program with the page after it.
    pub(super) fn opens_page(
        &self,
        program: &str,
        words: &[Word],
        fed: &[String],
    ) -> Option<String> {
        if !self.protected.instead.browser {
            return None;
        }
        let powershell = matches!(program, "start-process" | "saps")
            || (program == "start" && self.shell == Shell::PowerShell);
        let mut words = words.iter();
        let mut opened = None;
        while let Some(word) = words.next() {
            let text = word.text.to_lowercase();
            if text.starts_with('-') {
                if powershell && VALUED.iter().any(|option| text.starts_with(option)) {
                    words.next();
                } else if program == "open" && matches!(&*text, "-a" | "-b") {
                    return None;
                }
            } else if !text.is_empty() && !is_switch(&text) {
                opened = Some(word.clone());
                break;
            }
        }
        let opened = match opened {
            Some(word) => self.values(&[word], fed),
            None => fed.to_vec(),
        };
        opened.iter().any(|it| is_page(it)).then(|| PAGE.into())
    }

    pub(super) fn gh(&self, words: &[Word]) -> Option<String> {
        let repo = self.protected.instead.repo.as_deref()?.to_lowercase();
        let texts = self.values(words, &[]);
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let creates = match texts.as_slice() {
            ["issue", "create" | "new", rest @ ..] => named_repo(rest).is_none_or(|named| {
                named
                    .to_lowercase()
                    .trim_end_matches(".git")
                    .ends_with(&repo)
            }),
            ["api", rest @ ..] => posts_issue(rest, &repo),
            _ => false,
        };
        creates.then(|| ISSUE.into())
    }
}

/// `/wait` and the like, which `start` and `explorer` take, and no path of Git Bash.
fn is_switch(text: &str) -> bool {
    let name = text.trim_start_matches('/');
    text.starts_with('/')
        && (name.starts_with("select,") || (!name.contains(['/', '.']) && name.len() > 1))
        || matches!(name, "b" | "d" | "i") && text.starts_with('/')
}

fn is_page(text: &str) -> bool {
    let text = text.trim_matches(['"', '\'']).to_lowercase();
    if text.starts_with("http://") || text.starts_with("https://") {
        return true;
    }
    let path = text.split(['?', '#']).next().unwrap_or_default();
    path.ends_with(".html") || path.ends_with(".htm")
}

fn named_repo<'t>(words: &[&'t str]) -> Option<&'t str> {
    words.iter().enumerate().find_map(|(at, word)| {
        if matches!(*word, "-R" | "--repo") {
            return words.get(at + 1).copied();
        }
        word.strip_prefix("--repo=")
            .or_else(|| word.strip_prefix("-R"))
    })
}

/// `gh api` posts by itself once it is given a field.
fn posts_issue(words: &[&str], repo: &str) -> bool {
    let to_issues = words.iter().any(|word| {
        let path = word.trim_start_matches('/').to_lowercase();
        path == "repos/{owner}/{repo}/issues" || path == format!("repos/{repo}/issues")
    });
    let method = words.iter().enumerate().find_map(|(at, word)| {
        if matches!(*word, "-X" | "--method") {
            return words.get(at + 1).copied();
        }
        word.strip_prefix("--method=")
            .or_else(|| word.strip_prefix("-X"))
    });
    let fields = words.iter().any(|word| {
        ["-f", "-F", "--field", "--raw-field", "--input"]
            .iter()
            .any(|field| word.starts_with(field))
    });
    to_issues && method.map_or(fields, |method| method.eq_ignore_ascii_case("post"))
}

#[cfg(test)]
mod tests {
    use super::super::{Protected, judge};
    use super::*;

    fn told(command: &str, shell: Shell, browser: bool, repo: Option<&str>) -> Option<String> {
        let protected = Protected {
            instead: Instead {
                browser,
                repo: repo.map(str::to_owned),
            },
            ..Protected::default()
        };
        judge(command, shell, r"Q:\Repos\app", &protected)
    }

    #[test]
    fn a_page_opened_outside_feresa_is_sent_to_its_browser() {
        for (command, shell) in [
            (
                r#"Start-Process "D:\a\docs\ui\sample.html""#,
                Shell::PowerShell,
            ),
            ("Start-Process https://example.com/a?b=1", Shell::PowerShell),
            (
                r"Start-Process -WindowStyle Hidden -FilePath .\a.html",
                Shell::PowerShell,
            ),
            (r"$p = 'docs\a.html'; start $p", Shell::PowerShell),
            (
                r#"$p = Join-Path $PWD 'a.html'; ii "$p""#,
                Shell::PowerShell,
            ),
            (
                "npm run build; Invoke-Item dist/index.html",
                Shell::PowerShell,
            ),
            ("explorer.exe http://localhost:5173", Shell::PowerShell),
            ("start docs/a.html", Shell::Bash),
            (
                "explorer \"$(cygpath -w a.html)\" || start /d/a/b.htm",
                Shell::Bash,
            ),
            (
                "cmd //c start \"\" \"http://localhost:5173/#x\"",
                Shell::Bash,
            ),
            ("cmd /c \"start a.html\"", Shell::Bash),
            (
                "powershell -Command \"Start-Process 'a.html'\"",
                Shell::Bash,
            ),
            (
                "(npm run dev &) ; sleep 2; open http://localhost:3000",
                Shell::Bash,
            ),
            ("xdg-open a.html#top", Shell::Bash),
        ] {
            assert_eq!(
                told(command, shell, true, None).as_deref(),
                Some(PAGE),
                "{command}"
            );
            assert_eq!(told(command, shell, false, None), None, "{command}");
        }
    }

    #[test]
    fn a_named_browser_and_what_is_no_page_run() {
        for (command, shell) in [
            (r"Start-Process chrome 'D:\a\b.html'", Shell::PowerShell),
            (
                r"Start-Process -FilePath msedge.exe -ArgumentList https://a.b",
                Shell::PowerShell,
            ),
            (r"Start-Process notepad a.html", Shell::PowerShell),
            (
                r"Start-Process npm -ArgumentList 'run','dev' -WindowStyle Hidden",
                Shell::PowerShell,
            ),
            (r"explorer /select,D:\a\b.html", Shell::PowerShell),
            (r"explorer D:\a", Shell::PowerShell),
            ("open -a Safari a.html", Shell::Bash),
            ("start notes.txt", Shell::Bash),
            ("curl -s https://example.com | head", Shell::Bash),
            ("cat a.html; echo 'start a.html'", Shell::Bash),
            ("cat > a.sh <<'E'\nstart a.html\nE", Shell::Bash),
            ("npx playwright test", Shell::Bash),
        ] {
            assert_eq!(told(command, shell, true, None), None, "{command}");
        }
    }

    #[test]
    fn an_issue_of_the_project_is_drafted_first() {
        let repo = Some("Owner/App");
        for command in [
            "gh issue create --title x --body y",
            "cd sub && gh issue new -t x -F body.md",
            "gh issue create -R owner/app -t x",
            "gh issue create --repo=https://github.com/owner/app -t x",
            "gh api repos/owner/app/issues -f title=x",
            "gh api -X POST /repos/{owner}/{repo}/issues --input a.json",
        ] {
            assert_eq!(
                told(command, Shell::Bash, false, repo).as_deref(),
                Some(ISSUE),
                "{command}"
            );
            assert_eq!(told(command, Shell::Bash, true, None), None, "{command}");
        }
        for command in [
            "gh issue list",
            "gh issue comment 5 -b x",
            "gh issue create -R other/thing -t x",
            "gh issue create -R other/owner-app -t x",
            "gh api repos/owner/app/issues",
            "gh api -X GET repos/owner/app/issues -f state=open",
            "gh api repos/owner/app/issues/5/comments -f body=x",
            "gh pr create -t x -b y",
        ] {
            assert_eq!(told(command, Shell::Bash, true, repo), None, "{command}");
        }
    }
}
