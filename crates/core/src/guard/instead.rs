//! Commands Feresa has a tool of its own for, which the owner sees at work.

use super::reader::{Reader, UNKNOWN};
use crate::commands::{Shell, Word};
use crate::issue_rules;

const PAGE: &str = "Feresa stopped this: it opens the page outside Feresa. Use browser_open, and leave the page open if it is for the owner to see. If the owner asked for another browser, name that browser in the command.";
const GH_PAGE: &str = "Feresa stopped this: it opens the page outside Feresa. Get the address without opening it (`--json url`, or `gh browse -n`) and use browser_open.";
const ISSUE: &str = "Feresa stopped this: this project's issues go through Feresa, which shows them in the chat. Use draft_issue: it posts what you found yourself, and keeps what the owner brought up as a draft until they ask for post_issue. For another repository, name it with -R owner/repo once the owner has agreed to the text.";

const CHANGE: &str = "Feresa stopped this: the title of this project's issue, its category's label, its priority and the label rare change through Feresa, so that they always match. Use change_issue. Any other label goes through gh, written out in the command, and a pull request's labels through gh pr edit. For another repository, name it with -R owner/repo.";

/// What the session has a tool for right now.
#[derive(Default)]
pub(super) struct Instead {
    /// A window with Feresa's browser is open.
    pub browser: bool,
    /// The project's own repository, as `owner/repo`.
    pub repo: Option<String>,
}

/// What an opener is given.
pub(super) enum Opened {
    /// The word with this index.
    Word(usize),
    /// Something it only shows, or hands to an app it names.
    Elsewhere,
    Nothing,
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
        let word = match self.opened(program, words) {
            Opened::Word(at) => &words[at],
            Opened::Elsewhere => return None,
            Opened::Nothing => return fed.iter().any(|it| is_page(it)).then(|| PAGE.into()),
        };
        // As in `$(cygpath -w a.html)`, whose output the text does not tell.
        let made = word.open && is_page(word.text.trim_end_matches([')', '"', '\'', ' ']));
        let values = self.values(std::slice::from_ref(word), fed);
        (made || values.iter().any(|it| is_page(it))).then(|| PAGE.into())
    }

    /// The word an opener is given to open.
    pub(super) fn opened(&self, program: &str, words: &[Word]) -> Opened {
        let powershell = self.is_start_process(program);
        let mut words = words.iter().enumerate();
        while let Some((at, word)) = words.next() {
            let text = word.text.to_lowercase();
            if text.starts_with('-') {
                let valued = VALUED.iter().any(|option| text.starts_with(option));
                if powershell && valued && !text.starts_with("-wai") {
                    words.next();
                } else if program == "open" && matches!(&*text, "-a" | "-b") {
                    return Opened::Elsewhere;
                }
            } else if text.starts_with("/select") {
                return Opened::Elsewhere;
            } else if !text.is_empty() && !is_switch(&text) {
                // The first quoted word of cmd's `start` is the window's title.
                let title = program == "start" && !powershell && word.quoted && !is_page(&text);
                if title && words.len() > 0 {
                    continue;
                }
                return Opened::Word(at);
            }
        }
        Opened::Nothing
    }

    pub(super) fn is_start_process(&self, program: &str) -> bool {
        matches!(program, "start-process" | "saps")
            || (program == "start" && self.shell == Shell::PowerShell)
    }

    pub(super) fn gh(&self, words: &[Word]) -> Option<String> {
        let there = self.repo_there();
        let texts = self.values(words, &[]);
        let texts: Vec<String> = match there.and_then(|repo| repo.split_once('/')) {
            Some(it) => texts.iter().map(|text| in_repo(text, it)).collect(),
            None => texts,
        };
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let (first, rest) = texts.split_first()?;
        let has = |names: &[&str]| rest.iter().any(|word| names.contains(word));
        if has(&["-h", "--help"]) {
            return None;
        }
        // Signing in to GitHub is the owner's, in the browser `gh` picks.
        let opens = match *first {
            "auth" | "api" => false,
            "browse" => !has(&["-n", "--no-browser"]),
            _ => has(&["-w", "--web"]),
        };
        if opens {
            return self.protected.instead.browser.then(|| GH_PAGE.into());
        }
        if let Some(refusal) = self.gh_reads(words, &texts) {
            return Some(refusal);
        }
        let repo = self.protected.instead.repo.as_deref()?.to_lowercase();
        match *first {
            "issue" => {
                let own = given(rest, "-R", "--repo")
                    .or(there)
                    .is_none_or(|named| named.contains(UNKNOWN) || full_name(named) == repo);
                match subcommand(rest) {
                    Some("create" | "new") if own => Some(ISSUE.into()),
                    Some("edit") if own && edits_what_feresa_sets(rest) => Some(CHANGE.into()),
                    _ => None,
                }
            }
            "api" if posts_issue(rest, &repo) => Some(ISSUE.into()),
            "api" if changes_issue(rest, &repo) => Some(CHANGE.into()),
            _ => None,
        }
    }
}

/// The text with what GitHub CLI fills in for the folder's repository.
fn in_repo(text: &str, (owner, repo): (&str, &str)) -> String {
    let text = text.replace("{owner}", owner).replace("{repo}", repo);
    text.replace(":owner/", &format!("{owner}/"))
        .replace("/:repo", &format!("/{repo}"))
}

/// Whether Feresa gives the label itself. One the text does not tell could be.
fn is_set_by_feresa(label: &str) -> bool {
    let label = label.trim().to_lowercase();
    let label = label.replace("%20", " ").replace("%3a", ":");
    label.contains(UNKNOWN) || issue_rules::is_set_by_feresa(&label)
}

/// For `gh issue edit`. PowerShell's words come split at their commas, so an option's labels go on
/// until the next option.
fn edits_what_feresa_sets(words: &[&str]) -> bool {
    let mut of_labels = false;
    words.iter().any(|word| {
        let mut values = *word;
        if word.starts_with('-') {
            let (name, value) = word.split_once('=').unwrap_or((word, ""));
            if name == "--title" || (name.starts_with("-t") && !name.starts_with("--")) {
                return true;
            }
            of_labels = matches!(name, "--add-label" | "--remove-label");
            values = value;
        }
        of_labels && values.split(',').any(is_set_by_feresa)
    })
}

pub(super) fn subcommand<'t>(words: &[&'t str]) -> Option<&'t str> {
    let mut words = words.iter();
    while let Some(word) = words.next() {
        if matches!(*word, "-R" | "--repo") {
            words.next();
        } else if !word.starts_with('-') {
            return Some(word);
        }
    }
    None
}

/// `owner/repo` of any way `gh` lets a repository be named.
pub(super) fn full_name(named: &str) -> String {
    let named = named.to_lowercase();
    let named = named.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = named.rsplit(['/', ':']);
    let repo = parts.next().unwrap_or_default();
    let owner = parts.next().unwrap_or_default();
    format!("{owner}/{repo}")
}

/// `/wait` and the like, which `start` and `explorer` take, and no path of Git Bash.
fn is_switch(text: &str) -> bool {
    let name = text.trim_start_matches('/');
    text.starts_with('/') && !name.contains(['/', '.'])
}

fn is_page(text: &str) -> bool {
    let text = text.trim_matches(['"', '\'']).to_lowercase();
    if text.starts_with("http://") || text.starts_with("https://") {
        return true;
    }
    let path = text.split(['?', '#']).next().unwrap_or_default();
    path.ends_with(".html") || path.ends_with(".htm")
}

/// What an option is given, in the next word or joined to it.
pub(super) fn given<'t>(words: &[&'t str], short: &str, long: &str) -> Option<&'t str> {
    words.iter().enumerate().find_map(|(at, word)| {
        if *word == short || *word == long {
            return words.get(at + 1).copied();
        }
        let joined = word.strip_prefix(long).and_then(|it| it.strip_prefix('='));
        joined.or_else(|| word.strip_prefix(short))
    })
}

/// Whether `gh api` changes the title of a posted issue, or labels of it that Feresa sets.
fn changes_issue(words: &[&str], repo: &str) -> bool {
    let of_one = words.iter().find_map(|word| {
        let path = word.trim_start_matches('/').to_lowercase();
        let (at, _) = path.match_indices("/issues/").next()?;
        let (issues, rest) = path.split_at(at + "/issues".len());
        is_issues(issues, repo).then(|| rest.trim_matches('/').to_owned())
    });
    let Some(of_one) = of_one else {
        return false;
    };
    let mut parts = of_one.splitn(3, '/').skip(1);
    let (part, label) = (parts.next(), parts.next());
    let given = |name: &str| words.iter().any(|word| field(word).starts_with(name));
    let from_file = words.iter().any(|word| word.starts_with("--input"));
    let method = method(words).unwrap_or_default().to_lowercase();
    match (part, &*method) {
        (_, "get") => false,
        (None, _) => from_file || given("title=") || given("labels"),
        (Some("labels"), "put") => true,
        (Some("labels"), "delete") => label.is_none_or(is_set_by_feresa),
        (Some("labels"), _) => {
            from_file
                || words.iter().any(|word| {
                    let label = field(word).strip_prefix("labels[]=");
                    label.is_some_and(is_set_by_feresa)
                })
        }
        _ => false,
    }
}

/// `name=value` of one of `gh api`'s fields, also where it is joined to its option.
pub(super) fn field(word: &str) -> &str {
    ["--raw-field=", "--field=", "-f", "-F"]
        .iter()
        .find_map(|option| word.strip_prefix(option))
        .unwrap_or(word)
}

pub(super) fn method<'t>(words: &[&'t str]) -> Option<&'t str> {
    given(words, "-X", "--method")
}

/// Whether the path, in small letters, is that of the repository's issues.
fn is_issues(path: &str, repo: &str) -> bool {
    matches!(
        path,
        "repos/{owner}/{repo}/issues" | "repos/:owner/:repo/issues"
    ) || path == format!("repos/{repo}/issues")
}

/// `gh api` posts by itself once it is given a field.
fn posts_issue(words: &[&str], repo: &str) -> bool {
    let to_issues = words
        .iter()
        .any(|word| is_issues(&word.trim_start_matches('/').to_lowercase(), repo));
    let fields = words.iter().any(|word| {
        ["-f", "-F", "--field", "--raw-field", "--input"]
            .iter()
            .any(|field| word.starts_with(field))
    });
    to_issues && method(words).map_or(fields, |method| method.eq_ignore_ascii_case("post"))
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
            ("explorer \"$(cygpath -w a.html)\"", Shell::Bash),
            ("start \"\" \"$(cygpath -w \"$PWD/a.html\")\"", Shell::Bash),
            ("start /d/a/b.htm", Shell::Bash),
            ("start \"Preview\" http://localhost:3000", Shell::Bash),
            ("Start-Process -Wait a.html", Shell::PowerShell),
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
            (r#"explorer.exe /select, "D:\a\b.html""#, Shell::PowerShell),
            ("Start-Process -Wait msedge a.html", Shell::PowerShell),
            ("start chrome a.html", Shell::Bash),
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
            "gh issue -R owner/app create -t x",
            "gh issue create -R \"$(gh repo view --json nameWithOwner -q .nameWithOwner)\" -t x",
            "gh api repos/:owner/:repo/issues -f title=x",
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
            "gh issue create -R notowner/app -t x",
            "gh issue create --help",
            "gh api repos/owner/app/issues/5/comments -f body=x",
            "gh pr create -t x -b y",
        ] {
            assert_eq!(told(command, Shell::Bash, true, repo), None, "{command}");
        }
    }

    #[test]
    fn a_posted_issues_title_category_and_priority_change_through_feresa() {
        let repo = Some("Owner/App");
        let both = [
            "gh issue edit 5 --title 'The list jumps'",
            "gh issue edit 5 -t '[BUG] The list jumps' --add-label bug",
            "gh issue edit 5 '-tCrash'",
            "gh issue edit 5 -R owner/app --title=Crash",
            "gh issue edit 5 --add-label 'ui,design'",
            "gh issue edit 5 --add-label=enhancement",
            "gh issue edit 5 --add-label rare",
            "gh issue edit 5 --remove-label 'ui,bug'",
            "gh issue edit 5 --add-label ui --add-label 'priority: low'",
            "gh api -X PATCH repos/owner/app/issues/5 -f title=Crash",
            "gh api --method PATCH 'repos/{owner}/{repo}/issues/5' --raw-field 'title=[BUG] Crash'",
            "gh api -X PATCH repos/owner/app/issues/5 -f 'labels[]=ui'",
            "gh api -X PATCH repos/owner/app/issues/5 --input a.json",
            "gh api repos/owner/app/issues/5/labels -f 'labels[]=design'",
            "gh api -X PUT repos/owner/app/issues/5/labels -f 'labels[]=ui'",
            "gh api -X DELETE repos/owner/app/issues/5/labels",
            "gh api -X DELETE repos/owner/app/issues/5/labels/bug",
            "gh api -X DELETE repos/owner/app/issues/5/labels/priority%3A%20low",
        ];
        let in_bash = [
            "t=$(cat title.txt); gh issue edit 5 --title \"$t\"",
            "for l in ui bug; do gh issue edit 5 --add-label \"$l\"; done",
            "gh issue edit 5 --add-label \"$(cat label.txt)\"",
        ];
        let stopped = both.map(|it| (it, Shell::Bash)).into_iter();
        let stopped = stopped
            .chain(both.map(|it| (it, Shell::PowerShell)))
            .chain(in_bash.map(|it| (it, Shell::Bash)));
        for (command, shell) in stopped {
            let refusal = told(command, shell, true, repo);
            assert_eq!(refusal.as_deref(), Some(CHANGE), "{command}");
        }
        for command in [
            "gh issue edit 5 --add-label 'ui,good first issue' --body 'a bug'",
            "gh issue edit 5 --add-label ui --milestone tests",
            "gh issue edit 5 -R other/thing --title Crash",
            "gh pr edit 5 --title Crash --add-label bug",
            "gh api repos/owner/app/issues/5/labels",
            "gh api -X PATCH repos/owner/app/issues/5 -f state=closed",
            "gh api repos/owner/app/issues/5/labels -f 'labels[]=ui'",
            "gh api -X DELETE repos/owner/app/issues/5/labels/ui",
            "gh api repos/owner/app/issues/5/comments -f body=x",
            "gh api -X PATCH repos/other/app/issues/5 -f title=Crash",
        ] {
            for shell in [Shell::Bash, Shell::PowerShell] {
                assert_eq!(told(command, shell, true, repo), None, "{command}");
            }
        }
    }

    #[test]
    fn a_github_page_opens_in_feresas_browser() {
        for command in [
            "gh pr view 5 --web",
            "gh issue view 5 -w",
            "gh browse",
            "gh issue create --web",
        ] {
            let refusal = told(command, Shell::Bash, true, Some("owner/app"));
            assert_eq!(refusal.as_deref(), Some(GH_PAGE), "{command}");
            assert_eq!(told(command, Shell::Bash, false, None), None, "{command}");
        }
        for command in [
            "gh auth login --web",
            "gh browse -n",
            "gh pr view 5 --json url",
        ] {
            assert_eq!(told(command, Shell::Bash, true, None), None, "{command}");
        }
    }
}
