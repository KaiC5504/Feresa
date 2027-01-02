//! Commands that would give an agent what strangers wrote on GitHub. In the project's repository
//! `read_issue` gives it without what the owner has not allowed; elsewhere the command runs, and the
//! session's risky ones wait for the owner from then on, unless GitHub says it is all the owner's.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use futures_util::future::join_all;
use tokio::time::timeout;

use super::code::repo_at;
use super::instead::{field, full_name, given, method, subcommand};
use super::reader::{Reader, UNKNOWN};
use crate::commands::{Shell, Word};
use crate::git;
use crate::outside::{self, Listed, Page, Prints};
use crate::patience::at_most;

/// What `--json` gives of an issue or a pull request that holds texts of others.
const TEXTS: [&str; 4] = ["body", "comments", "reviews", "latestreviews"];
/// What it gives of others than whoever wrote the item.
const BESIDE: [&str; 5] = ["commits", "subissues", "parent", "blockedby", "blocking"];

/// How often a loop may ask GitHub, each time with a look-up of its own.
const MOST_TIMES: usize = 8;
/// In how many folders one call has Git asked for their remotes.
const MOST_FOLDERS: usize = 6;
const FOLDERS_LOOKED_AT: Duration = at_most(4);
/// Parts of the API's paths of a repository that give texts.
const GIVING: [&str; 4] = ["issues", "pulls", "events", "comments"];
/// What GitHub CLI takes a value for, in a list or a search, that says which items it answers with.
const PICKS: [&str; 41] = [
    "-R",
    "--repo",
    "-s",
    "--state",
    "-l",
    "--label",
    "-L",
    "--limit",
    "-A",
    "--author",
    "-a",
    "--assignee",
    "-S",
    "--search",
    "-m",
    "--milestone",
    "--mention",
    "-H",
    "--head",
    "-B",
    "--base",
    "--app",
    "--owner",
    "--match",
    "--sort",
    "--order",
    "--created",
    "--updated",
    "--closed",
    "--merged-at",
    "--involves",
    "--mentions",
    "--commenter",
    "--comments",
    "--language",
    "--visibility",
    "--reactions",
    "--interactions",
    "--checks",
    "--review",
    "--reviewed-by",
];
/// The same without a value.
const PICKS_ALONE: [&str; 9] = [
    "-d",
    "--draft",
    "--archived",
    "--locked",
    "--merged",
    "--include-prs",
    "--no-assignee",
    "--no-label",
    "--no-milestone",
];
/// What only says how the answer is shown.
const SHOWS: [&str; 5] = ["--json", "-q", "--jq", "-t", "--template"];

/// What a command prints of items beside their titles.
#[derive(Clone, Copy, Default)]
struct Gives {
    /// The descriptions.
    whole: bool,
    comments: bool,
    /// Texts of others that are not looked up.
    beside: bool,
}

impl Reader<'_> {
    /// The repository GitHub CLI takes from the folder, when that is another project's.
    pub(super) fn repo_there(&self) -> Option<&str> {
        let folder = self.path_of(self.cwd())?;
        let found = self.protected.others.get(folder.trim_start_matches('/'))?;
        (!self.protected.changes_gh).then_some(found)
    }

    /// `named` is the repository the command tells, if any.
    fn is_own(&self, named: Option<&str>) -> bool {
        let own = self.protected.instead.repo.as_deref();
        own.is_some_and(|own| {
            named.is_none_or(|named| {
                named.contains([UNKNOWN, '{', ':', '$']) || named.eq_ignore_ascii_case(own)
            })
        })
    }

    /// People's texts are what the command is about to print, of this repository or, when `named`
    /// tells of none, of a repository the text does not tell.
    fn strangers(&self, named: Option<&str>) -> Option<String> {
        if self.is_own(named) {
            return Some(outside::READ_ISSUE.into());
        }
        self.prints(Prints::Unknown(outside::texts_in_repo(
            named.unwrap_or_default(),
        )));
        None
    }

    pub(super) fn prints(&self, it: Prints) {
        self.has_printed();
        let mut prints = self.protected.prints.borrow_mut();
        if !prints.contains(&it) {
            prints.push(it);
        }
    }

    /// `words` are what comes after `gh`, and `texts` their values.
    pub(super) fn gh_reads(&self, words: &[Word], texts: &[&str]) -> Option<String> {
        let (first, rest) = texts.split_first()?;
        let named = given(rest, "-R", "--repo").map(full_name);
        let named = named.or_else(|| self.repo_there().map(str::to_owned));
        match *first {
            "issue" | "pr" => {
                let subcommand = subcommand(rest)?;
                if !matches!(subcommand, "view" | "list" | "ls" | "status") {
                    return None;
                }
                let fields = json_fields(rest);
                let whole = match fields.is_empty() {
                    true => subcommand == "view",
                    false => asks_for(&fields, &["body"]),
                };
                let is_view = subcommand == "view";
                let comments = asks_for(&fields, &TEXTS[1..])
                    || (is_view
                        && rest.iter().any(|word| {
                            *word == "-c" || word.split('=').next() == Some("--comments")
                        }));
                let beside = asks_for(&fields, &BESIDE);
                // An address names the repository too.
                let page = rest.iter().find_map(|word| outside::github_page(word));
                let named = page.map(|page| page.repo).or(named);
                if (whole || comments) && self.is_own(named.as_deref()) {
                    return Some(outside::READ_ISSUE.into());
                }
                // A title alone is too useful to agents to refuse, but somebody wrote it too.
                if whole || comments || beside || fields.is_empty() || asks_for(&fields, &["title"])
                {
                    let kind = if *first == "issue" {
                        "issue"
                    } else {
                        "pull request"
                    };
                    let what = match (is_view, named.as_deref()) {
                        (false, None) => format!("a list of {kind}s"),
                        (false, Some(repo)) => format!("a list of {kind}s in {repo}"),
                        (true, repo) => {
                            let number = rest.iter().find_map(|word| number_in(word));
                            let one = match number {
                                Some(number) => format!("{kind} #{number}"),
                                None if *first == "issue" => "an issue".to_owned(),
                                None => "a pull request".to_owned(),
                            };
                            repo.map_or(one.clone(), |repo| format!("{one} in {repo}"))
                        }
                    };
                    let what = match what.contains([UNKNOWN, '$']) {
                        true => outside::texts_in_repo(""),
                        false => what,
                    };
                    let gives = Gives {
                        whole,
                        comments,
                        beside,
                    };
                    self.prints_items(words, texts, what, gives);
                }
                None
            }
            "search" if matches!(subcommand(rest)?, "issues" | "prs") => {
                let fields = json_fields(rest);
                let gives_texts = asks_for(&fields, &TEXTS);
                if gives_texts && self.is_own_search(rest) {
                    return Some(outside::READ_ISSUE.into());
                }
                let what = "a search of GitHub".to_owned();
                let gives = Gives {
                    whole: gives_texts,
                    ..Gives::default()
                };
                self.prints_items(words, texts, what, gives);
                None
            }
            "api" => self.api_reads(rest),
            _ => None,
        }
    }

    /// Has whoever wrote the items looked up, where the text tells which they are.
    fn prints_items(&self, words: &[Word], texts: &[&str], what: String, gives: Gives) {
        let can_ask = !gives.beside && !self.protected.changes_gh;
        let asked = can_ask.then(|| self.each_time(words, texts)).flatten();
        let listed = asked.and_then(|asked| {
            let each = asked.iter().map(|texts| {
                let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
                let (args, names_repo) = asking_ids(&texts, self.shell)?;
                let is_view = args.get(1).is_some_and(|word| word == "view");
                let is_named = args.last().is_some_and(|word| word != "--");
                let folder = match names_repo {
                    true => None,
                    false => Some(self.path_of(self.cwd())?),
                };
                let what = what.clone();
                Some(Prints::Listed(Listed {
                    args,
                    folder,
                    what,
                    whole: gives.whole,
                    comments: gives.comments,
                    settled: is_view && is_named && !gives.comments,
                    again: is_view && !is_named && self.protected.code.moves.get(),
                }))
            });
            each.collect::<Option<Vec<Prints>>>()
        });
        let listed = listed.unwrap_or_else(|| vec![Prints::Unknown(what)]);
        listed.into_iter().for_each(|it| self.prints(it));
    }

    /// What the words are each time a loop over one variable runs them; `None` when the text does
    /// not tell.
    fn each_time(&self, words: &[Word], texts: &[&str]) -> Option<Vec<Vec<String>>> {
        let values: Vec<_> = words.iter().map(|word| self.filled(word, &[])).collect();
        // `{}` and `%1` stand for what `find` and a batch file put there.
        let is_open = |value: &String| value.contains([UNKNOWN, '%']) || value.contains("{}");
        if values.iter().flatten().any(is_open) {
            return None;
        }
        // Bash makes several words of these.
        let is_split = |(word, values): (&Word, &Vec<String>)| {
            let apart = |c: char| c.is_whitespace() || "*?[".contains(c);
            !word.quoted && word.text.contains('$') && values.iter().any(|it| it.contains(apart))
        };
        if self.shell == Shell::Bash && words.iter().zip(&values).any(is_split) {
            return None;
        }
        let mut varying = values.iter().filter(|values| values.len() != 1);
        let Some(times) = varying.next().map(Vec::len) else {
            return Some(vec![texts.iter().copied().map(str::to_owned).collect()]);
        };
        // PowerShell can give a search all of them at once.
        let is_loop = self.shell == Shell::Bash || texts.first() != Some(&"search");
        if !is_loop || !(2..=MOST_TIMES).contains(&times) || varying.next().is_some() {
            return None;
        }
        let nth = |at: usize| {
            let words = values.iter().map(move |values| match values.as_slice() {
                [value] => value.clone(),
                values => values[at].clone(),
            });
            words.collect()
        };
        Some((0..times).map(nth).collect())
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
                self.prints(Prints::Unknown(outside::texts_in_repo("")));
                return None;
            }
            let asks = query.contains("body") || query.contains("comments");
            if !asks || query.contains("mutation") {
                return None;
            }
            let own = self.protected.instead.repo.as_deref();
            let Some((_, name)) = own.and_then(|own| own.split_once('/')) else {
                return self.strangers(Some(""));
            };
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
        let (word, path) = words
            .iter()
            .find_map(|word| Some((word, api_path(word)?)))?;
        if !is_get {
            return None;
        }
        let item = api_item(word).filter(|_| {
            let elsewhere = words.iter().any(|word| word.starts_with("--hostname"));
            !self.is_own(Some(&path)) && !self.protected.changes_gh && !elsewhere
        });
        let Some((kind, number, comments)) = item else {
            return self.strangers(Some(&path));
        };
        let args = [kind, "view", "--json", "id", "-R", &path, "--", number];
        self.prints(Prints::Listed(Listed {
            args: args.map(str::to_owned).to_vec(),
            folder: None,
            what: outside::texts_in_repo(&path),
            whole: true,
            comments,
            settled: !comments,
            again: false,
        }));
        None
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

fn number_in(word: &str) -> Option<u32> {
    let path = word.split(['?', '#']).next()?;
    path.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

/// What makes GitHub CLI answer with the ids of the same items, and whether that names their
/// repository. `None` when the words may mean something else.
fn asking_ids(texts: &[&str], shell: Shell) -> Option<(Vec<String>, bool)> {
    let (first, rest) = texts.split_first()?;
    let (mut picks, mut named) = (Vec::new(), Vec::new());
    let mut names_repo = *first == "search";
    let mut words = rest.iter().copied().peekable();
    while let Some(word) = words.next() {
        if word == "--" {
            named.extend(words.by_ref());
            break;
        }
        if !word.starts_with('-') {
            named.push(word);
            continue;
        }
        let (name, joined) = match word.starts_with("--") {
            true => word
                .split_once('=')
                .map_or((word, None), |(name, value)| (name, Some(value))),
            false => (word.get(..2)?, word.get(2..).filter(|it| !it.is_empty())),
        };
        if PICKS_ALONE.contains(&name) {
            picks.push(word.to_owned());
            continue;
        }
        let shows = SHOWS.contains(&name);
        // A number of them picks what a search finds.
        if name == "-c" || (name == "--comments" && *first != "search") {
            continue;
        }
        if !shows && !PICKS.contains(&name) {
            return None;
        }
        let value = match joined {
            Some(value) => value,
            None => words.next()?,
        };
        if shows {
            // PowerShell's words come split at their commas.
            let split = shell == Shell::PowerShell && name == "--json";
            while split && words.next_if(|word| !word.starts_with('-')).is_some() {}
            continue;
        }
        names_repo |= matches!(name, "-R" | "--repo");
        picks.extend([name.to_owned(), value.to_owned()]);
    }
    let (subcommand, named) = named.split_first()?;
    let is_plain = match (*first, *subcommand) {
        (_, "list" | "ls") => named.is_empty(),
        ("pr", "view") => named.len() <= 1,
        ("issue", "view") => named.len() == 1,
        ("search", _) => shell != Shell::PowerShell || named.len() <= 1,
        _ => false,
    };
    names_repo |= named
        .iter()
        .any(|word| outside::github_page(word).is_some());
    let start = [first, subcommand, "--json", "id"].map(str::to_owned);
    let end = named.iter().map(|word| (*word).to_owned());
    let args = start.into_iter().chain(picks);
    let args = args.chain(["--".to_owned()]).chain(end);
    is_plain.then(|| (args.collect(), names_repo))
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

/// The repositories of those folders whose remotes are all on GitHub and none the project's own.
/// Any other folder counts as the project's, which refuses more.
pub(super) async fn repos_elsewhere(own: &str, folders: Vec<String>) -> HashMap<String, String> {
    let each = folders.iter().take(MOST_FOLDERS).map(async |folder| {
        let folder = folder.trim_start_matches('/');
        let at = match folder.contains(':') {
            true => folder.to_owned(),
            false => format!("/{folder}"),
        };
        let at = Path::new(&at);
        // `remote -v` gives the addresses as Git's `insteadOf` changes them.
        let remotes = ["remote", "-v"];
        let chosen = ["config", "--get-regexp", r"^remote\..*\.gh-resolved$"];
        let (remotes, chosen) = tokio::join!(git::text(at, &remotes), git::text(at, &chosen));
        let repo = repo_of_remotes(&remotes.ok()?, &chosen.unwrap_or_default(), own)?;
        Some((folder.to_owned(), repo))
    });
    let found = timeout(FOLDERS_LOOKED_AT, join_all(each)).await;
    found.unwrap_or_default().into_iter().flatten().collect()
}

/// `chosen` has the remotes GitHub CLI was told to use, as Git's settings give them.
fn repo_of_remotes(remotes: &str, chosen: &str, own: &str) -> Option<String> {
    let mut named = Vec::new();
    for line in remotes.lines() {
        let (name, rest) = line.split_once('\t')?;
        let address = rest.split_whitespace().next()?;
        named.push((name, repo_at(address)?));
    }
    let told = chosen.lines().filter_map(|line| line.split_once(' '));
    let told = told.map(|(_, value)| value.trim());
    let told: Vec<String> = told
        .filter(|value| *value != "base")
        .map(full_name)
        .collect();
    let mut all = named.iter().map(|(_, repo)| repo).chain(&told);
    if all.any(|repo| repo.eq_ignore_ascii_case(own)) {
        return None;
    }
    let first = ["upstream", "github", "origin"]
        .iter()
        .find_map(|it| named.iter().find(|(name, _)| name == it));
    let found = first.or(named.first()).map(|(_, repo)| repo.clone());
    told.into_iter().next().or(found)
}

/// Whether the command may have GitHub CLI answer for another account or repository than Feresa's
/// own look does.
pub(super) fn changes_gh(command: &str) -> bool {
    let command = command.to_lowercase();
    let signs = [
        "git_dir",
        "git_common_dir",
        "git_config",
        "insteadof",
        ".git/config",
        r".git\config",
        "gh_repo",
        "gh_host",
        "gh_token",
        "github_token",
        "gh_enterprise_token",
        "gh_config_dir",
        "gh_force_tty",
        "set-default",
        "auth switch",
        "auth login",
        "alias set",
        "remote add",
        "remote set-url",
        "remote rename",
        "gh-resolved",
    ];
    let sets_remote = command.contains("config") && command.contains("remote.");
    sets_remote || signs.iter().any(|sign| command.contains(sign))
}

/// The one item a path of the API is about: how GitHub CLI calls its kind, its number, and whether
/// the path gives its comments. `None` for any other path, and for one with something unknown.
fn api_item(word: &str) -> Option<(&'static str, &str, bool)> {
    let path = word.trim_start_matches('/').split('?').next()?;
    let parts: Vec<&str> = path.split('/').collect();
    let (kind, number, ends) = match parts[..] {
        ["repos", _, _, "issues", number, ref ends @ ..] => ("issue", number, ends),
        ["repos", _, _, "pulls", number, ref ends @ ..] => ("pr", number, ends),
        _ => return None,
    };
    let comments = match ends {
        [] => false,
        ["comments"] => true,
        ["reviews"] => kind == "pr",
        _ => return None,
    };
    let is_plain = |part: &&str| {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        !part.is_empty() && part.chars().all(plain)
    };
    let is_number = !number.is_empty() && number.chars().all(|c| c.is_ascii_digit());
    (is_number && parts.iter().all(is_plain)).then_some((kind, number, comments))
}

/// The repository of a path of the API that gives texts of others.
fn api_path(word: &str) -> Option<String> {
    if let Some(Page { repo }) = outside::github_page(word) {
        return Some(repo);
    }
    let path = field(word).trim_start_matches('/').to_lowercase();
    let path = path.split('?').next().unwrap_or_default();
    let mut parts = path.strip_prefix("repos/")?.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    // One variable can hold both.
    let (repo, part) = match owner.contains([UNKNOWN, '$']) && GIVING.contains(&name) {
        true => (owner.to_owned(), name),
        false => (format!("{owner}/{name}"), parts.next()?),
    };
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
    use crate::outside::{Prints, READ_ISSUE};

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
        let prints = !protected.prints.borrow().is_empty();
        (said, prints)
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
            "gh api \"repos/$FERESA_NOT_SET/issues/5/comments\"",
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

    fn asked(command: &str, shell: Shell) -> Vec<Prints> {
        let protected = Protected {
            instead: Instead {
                browser: false,
                repo: Some("Owner/App".into()),
            },
            changes_gh: super::changes_gh(command),
            ..Protected::default()
        };
        assert_eq!(
            judge(command, shell, r"Q:\Repos\app", &protected),
            None,
            "{command}"
        );
        protected.prints.into_inner()
    }

    #[test]
    fn who_wrote_a_list_is_looked_up_with_the_same_question() {
        let here = Some("q:/repos/app");
        for (command, shell, args, folder) in [
            (
                "gh issue list",
                Shell::Bash,
                "issue list --json id --",
                here,
            ),
            (
                "gh issue list -L50 --state=all --label 'a b' --json number,title --jq '.[].title' | head",
                Shell::Bash,
                "issue list --json id -L 50 --state all --label a b --",
                here,
            ),
            (
                "gh pr list --json number,title,url --state open --draft",
                Shell::PowerShell,
                "pr list --json id --state open --draft --",
                here,
            ),
            (
                "R=owner/app; gh pr ls -R $R -S 'is:open x'",
                Shell::Bash,
                "pr ls --json id -R owner/app -S is:open x --",
                None,
            ),
            (
                "cd ../other && gh pr view --json title,state",
                Shell::Bash,
                "pr view --json id --",
                Some("q:/repos/other"),
            ),
            (
                "Q='crash window'; gh search issues \"$Q\" --json title",
                Shell::Bash,
                "search issues --json id -- crash window",
                None,
            ),
            (
                "gh pr view 7 --json title",
                Shell::Bash,
                "pr view --json id -- 7",
                here,
            ),
            (
                "gh issue view https://github.com/other/thing/issues/5",
                Shell::Bash,
                "issue view --json id -- https://github.com/other/thing/issues/5",
                None,
            ),
            (
                "gh search issues --repo other/thing crash --json title -- -label:bug",
                Shell::Bash,
                "search issues --json id --repo other/thing -- crash -label:bug",
                None,
            ),
        ] {
            let prints = asked(command, shell);
            let [Prints::Listed(it)] = &prints[..] else {
                panic!("{command}: {prints:?}");
            };
            assert_eq!(it.args.join(" "), args, "{command}");
            assert_eq!(it.folder.as_deref(), folder, "{command}");
            assert_eq!(it.whole, command.starts_with("gh issue view"), "{command}");
        }
    }

    #[test]
    fn one_item_elsewhere_is_looked_up_with_its_comments() {
        for (command, args, comments) in [
            (
                "gh issue view 5 -R other/thing --comments",
                "issue view --json id -R other/thing -- 5",
                true,
            ),
            (
                "gh pr view 5 -c -R other/thing",
                "pr view --json id -R other/thing -- 5",
                true,
            ),
            (
                "gh pr view 5 -R other/thing --json title,reviews",
                "pr view --json id -R other/thing -- 5",
                true,
            ),
            (
                "gh api repos/other/thing/issues/5",
                "issue view --json id -R other/thing -- 5",
                false,
            ),
            (
                "gh api 'repos/other/thing/pulls/5/comments?per_page=100' --jq '.[].body'",
                "pr view --json id -R other/thing -- 5",
                true,
            ),
            (
                "gh api /repos/other/thing/pulls/5/reviews",
                "pr view --json id -R other/thing -- 5",
                true,
            ),
        ] {
            let prints = asked(command, Shell::Bash);
            let [Prints::Listed(it)] = &prints[..] else {
                panic!("{command}: {prints:?}");
            };
            assert_eq!(it.args.join(" "), args, "{command}");
            assert_eq!(
                (it.comments, it.settled),
                (comments, !comments),
                "{command}"
            );
        }
    }

    #[test]
    fn the_pull_request_of_a_branch_the_command_goes_to_is_looked_up_at_its_end_too() {
        for (command, again) in [
            ("git switch theirs && gh pr view --json title", true),
            ("gh pr view --json title", false),
            ("git switch theirs && gh pr view 7 --json title", false),
        ] {
            let prints = asked(command, Shell::Bash);
            let [Prints::Listed(it)] = &prints[..] else {
                panic!("{command}: {prints:?}");
            };
            assert_eq!(it.again, again, "{command}");
        }
    }

    #[test]
    fn a_short_loop_is_looked_up_each_time() {
        let prints = asked(
            "for n in 5 7; do gh pr view $n --json title; done",
            Shell::Bash,
        );
        let args = prints.iter().map(|it| match it {
            Prints::Listed(it) => it.args.join(" "),
            Prints::Unknown(what) => panic!("{what}"),
        });
        let args: Vec<String> = args.collect();
        assert_eq!(args, ["pr view --json id -- 5", "pr view --json id -- 7"]);
    }

    #[test]
    fn a_command_in_another_projects_folder_is_about_that_one() {
        let protected = || Protected {
            instead: Instead {
                browser: false,
                repo: Some("Owner/App".into()),
            },
            others: [("q:/repos/other".into(), "other/thing".into())].into(),
            ..Protected::default()
        };
        let judged = |command| {
            let protected = protected();
            let said = judge(command, Shell::Bash, r"Q:\Repos\app", &protected);
            (said, protected.prints.into_inner())
        };
        for command in [
            "cd ../other && gh issue view 5 --comments",
            "cd ../other && gh api repos/{owner}/{repo}/issues/5",
            "(cd /q/repos/other; gh api repos/:owner/:repo/issues/5)",
        ] {
            let (said, prints) = judged(command);
            assert_eq!(said, None, "{command}");
            let [Prints::Listed(it)] = &prints[..] else {
                panic!("{command}: {prints:?}");
            };
            assert!(it.what.ends_with(" in other/thing"), "{command}: {it:?}");
        }
        for command in [
            "cd ../other && gh issue create -t x -b y",
            "cd ../other && gh issue edit 5 --title x",
        ] {
            assert_eq!(judged(command), (None, Vec::new()), "{command}");
        }
        for command in [
            "cd ../other && gh issue view 5 -R owner/app",
            "(cd ../other); gh issue view 5",
            "cd ../unknown && gh issue view 5",
            "cd ../other && gh issue create -R owner/app -t x -b y",
        ] {
            assert!(judged(command).0.is_some(), "{command}");
        }
    }

    #[test]
    fn a_folder_with_a_remote_of_the_project_is_the_projects() {
        let repo =
            |remotes: &str, chosen: &str| super::repo_of_remotes(remotes, chosen, "owner/app");
        let of =
            |name: &str, repo: &str| format!("{name}\thttps://github.com/{repo}.git (fetch)\n");
        let both = of("origin", "me/thing") + &of("upstream", "other/thing");
        assert_eq!(repo(&both, "").as_deref(), Some("other/thing"));
        let ssh = "origin\tgit@github.com:Other/Thing.git (push)";
        assert_eq!(repo(ssh, "").as_deref(), Some("other/thing"));
        assert_eq!(repo("", ""), None);
        assert_eq!(repo(&(both.clone() + &of("mine", "Owner/App")), ""), None);
        assert_eq!(repo("origin\tgit@work:owner/app.git (fetch)", ""), None);
        let chosen = "remote.origin.gh-resolved Owner/App";
        assert_eq!(repo(&both, chosen), None);
    }

    #[test]
    fn what_cannot_be_looked_up_counts_as_a_strangers() {
        for command in [
            "gh api repos/other/thing/issues/5/timeline",
            "gh api --hostname x.invalid repos/other/thing/issues/5",
            "gh pr status",
            "gh pr list -R o/x --json number | xargs -I{} gh pr view {} -R o/x",
            "gh pr list -R o/x --json number | xargs -n1 gh pr view --json title",
            "find . -name x -exec gh pr view {} --json title \\;",
            "gh pr view %1 --json title",
            "gh pr view 5 --json title,commits",
            "gh issue view 5 --json title,subIssues",
            "gh issue view 5 --json parent",
            "for q in 'crash window' 'black screen'; do gh search issues $q --json title; done",
            "O='-l bug -s all'; gh issue list $O",
            "gh issue list --search \"$(cat q.txt)\"",
            "gh issue list $OPTIONS",
            "for q in a b c d e f g h i; do gh search issues $q; done",
            "for q in a b; do for r in o/a o/b; do gh search issues $q -R $r; done; done",
            "for q in $(cat q.txt); do gh search issues $q; done",
            "gh issue list --some-new-option x",
            "gh issue list -R",
            "GH_REPO=other/thing gh issue list",
            "export GH_HOST=example.invalid; gh pr list",
            "gh repo set-default other/thing && gh issue list",
            "git config remote.origin.url https://github.com/other/thing && gh issue list",
            "GIT_DIR=../other/.git gh issue list",
            "git remote add upstream https://github.com/other/thing && gh issue list",
            "cd \"$(mktemp -d)\" && gh issue list",
        ] {
            let prints = asked(command, Shell::Bash);
            assert!(
                matches!(&prints[..], [Prints::Unknown(_)]),
                "{command}: {prints:?}"
            );
        }
        let named = |command| match &asked(command, Shell::Bash)[..] {
            [Prints::Unknown(what)] => what.clone(),
            prints => panic!("{prints:?}"),
        };
        let what = named("gh issue view 5 -R other/thing --json parent");
        assert_eq!(what, "issue #5 in other/thing");
        let what = named("gh api repos/other/thing/issues");
        assert_eq!(what, "what people wrote in other/thing");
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
