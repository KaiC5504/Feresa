//! Commands that would give an agent what strangers wrote on GitHub. In the project's repository
//! `read_issue` gives it without what the owner has not allowed; elsewhere the command runs, and the
//! session's risky ones wait for the owner from then on.

use super::instead::{field, full_name, given, method, subcommand};
use super::reader::{Reader, UNKNOWN};
use crate::commands::Word;
use crate::outside::{self, Page};

/// What `--json` gives of an issue or a pull request that holds texts of others.
const TEXTS: [&str; 4] = ["body", "comments", "reviews", "latestreviews"];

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
                let subcommand = subcommand(rest)?;
                if !matches!(subcommand, "view" | "list" | "ls" | "status") {
                    return None;
                }
                let fields = json_fields(rest);
                let gives_texts = match fields.is_empty() {
                    true => subcommand == "view",
                    false => asks_for(&fields, &TEXTS),
                };
                // A title alone is too useful to agents to refuse, but it is a stranger's text too.
                if fields.is_empty() || asks_for(&fields, &["title"]) {
                    self.protected.reads_strangers.set(true);
                }
                // An address names the repository too.
                let page = rest.iter().find_map(|word| outside::github_page(word));
                let named = page.map(|page| page.repo).or(named);
                gives_texts.then(|| self.strangers(named.as_deref()))?
            }
            "search" if matches!(subcommand(rest)?, "issues" | "prs") => {
                self.protected.reads_strangers.set(true);
                let gives_texts = asks_for(&json_fields(rest), &TEXTS);
                (gives_texts && self.is_own_search(rest)).then(|| outside::READ_ISSUE.into())
            }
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
            if query.contains("query=@") || words.iter().any(|word| word.starts_with("--input")) {
                self.protected.reads_strangers.set(true);
                return None;
            }
            let asks = query.contains("body") || query.contains("comments");
            if !asks || query.contains("mutation") {
                return None;
            }
            let own = self.protected.instead.repo.as_deref()?;
            let (_, name) = own.split_once('/')?;
            let mut names = query.split(|c: char| !(c.is_alphanumeric() || "-_.".contains(c)));
            let about_own = names.any(|it| it.eq_ignore_ascii_case(name))
                || ["{owner}", "{repo}", "=:owner", "=:repo"]
                    .iter()
                    .any(|own| query.contains(own))
                || query.contains(UNKNOWN);
            return self.strangers((!about_own).then_some(""));
        }
        let is_get = method(words).map_or(!sends, |method| method.eq_ignore_ascii_case("get"));
        let filter = given(words, "-q", "--jq").map(str::to_lowercase);
        let harmless = filter.is_some_and(|filter| {
            !["body", "comments", "title"]
                .iter()
                .any(|text| filter.contains(text))
                && names_fields(&filter)
        });
        if harmless {
            return None;
        }
        let of_search = |word: &&str| word.trim_start_matches('/').starts_with("search/issues");
        // A search only reads, also with fields, which gh would otherwise send.
        if words.iter().any(of_search) {
            let own = self.is_own_search(words);
            return self.strangers((!own).then_some(""));
        }
        let path = words.iter().find_map(|word| api_path(word))?;
        is_get.then(|| self.strangers(Some(&path)))?
    }

    /// Whether a search of GitHub can find something in the project's repository.
    fn is_own_search(&self, words: &[&str]) -> bool {
        let Some(own) = self.protected.instead.repo.as_deref() else {
            return false;
        };
        let own = own.to_lowercase();
        let owner = own.split('/').next().unwrap_or_default();
        let said = words.join(" ").to_lowercase();
        let said = said.replace("%2f", "/").replace("%3a", ":");
        let by =
            given(words, "--owner", "--owner").is_some_and(|by| by.eq_ignore_ascii_case(owner));
        let of_owner = |kind: &str| {
            let mut found = said.match_indices(kind);
            found.any(|(at, _)| {
                let rest = &said[at + kind.len()..];
                rest.strip_prefix(owner).is_some_and(|rest| {
                    !rest.starts_with(|c: char| c.is_alphanumeric() || c == '-')
                })
            })
        };
        by || said.contains(UNKNOWN) || said.contains(&own) || of_owner("user:") || of_owner("org:")
    }

    /// For the programs that fetch an address.
    pub(super) fn fetches(&self, words: &[Word], fed: &[String]) -> Option<String> {
        let texts = self.values(words, fed);
        let page = texts.iter().find_map(|text| outside::github_page(text))?;
        self.strangers(Some(&page.repo))
    }
}

fn json_fields(words: &[&str]) -> Vec<String> {
    let fields = given(words, "--json", "--json").unwrap_or_default();
    // PowerShell's words come split at their commas.
    let mut listed = false;
    let split = words.iter().filter(|word| {
        listed = !word.starts_with('-') && listed || **word == "--json";
        listed && !word.starts_with('-')
    });
    let fields = fields
        .split(',')
        .chain(split.flat_map(|word| word.split(',')));
    let fields = fields.map(|name| name.trim().to_lowercase());
    fields.filter(|name| !name.is_empty()).collect()
}

fn asks_for(fields: &[String], names: &[&str]) -> bool {
    fields.iter().any(|field| names.contains(&field.as_str()))
}

/// Whether a filter of `jq` answers with fields it names, and not with whole issues or comments.
fn names_fields(filter: &str) -> bool {
    let (mut depth, mut quoted, mut from) = (0, false, 0);
    let mut stages = Vec::new();
    for (at, c) in filter.char_indices() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '|' if depth == 0 => {
                stages.push(filter[from..at].trim());
                from = at + 1;
            }
            _ => {}
        }
    }
    stages.push(filter[from..].trim());
    let passes_on = |stage: &str| {
        matches!(
            stage,
            "first" | "last" | "sort" | "unique" | "add" | "tostring"
        ) || stage.starts_with('@')
            || stage.starts_with("join(")
    };
    let Some(last) = stages.into_iter().rev().find(|stage| !passes_on(stage)) else {
        return false;
    };
    let within = |open: &str, close| {
        last.strip_prefix(open)
            .and_then(|it| it.strip_suffix(close))
    };
    if let Some(inner) = within("map(", ')').or_else(|| within("[", ']')) {
        return names_fields(inner);
    }
    let last_name = last
        .trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_')
        .rsplit(['.', '['])
        .next()
        .unwrap_or_default();
    matches!(last, "length" | "keys")
        || last.starts_with(['{', '"'])
        || (last.starts_with('.')
            && last_name.starts_with(char::is_alphabetic)
            && last_name != "items")
}

/// The repository of a path of the API that gives texts of others.
fn api_path(word: &str) -> Option<String> {
    if let Some(Page { repo }) = outside::github_page(word) {
        return Some(repo);
    }
    let path = field(word).trim_start_matches('/').to_lowercase();
    let path = path.split('?').next().unwrap_or_default();
    let mut parts = path.strip_prefix("repos/")?.split('/');
    let repo = format!("{}/{}", parts.next()?, parts.next()?);
    let part = parts.next()?;
    let ends = path.rsplit('/').next().unwrap_or_default();
    let gives = match part {
        "issues" => !matches!(ends, "labels" | "assignees" | "lock" | "reactions"),
        "pulls" => !matches!(ends, "files" | "commits" | "requested_reviewers" | "merge"),
        "events" | "comments" => true,
        _ => false,
    };
    gives.then_some(repo)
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
            "gh api repos/owner/app/issues/5/comments --jq 'last'",
            "gh api repos/owner/app/issues/5/comments --jq '.[] | select(.user.login==\"x\")'",
            "gh api repos/owner/app/issues --jq '.[] | select(.pull_request == null)'",
            "gh api repos/owner/app/issues --jq '.[] | @json'",
            "gh api repos/owner/app/issues/5/comments --jq '.[0]'",
            "gh api repos/owner/app/events",
            "gh api 'search/issues?q=repo:owner/app+is:open'",
            "gh api -X GET search/issues -f q='repo:Owner/App crash' --jq '.items[]'",
            "gh api -X GET search/issues -f q='user:owner crash'",
            "gh api graphql -F owner='{owner}' -F name='{repo}' -f query='query($owner:String!,$name:String!){repository(owner:$owner,name:$name){issue(number:5){body}}}'",
            "curl 'https://api.github.com/search/issues?q=repo%3Aowner%2Fapp'",
            "R=owner/app; gh api repos/$R/issues/5",
            "curl -s https://api.github.com/repos/owner/app/issues/5",
            "curl https://github.com/owner/app/pull/5 | head",
            "bash -c 'gh issue view 5'",
            "x=$(gh issue view 5 --json body)",
        ] {
            let said = read(command, Shell::Bash);
            assert_eq!(said.0.as_deref(), Some(READ_ISSUE), "{command}");
        }
        for command in [
            "gh search issues 'repo:owner/app crash' --json title,body",
            "gh search issues crash --owner owner --json body",
            "irm https://api.github.com/repos/owner/app/issues/5",
            "gh issue view 5 --json number,body | ConvertFrom-Json",
        ] {
            let said = read(command, Shell::PowerShell);
            assert_eq!(said.0.as_deref(), Some(READ_ISSUE), "{command}");
        }
    }

    #[test]
    fn one_elsewhere_and_a_list_of_titles_are_read_and_remembered() {
        for command in [
            "gh issue view 5 -R other/thing",
            "gh pr view https://github.com/other/thing/pull/7",
            "gh search issues crash --json title,body",
            "gh api 'search/issues?q=repo:other/thing'",
            "gh api -X GET search/issues -f q='user:owner-too crash'",
            "gh api graphql -f query='{repository(owner:\"other\",name:\"thing\"){issue(number:5){body}}}'",
            "gh api graphql -f owner=other -f name=thing -f query='query($owner:String!,$name:String!){repository(owner:$owner,name:$name){issue(number:5){body}}}'",
            "gh api graphql -F query=@q.graphql",
            "gh issue list",
            "gh pr list --state open --json number,title,url",
            "gh api repos/other/thing/issues/5",
            "curl -s https://api.github.com/repos/other/thing/issues/5/comments",
        ] {
            assert_eq!(read(command, Shell::Bash), (None, true), "{command}");
        }
    }

    #[test]
    fn everyday_commands_are_neither() {
        for command in [
            "gh issue list --json number,labels",
            "gh pr view 5 --json state,mergeStateStatus,url",
            "gh pr checks 5 --watch",
            "gh pr diff 5",
            "gh pr create --title x --body 'see comments'",
            "gh pr merge 5 --merge",
            "gh issue comment 5 -b x",
            "gh issue close 5",
            "gh run view 7 --log-failed",
            "gh api repos/owner/app/pulls/5 --jq .mergeable_state",
            "gh api repos/owner/app/issues --jq '.[] | [.number, .state] | @tsv'",
            "gh api repos/owner/app/issues --jq '.[] | select(.pull_request == null) | .number'",
            "gh api repos/owner/app/issues --jq 'map(.number)'",
            "gh api repos/owner/app/issues --jq length",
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
