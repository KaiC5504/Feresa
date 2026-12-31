//! A session Claude works in by itself merges only through a pull request whose checks have
//! passed.

use std::cell::{Cell, RefCell};
use std::path::Path;

use feresa_protocol::{
    CheckState, GithubItemParams, GithubKind, GithubLink, GithubPullChecks, Session, SessionId,
};

use super::reader::Reader;
use crate::commands::Word;
use crate::store::now_ms;
use crate::{Core, github};

/// GitHub lists a push's first checks within this long.
const CHECKS_APPEAR_MS: i64 = 2 * 60 * 1000;

const NOT_BY_API: &str = "Feresa stopped this: merge the pull request with `gh pr merge <number>`, so that Feresa can see that its checks have passed.";
const NOT_STRAIGHT: &str = "Feresa stopped this: in this session work reaches the main branch only through a pull request. Push this session's own branch, open a pull request, and merge it once its checks have passed.";
const ALONE: &str = "Feresa stopped this: a push starts new checks, so merge in a command of its own, once they have passed.";
const NOT_OWN: &str = "Feresa stopped this: this session may merge only the pull request of its own branch, in this repository.";
const NONE_YET: &str =
    "Feresa stopped this: this session's branch has no pull request that GitHub knows of.";
const BY_MERGE: &str = "Feresa stopped this: merge with --merge. After a squash or a rebase git cannot tell that this session's work is in the main branch, so the session would never be safe to remove.";

/// What the command would merge, for a session that may only do so with passed checks.
#[derive(Default)]
pub(super) struct Merges {
    /// The branch work is merged into; `None` for a session the owner works with.
    base: Option<String>,
    asked: RefCell<Vec<Asked>>,
    pushes: Cell<bool>,
}

/// A pull request a command would merge.
#[derive(Debug, Default, PartialEq)]
struct Asked {
    /// As the command names it; `None` for the branch's own.
    named: Option<String>,
    repo: Option<String>,
}

impl Merges {
    pub fn into(base: Option<String>) -> Merges {
        Merges {
            base,
            ..Merges::default()
        }
    }
}

/// `gh pr merge`'s options that take a value.
const VALUED: [&str; 9] = [
    "-A",
    "--author-email",
    "-b",
    "--body",
    "-F",
    "--body-file",
    "--match-head-commit",
    "-t",
    "--subject",
];

impl Reader<'_> {
    pub(super) fn merges(&self, words: &[Word]) -> Option<String> {
        let merges = &self.protected.merges;
        merges.base.as_ref()?;
        let texts = self.values(words, &[]);
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let mut plain = Vec::new();
        let mut repo = None;
        let mut rest = texts.iter();
        while let Some(word) = rest.next() {
            if ["-R", "--repo"].contains(word) {
                repo = rest.next().copied();
            } else if let Some(name) = word.strip_prefix("--repo=") {
                repo = Some(name);
            } else if let Some(name) = word.strip_prefix("-R") {
                repo = Some(name.trim_start_matches('='));
            } else if VALUED.contains(word) {
                rest.next();
            } else if !word.starts_with('-') {
                plain.push(*word);
            }
        }
        match plain.as_slice() {
            ["pr", "merge", named @ ..] => {
                let otherwise = ["-s", "--squash", "-r", "--rebase"];
                if texts.iter().any(|word| otherwise.contains(word)) {
                    return Some(BY_MERGE.into());
                }
                let one = Asked {
                    named: named.first().map(|name| (*name).to_owned()),
                    repo: repo.or(self.repo_there()).map(str::to_owned),
                };
                let mut asked = merges.asked.borrow_mut();
                if !asked.contains(&one) {
                    asked.push(one);
                }
                None
            }
            ["api", ..] => texts
                .iter()
                .any(|word| {
                    let path = word.split('?').next().unwrap_or_default();
                    (path.contains("pulls/") && path.ends_with("/merge"))
                        || path.trim_end_matches('/').ends_with("/merges")
                        || word.contains("mergePullRequest")
                        || word.contains("enablePullRequestAutoMerge")
                })
                .then(|| NOT_BY_API.into()),
            _ => None,
        }
    }

    /// `names` are the push's remote and what it pushes.
    pub(super) fn pushes(&self, names: &[String], all: bool, own_folder: bool) -> Option<String> {
        let merges = &self.protected.merges;
        let base = merges.base.as_deref()?;
        merges.pushes.set(true);
        let to_base = names.iter().skip(1).any(|name| {
            let name = name.trim_start_matches('+');
            let to = name.rsplit(':').next().unwrap_or_default();
            to.trim_start_matches("refs/heads/") == base
        });
        // Outside its own folder that is another branch, most likely the main one.
        let head = names
            .iter()
            .skip(1)
            .any(|name| ["HEAD", "@"].contains(&name.trim_start_matches('+')));
        let whatever_is_there = (names.len() < 2 || head) && !own_folder;
        (to_base || all || whatever_is_there).then(|| NOT_STRAIGHT.into())
    }
}

/// Whether `asked` is `pull`, as `gh` would read it.
fn is_own(asked: &Asked, pull: &GithubLink) -> bool {
    let url = |url: &str| {
        let url = url.to_lowercase();
        let url = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
        url.split(['?', '#']).next().unwrap_or_default().to_owned()
    };
    let own = url(&pull.url);
    let same_repo = asked.repo.as_ref().is_none_or(|repo| {
        let repo = url(repo);
        let repo = repo.strip_prefix("github.com/").unwrap_or(&repo);
        own.starts_with(&format!("github.com/{repo}/pull/"))
    });
    let same_pull = asked.named.as_ref().is_none_or(|named| {
        if named.contains("://") {
            let named = url(named);
            named == own || named.starts_with(&format!("{own}/"))
        } else {
            let number = named.trim_start_matches('#').parse();
            number == Ok(pull.number) || pull.head.as_ref() == Some(named)
        }
    });
    same_repo && same_pull
}

/// Why what `merges` holds must wait.
pub(super) async fn held(core: &Core, id: &SessionId, merges: Merges) -> Option<String> {
    let asked = merges.asked.into_inner();
    if asked.is_empty() {
        return None;
    }
    if merges.pushes.get() {
        return Some(ALONE.into());
    }
    let session = match core.session(id).await {
        Ok(session) => session,
        Err(err) => return Some(err.message),
    };
    let pull = match github::session_pull_now(core, &session).await {
        Ok(Some(pull)) => pull,
        Ok(None) => return Some(NONE_YET.into()),
        Err(err) => return Some(format!("{NONE_YET} {}", err.message)),
    };
    if !asked.iter().all(|asked| is_own(asked, &pull)) {
        return Some(NOT_OWN.into());
    }
    not_passed(core, &session, pull.number).await
}

async fn not_passed(core: &Core, session: &Session, number: u32) -> Option<String> {
    let params = GithubItemParams {
        project_id: session.project_id.clone(),
        number,
        cached: None,
    };
    let checks = match github::pull_checks(core, &params).await {
        Ok(checks) => checks,
        Err(err) => {
            return Some(format!(
                "Feresa stopped this: it could not see whether the checks of #{number} have passed. {} Try again.",
                err.message
            ));
        }
    };
    if let Some(why) = waits_for(number, &checks) {
        return Some(why);
    }
    if !checks.checks.is_empty() || !has_workflows(Path::new(&session.workdir)) {
        return None;
    }
    let pull = github::summary(core, &session.project_id, GithubKind::Pull, number).await;
    let settled = pull.is_ok_and(|pull| now_ms() - pull.updated_ms >= CHECKS_APPEAR_MS);
    (!settled).then(|| {
        format!(
            "Feresa stopped this: no check of #{number} has started yet. Wait for them. If this change has none, merge again two minutes after the last push."
        )
    })
}

fn waits_for(number: u32, checks: &GithubPullChecks) -> Option<String> {
    let named = |state: CheckState| {
        let names = checks.checks.iter().filter(|check| check.state == state);
        let names: Vec<_> = names.map(|check| check.name.as_str()).collect();
        names.join(", ")
    };
    let summary = checks.summary.as_ref();
    let failed = named(CheckState::Failure);
    if !failed.is_empty() || summary.is_some_and(|all| all.failed > 0) {
        return Some(format!(
            "Feresa stopped this: checks of #{number} failed ({failed}). Fix the cause, push, and merge once all have passed."
        ));
    }
    let pending = named(CheckState::Pending);
    if !pending.is_empty() || summary.is_some_and(|all| all.pending > 0) {
        return Some(format!(
            "Feresa stopped this: checks of #{number} still run ({pending}). Wait for them, then merge in a command of its own."
        ));
    }
    None
}

fn has_workflows(folder: &Path) -> bool {
    std::fs::read_dir(folder.join(".github/workflows"))
        .is_ok_and(|mut files| files.next().is_some())
}

#[cfg(test)]
mod tests {
    use super::super::{Protected, judge};
    use super::*;
    use crate::commands::Shell;

    fn read(command: &str) -> (Option<String>, Merges) {
        let protected = Protected {
            own: vec!["q:/w/issue-5".into()],
            merges: Merges::into(Some("main".into())),
            ..Protected::default()
        };
        let refused = judge(command, Shell::Bash, r"Q:\w\issue-5", &protected);
        (refused, protected.merges)
    }

    #[test]
    fn work_reaches_the_main_branch_only_through_a_pull_request() {
        for command in [
            "git push origin main",
            "git push origin HEAD:main",
            "git push origin +issue-5:refs/heads/main",
            "cd /q/app && git merge issue-5 && git push",
            "git -C /q/app push",
            "git push --all origin",
            "git -C /q/app push origin HEAD",
            "gh pr merge 7 --squash",
            "gh api -X PUT repos/{owner}/{repo}/pulls/7/merge",
            "gh api repos/o/r/merges -f base=main -f head=issue-5",
            "gh api graphql -f query='mutation { mergePullRequest(input: {}) { clientMutationId } }'",
        ] {
            assert!(read(command).0.is_some(), "{command}");
        }
        for command in [
            "git push",
            "git push -u origin issue-5",
            "git push -u origin HEAD",
            "git push origin main-menu",
            "git fetch origin main",
            "gh api repos/o/r/pulls/7",
        ] {
            assert_eq!(read(command).0, None, "{command}");
        }
    }

    #[test]
    fn the_pull_request_a_command_merges_is_named() {
        for (command, asked) in [
            (
                "gh pr merge 7 --merge --subject \"Merge: x\" --body y",
                (Some("7"), None),
            ),
            ("gh pr merge --subject 9 --merge '#7'", (Some("#7"), None)),
            ("gh pr merge --merge", (None, None)),
            ("bash -c 'gh pr merge -R o/r 7'", (Some("7"), Some("o/r"))),
            ("gh -R o/r pr merge 7", (Some("7"), Some("o/r"))),
            ("gh --repo=o/r pr merge 7", (Some("7"), Some("o/r"))),
        ] {
            let (refused, merges) = read(command);
            assert_eq!(refused, None);
            let (named, repo) = asked;
            let asked = [Asked {
                named: named.map(str::to_owned),
                repo: repo.map(str::to_owned),
            }];
            assert_eq!(merges.asked.into_inner(), asked, "{command}");
        }
        let (_, merges) = read("gh pr view 7; gh pr checks 7");
        assert!(merges.asked.into_inner().is_empty());
    }

    #[test]
    fn only_the_sessions_own_pull_request_is_its_to_merge() {
        let own = GithubLink {
            kind: GithubKind::Pull,
            number: 7,
            title: "Fix".into(),
            url: "https://github.com/o/r/pull/7".into(),
            state: None,
            head: Some("issue-5".into()),
        };
        let asked = |named: Option<&str>, repo: Option<&str>| Asked {
            named: named.map(str::to_owned),
            repo: repo.map(str::to_owned),
        };
        for (named, repo) in [
            (None, None),
            (Some("7"), None),
            (Some("#7"), Some("O/r")),
            (Some("issue-5"), None),
            (Some("https://github.com/o/r/pull/7/files"), None),
            (Some("7"), Some("https://github.com/o/r")),
        ] {
            assert!(is_own(&asked(named, repo), &own), "{named:?} {repo:?}");
        }
        for (named, repo) in [
            (Some("99"), None),
            (Some("7"), Some("x/r")),
            (None, Some("x/r")),
            (Some("someone:issue-5"), None),
            (Some("https://github.com/x/r/pull/7"), None),
            (Some("https://github.com/o/r/pull/77"), None),
        ] {
            assert!(!is_own(&asked(named, repo), &own), "{named:?} {repo:?}");
        }
    }
}
