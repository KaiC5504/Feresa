//! Commands that would give an agent what strangers wrote on GitHub. In the project's repository
//! `read_issue` gives it without what the owner has not allowed; elsewhere the command runs, and the
//! session's risky ones wait for the owner from then on.

use super::instead::{field, full_name, given, method, subcommand};
use super::reader::{Reader, UNKNOWN};
use crate::commands::Word;
use crate::outside::{self, Page};

/// What `--json` gives of an issue or a pull request that holds texts of others.
const TEXTS: [&str; 4] = ["body", "comments", "reviews", "latestreviews"];
/// What GitHub's API has under an issue, a pull request or a repository with texts of others.
const PARTS: [&str; 6] = [
    "comments", "reviews", "timeline", "events", "issues", "pulls",
];

impl Reader<'_> {
    /// A stranger's text is what the command is about to print, of this repository or, when
    /// `named` tells of none, of a repository the text does not tell.
    fn strangers(&self, named: Option<&str>) -> Option<String> {
        let own = self.protected.instead.repo.as_deref();
        let is_own = own.is_some_and(|own| {
            named.is_none_or(|named| {
                named.contains([UNKNOWN, '{', ':', '$']) || named.eq_ignore_ascii_case(own)
            })
        });
        if is_own {
            return Some(outside::READ_ISSUE.into());
        }
        self.protected.reads_strangers.set(true);
        None
    }

    /// `texts` are what comes after `gh`.
    pub(super) fn gh_reads(&self, texts: &[&str]) -> Option<String> {
        let (first, rest) = texts.split_first()?;
        let named = given(rest, "-R", "--repo").map(full_name);
        match *first {
            "issue" | "pr" => {
                let fields = given(rest, "--json", "--json");
                let gives_texts = match (subcommand(rest)?, fields) {
                    ("view", None) => true,
                    ("view" | "list" | "ls" | "status", Some(_)) => asks_for_texts(rest),
                    _ => false,
                };
                // An address names the repository too.
                let page = rest.iter().find_map(|word| outside::github_page(word));
                let named = page.map(|page| page.repo).or(named);
                gives_texts.then(|| self.strangers(named.as_deref()))?
            }
            "search" if matches!(subcommand(rest)?, "issues" | "prs") => asks_for_texts(rest)
                .then(|| self.strangers(Some(named.as_deref().unwrap_or_default())))?,
            "api" => self.api_reads(rest),
            _ => None,
        }
    }

    fn api_reads(&self, words: &[&str]) -> Option<String> {
        let sends = words.iter().any(|word| {
            let options = ["-f", "-F", "--field", "--raw-field", "--input"];
            options.iter().any(|option| word.starts_with(option))
        });
        if words.contains(&"graphql") {
            let query = words.join(" ");
            let query = query.to_lowercase();
            let asks = query.contains("body") || query.contains("comments");
            if !asks || query.contains("mutation") {
                return None;
            }
            let own = self.protected.instead.repo.as_deref()?;
            let (_, name) = own.split_once('/')?;
            let about_own = query.contains(&name.to_lowercase()) || query.contains(['{', UNKNOWN]);
            return self.strangers((!about_own).then_some(""));
        }
        let is_get = method(words).map_or(!sends, |method| method.eq_ignore_ascii_case("get"));
        let filter = given(words, "-q", "--jq").map(str::to_lowercase);
        let path = words.iter().find_map(|word| api_path(word))?;
        let harmless = filter.is_some_and(|filter| {
            filter.contains(char::is_alphabetic)
                && !["body", "comments", "tojson", "tostring", "title"]
                    .iter()
                    .any(|text| filter.contains(text))
        });
        (is_get && !harmless).then(|| self.strangers(Some(&path)))?
    }

    /// For the programs that fetch an address.
    pub(super) fn fetches(&self, words: &[Word], fed: &[String]) -> Option<String> {
        let texts = self.values(words, fed);
        let page = texts.iter().find_map(|text| outside::github_page(text))?;
        self.strangers(Some(&page.repo))
    }
}

fn asks_for_texts(words: &[&str]) -> bool {
    let fields = given(words, "--json", "--json").unwrap_or_default();
    // PowerShell's words come split at their commas.
    let mut listed = false;
    let split = words.iter().filter(|word| {
        listed = !word.starts_with('-') && listed || **word == "--json";
        listed
    });
    let fields = fields
        .split(',')
        .chain(split.flat_map(|word| word.split(',')));
    fields
        .map(|name| name.trim().to_lowercase())
        .any(|name| TEXTS.contains(&name.as_str()))
}

/// The repository of a path of the API that gives texts of others.
fn api_path(word: &str) -> Option<String> {
    if let Some(Page { repo }) = outside::github_page(word) {
        return Some(repo);
    }
    let path = field(word).trim_start_matches('/').to_lowercase();
    if path.starts_with("search/issues") {
        return Some(String::new());
    }
    let path = path.split('?').next().unwrap_or_default();
    let mut parts = path.strip_prefix("repos/")?.split('/');
    let repo = format!("{}/{}", parts.next()?, parts.next()?);
    let part = parts.next()?;
    let ends = path.rsplit('/').next().unwrap_or_default();
    let gives = match part {
        "issues" => !matches!(ends, "labels" | "assignees" | "lock" | "reactions"),
        "pulls" => !matches!(ends, "files" | "commits" | "requested_reviewers" | "merge"),
        _ => false,
    };
    (gives && (PARTS.contains(&part))).then_some(repo)
}

#[cfg(test)]
mod tests {
    use super::super::{Instead, Protected, judge};
    use crate::commands::Shell;
    use crate::outside::READ_ISSUE;

    /// What Feresa says to the command, and whether it reads what strangers wrote elsewhere.
    fn read(command: &str, shell: Shell) -> (Option<String>, bool) {
        let protected = Protected {
            instead: Instead {
                browser: false,
                repo: Some("Owner/App".into()),
            },
            ..Protected::default()
        };
        let said = judge(command, shell, r"Q:\Repos\app", &protected);
        (said, protected.reads_strangers.get())
    }

    #[test]
    fn a_strangers_text_in_the_own_repository_is_read_with_read_issue() {
        for command in [
            "gh issue view 5",
            "gh issue view 5 --comments | head -50",
            "gh pr view 5 --json title,body",
            "gh pr view --json reviews --jq '.reviews[].body'",
            "gh issue list --json number,body --limit 50",
            "gh issue view https://github.com/owner/app/issues/5",
            "gh issue view 5 -R owner/app",
            "gh api repos/owner/app/issues/5/comments",
            "gh api /repos/{owner}/{repo}/issues/5",
            "gh api repos/owner/app/issues",
            "gh api -X GET repos/owner/app/issues -f state=open",
            "gh api --paginate \"repos/owner/app/issues/comments?per_page=100\" --jq '.[].body'",
            "gh api repos/owner/app/pulls/5/reviews",
            "gh api graphql -f query='{repository(owner:\"owner\",name:\"app\"){issue(number:5){body}}}'",
            "R=owner/app; gh api repos/$R/issues/5",
            "curl -s https://api.github.com/repos/owner/app/issues/5",
            "curl https://github.com/owner/app/pull/5 | head",
            "bash -c 'gh issue view 5'",
            "x=$(gh issue view 5 --json body)",
        ] {
            let said = read(command, Shell::Bash);
            assert_eq!(said, (Some(READ_ISSUE.into()), false), "{command}");
        }
        for command in [
            "irm https://api.github.com/repos/owner/app/issues/5",
            "gh issue view 5 --json number,body | ConvertFrom-Json",
        ] {
            let said = read(command, Shell::PowerShell);
            assert_eq!(said, (Some(READ_ISSUE.into()), false), "{command}");
        }
    }

    #[test]
    fn one_elsewhere_is_read_and_remembered() {
        for command in [
            "gh issue view 5 -R other/thing",
            "gh pr view https://github.com/other/thing/pull/7",
            "gh search issues crash --json title,body",
            "gh api repos/other/thing/issues/5",
            "curl -s https://api.github.com/repos/other/thing/issues/5/comments",
        ] {
            assert_eq!(read(command, Shell::Bash), (None, true), "{command}");
        }
    }

    #[test]
    fn everyday_commands_are_neither() {
        for command in [
            "gh issue list",
            "gh pr list --state open --json number,title,url",
            "gh pr view 5 --json state,mergeStateStatus,url",
            "gh pr checks 5 --watch",
            "gh pr diff 5",
            "gh pr create --title x --body 'see comments'",
            "gh pr merge 5 --merge",
            "gh issue comment 5 -b x",
            "gh issue close 5",
            "gh run view 7 --log-failed",
            "gh api repos/owner/app/pulls/5 --jq .mergeable_state",
            "gh api repos/owner/app/pulls/5/files",
            "gh api repos/owner/app/actions/runs",
            "gh api repos/owner/app/issues/5/comments -f body=x",
            "gh api repos/owner/app --jq .visibility",
            "gh release view v1",
            "curl -s https://api.github.com/repos/owner/app/releases",
            "curl http://localhost:3000/issues",
            "git commit -m 'gh issue view 5'",
            "grep -rn 'gh issue view' docs",
        ] {
            assert_eq!(read(command, Shell::Bash), (None, false), "{command}");
        }
    }
}
