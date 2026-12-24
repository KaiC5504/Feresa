//! A session Claude works in by itself merges only through a pull request whose checks have
//! passed.

use std::cell::{Cell, RefCell};
use std::path::Path;

use feresa_protocol::{
    CheckState, GithubItemParams, GithubKind, GithubPullChecks, Session, SessionId,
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
const WHICH: &str = "Feresa stopped this: it cannot tell which pull request this merges. Use `gh pr merge <number>`.";

/// What the command would merge, for a session that may only do so with passed checks.
#[derive(Default)]
pub(super) struct Merges {
    /// The branch work is merged into; `None` for a session the owner works with.
    base: Option<String>,
    /// The pull requests named, `None` for the branch's own.
    asked: RefCell<Vec<Option<String>>>,
    pushes: Cell<bool>,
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
const VALUED: [&str; 11] = [
    "-A",
    "--author-email",
    "-b",
    "--body",
    "-F",
    "--body-file",
    "--match-head-commit",
    "-t",
    "--subject",
    "-R",
    "--repo",
];

impl Reader<'_> {
    pub(super) fn merges(&self, words: &[Word]) -> Option<String> {
        let merges = &self.protected.merges;
        merges.base.as_ref()?;
        let texts = self.values(words, &[]);
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        match texts.as_slice() {
            ["pr", rest @ ..] => {
                let mut plain = Vec::new();
                let mut rest = rest.iter();
                while let Some(word) = rest.next() {
                    if VALUED.contains(word) {
                        rest.next();
                    } else if !word.starts_with('-') {
                        plain.push(*word);
                    }
                }
                if let ["merge", named @ ..] = plain.as_slice() {
                    let named = named.first().map(|name| (*name).to_owned());
                    merges.asked.borrow_mut().push(named);
                }
                None
            }
            ["api", rest @ ..] => rest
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
        let whatever_is_there = names.len() < 2 && !own_folder;
        (to_base || all || whatever_is_there).then(|| NOT_STRAIGHT.into())
    }
}

fn number_of(named: &str) -> Option<u32> {
    let named = match named.split_once("/pull/") {
        Some((_, rest)) => rest.split('/').next()?,
        None => named.trim_start_matches('#'),
    };
    named.parse().ok()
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
    for named in asked {
        let number = match &named {
            Some(named) => number_of(named),
            None => match github::session_pull_now(core, &session).await {
                Ok(pull) => pull.map(|pull| pull.number),
                Err(err) => return Some(format!("{WHICH} {}", err.message)),
            },
        };
        let Some(number) = number else {
            return Some(WHICH.into());
        };
        if let Some(why) = not_passed(core, &session, number).await {
            return Some(why);
        }
    }
    None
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
                Some("7"),
            ),
            ("gh pr merge --subject 9 --merge '#7'", Some("#7")),
            ("gh pr merge --squash", None),
            ("bash -c 'gh pr merge -R o/r 7'", Some("7")),
        ] {
            let (refused, merges) = read(command);
            assert_eq!(refused, None);
            let asked = [asked.map(str::to_owned)];
            assert_eq!(merges.asked.into_inner(), asked, "{command}");
        }
        let (_, merges) = read("gh pr view 7; gh pr checks 7");
        assert!(merges.asked.into_inner().is_empty());
        assert_eq!(number_of("https://github.com/o/r/pull/7/files"), Some(7));
        assert_eq!(number_of("#7"), Some(7));
        assert_eq!(number_of("issue-7"), None);
    }
}
