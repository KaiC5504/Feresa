//! Refuses a chat's command that would delete what is not its session's, do what Feresa has a
//! tool for, or do on the Mac what the owner never allows. It reads the command's text, so a deletion inside a script goes unseen; what Feresa itself
//! removes is checked in `made::remove`.

mod app;
mod by_name;
mod code;
mod instead;
mod merge;
mod on_mac;
mod reader;
mod runners;
mod saved;
mod scripts;
mod servers;
mod strangers;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::anyhow;
use feresa_agents::driver::HookAsk;
use feresa_protocol::SessionId;
use tokio::time::Instant;

use crate::Core;
use crate::commands::{Shell, split};
use crate::made::{CLAUDES_OWN, Kind, list, present};
use crate::outside::{self, Prints};
use crate::store::{
    made as store, outside as read_outside, projects, refused, sessions, work_through,
};
use crate::worktrees::path_key;
pub(crate) use code::{By, Code, Named, Runs, Taken, github_repo, pull_ref, repo_at};
use instead::Instead;
use merge::Merges;
pub(crate) use reader::Added;
use reader::Reader;
use saved::Saved;
pub(crate) use saved::{Files, Wrote};
pub(crate) use servers::commands_in;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The project's own folder, for a session in a worktree.
    Project,
    /// A project's folder, in which this session may delete.
    AProject,
    Session,
    /// A worktree nobody is known to have made.
    Unknown,
    /// This session's, which its Claude works in.
    StillUsed,
    /// Claude Code's own files in this session's temp folder.
    ClaudesOwn,
}

struct Folder {
    path: PathBuf,
    parts: Vec<String>,
    whose: Whose,
}

impl Folder {
    fn new(path: &Path, whose: Whose) -> Folder {
        Folder {
            path: path.to_path_buf(),
            parts: parts(&path_key(path)),
            whose,
        }
    }

    /// `moves` is for a command that wants it elsewhere or by another name, and not gone.
    fn refusal(&self, moves: bool) -> String {
        let path = self.path.display();
        let why = match self.whose {
            Whose::Project => format!("{path} belongs to the project"),
            Whose::AProject => format!("{path} is a project's folder"),
            Whose::Session => format!("{path} belongs to another session"),
            Whose::Unknown => {
                format!("{path} is a worktree this session is not known to have made")
            }
            Whose::StillUsed => format!("this session still uses {path}"),
            Whose::ClaudesOwn if moves => format!("this session still uses {path}"),
            Whose::ClaudesOwn => {
                return format!(
                    "Feresa stopped this: this session still uses {path}. Name the other folders beside it that are to go, such as `rm -rf \"$TEMP\"/.tmp*`. What is left there goes with finish_session."
                );
            }
        };
        if moves {
            return match self.whose {
                Whose::Project => format!(
                    "Feresa stopped this: {why}. A move can only give a file in it another name in the folder it is in. It has to be there before this command runs, and nothing may have the new name yet or get it earlier in the command. Write both names out, one `mv` for each file, such as `mv shots/a.png shots/b.png`. What is in .git, and a folder with a worktree in it, keep their names. To have a file elsewhere, copy it."
                ),
                _ => left_there(&why),
            };
        }
        let refusal = refusal(&why);
        match self.whose {
            Whose::AProject | Whose::Unknown => format!(
                "{refusal} If the owner wants the folder gone, ask_to_delete shows them a card to delete it from."
            ),
            _ => refusal,
        }
    }
}

fn refusal(why: &str) -> String {
    format!(
        "Feresa stopped this: {why}. Remove only what this session made. finish_session cleans that up."
    )
}

/// As `refusal`, for what would be moved or renamed.
fn left_there(why: &str) -> String {
    format!(
        "Feresa stopped this: {why}. Leave its place and name as they are, and copy what you need from it. If it has to move, ask the owner to do it."
    )
}

fn parts(key: &str) -> Vec<String> {
    let parts = key.split('/').filter(|part| !part.is_empty());
    parts.map(str::to_owned).collect()
}

#[derive(Default)]
struct Protected {
    folders: Vec<Folder>,
    /// The session's own folders, as `path_key` spells them.
    own: Vec<String>,
    /// Branches of others.
    branches: Vec<String>,
    /// What `$TEMP` is for the session's commands.
    temp: Option<PathBuf>,
    /// What `$TMP` is for them, and `/tmp` in Git Bash: the usual folder, which holds the
    /// sessions' own ones.
    tmp: PathBuf,
    /// The folders the command would have deleted whole, each by its name.
    wanted: RefCell<Vec<PathBuf>>,
    /// The old and the new path of what the commands so far rename.
    renamed: RefCell<Vec<(Vec<String>, Vec<String>)>>,
    /// The paths they name, which can be there once they have run.
    named: RefCell<Vec<Vec<String>>>,
    instead: Instead,
    merges: Merges,
    /// What the command prints that people wrote on GitHub.
    prints: RefCell<Vec<Prints>>,
    /// Feresa cannot ask GitHub CLI the same.
    changes_gh: bool,
    /// The scripts it runs are looked into for what they print, and those they start in turn, as
    /// many of them in one another.
    scripts_within: usize,
    /// How many were looked into.
    scripts_read: Cell<usize>,
    /// The files that hold what strangers wrote.
    saved: Vec<Saved>,
    files: RefCell<Files>,
    /// The scripts it runs, each with its text.
    scripts: RefCell<Vec<(String, String)>>,
    /// The repositories of folders of other projects, by the folder without a slash before it.
    others: HashMap<String, String>,
    code: Code,
}

impl Protected {
    fn own(&self) -> impl Iterator<Item = Vec<String>> {
        self.own.iter().map(|own| parts(own))
    }

    /// Nothing but what the variables for temporary files are.
    fn nothing(temp: Option<PathBuf>) -> Protected {
        Protected {
            temp,
            tmp: std::env::temp_dir(),
            ..Protected::default()
        }
    }

    async fn read(core: &Core, id: &SessionId) -> anyhow::Result<Protected> {
        let session = core.session(id).await.map_err(|err| anyhow!(err.message))?;
        let own = id.clone();
        let (sessions, projects, made, by_itself, saved) = core
            .store
            .call(move |db| {
                Ok((
                    sessions::list(db, None)?,
                    projects::list(db)?,
                    store::of_others(db, &own)?,
                    work_through::is_by_itself(db, &own)?,
                    read_outside::files_held(db)?,
                ))
            })
            .await?;
        let workdir = PathBuf::from(&session.workdir);
        let listed = list(&workdir).await.unwrap_or_default();
        let rows = present(core, id).await?;
        let temp = rows.iter().find(|row| row.kind == Kind::Temp);
        let temp = temp.map(|row| row.path.clone());

        let mut own: Vec<String> = rows.iter().map(|row| path_key(&row.path)).collect();
        own.push(path_key(&workdir));
        // Git's own files for them, such as a lock that was left behind.
        let entries = listed.iter().filter(|worktree| own.contains(&worktree.key));
        let entries: Vec<String> = entries.map(|one| path_key(&one.entry)).collect();

        let its = projects.iter().find(|it| it.id == session.project_id);
        let repo = its.and_then(|project| project.github.as_ref());
        let instead = Instead {
            browser: core.browser.has_window(),
            repo: repo.map(|repo| format!("{}/{}", repo.owner, repo.repo)),
        };

        let base = session.worktree.as_ref().map(|worktree| &worktree.base);
        let base = base.map(|base| base.trim_start_matches("origin/").to_owned());
        let merges = Merges::into(base.filter(|_| by_itself));

        let mut folders = Vec::new();
        for project in &projects {
            let path = Path::new(&project.path);
            let is_its = project.id == session.project_id;
            let whose = match is_its && path_key(path) != path_key(&workdir) {
                true => Whose::Project,
                false => Whose::AProject,
            };
            folders.push(Folder::new(path, whose));
        }
        let theirs = sessions
            .iter()
            .filter(|other| other.worktree.is_some())
            .map(|other| PathBuf::from(&other.workdir))
            .chain(made)
            .filter(|path| !own.contains(&path_key(path)));
        folders.extend(theirs.map(|path| Folder::new(&path, Whose::Session)));
        let mut branches: Vec<String> = sessions
            .iter()
            .filter(|other| other.id != *id && other.project_id == session.project_id)
            .filter_map(|other| other.worktree.as_ref())
            .map(|worktree| worktree.branch.clone())
            .collect();
        for worktree in &listed {
            let mut its = own.iter().map(|own| parts(own));
            if its.any(|own| parts(&worktree.key).starts_with(&own)) {
                continue;
            }
            branches.extend(worktree.branch.clone());
            folders.push(Folder::new(&worktree.path, Whose::Unknown));
        }
        if session.worktree.is_some() || its.is_some_and(|project| project.chats) {
            folders.push(Folder::new(&workdir, Whose::StillUsed));
        }
        if let Some(temp) = &temp {
            folders.push(Folder::new(&temp.join(CLAUDES_OWN), Whose::ClaudesOwn));
        }
        own.extend(entries);
        let saved = saved
            .into_iter()
            .map(|(path, what)| Saved::new(&path, what));
        Ok(Protected {
            saved: saved.collect(),
            folders,
            own,
            branches,
            instead,
            merges,
            ..Protected::nothing(temp)
        })
    }
}

/// A script in a script in a script is read this deep.
const SCRIPTS_WITHIN: usize = 4;

/// Why the session's chat must not run the commands of one call, which are all judged by what is
/// protected now. The folders they would have deleted are kept, so that finishing the session can
/// name those still there.
pub(crate) async fn refuses(core: &Core, id: &SessionId, asks: &[HookAsk]) -> Option<String> {
    let commands: Vec<Asked> = asks.iter().filter_map(Asked::of).collect();
    let first = asks.first().filter(|_| !commands.is_empty())?;
    let until = Instant::now() + outside::LOOK_UP;
    let judged = async {
        let mut protected = Protected {
            scripts_within: SCRIPTS_WITHIN,
            changes_gh: commands.iter().any(|it| strangers::changes_gh(&it.command)),
            ..Protected::read(core, id).await?
        };
        // A clone can make the folder another repository's before it is asked about.
        let clones = commands.iter().any(|it| it.command.contains("clone"));
        if let Some(own) = protected.instead.repo.clone().filter(|_| !clones) {
            let folders = folders_of_gh(&commands, &protected);
            protected.others = strangers::repos_elsewhere(&own, folders).await;
        }
        let judged = tokio::task::spawn_blocking(move || {
            let mut codes = Vec::new();
            let mut refusal = None;
            for one in commands {
                refusal = judge(&one.command, one.shell, &one.cwd, &protected);
                if refusal.is_some() {
                    break;
                }
                codes.push((std::mem::take(&mut protected.code), one.ask));
            }
            (refusal, protected, codes)
        });
        anyhow::Ok(judged.await?)
    };
    let (refusal, protected, codes) = match judged.await {
        Ok(judged) => judged,
        Err(err) => {
            tracing::error!(session = %id.0, "judging a command failed: {err:#}");
            return Some(
                "Feresa could not tell what this command deletes, so it did not run. Try again."
                    .into(),
            );
        }
    };
    if refusal.is_some() {
        let wanted = protected.wanted.into_inner();
        if !wanted.is_empty() {
            keep(core, id, wanted).await;
        }
        return refusal;
    }
    let (prints, merges) = (protected.prints.into_inner(), protected.merges);
    let files = protected.files.into_inner();
    let prints_code = codes.iter().any(|(code, _)| {
        let taken = code.taken.borrow();
        taken.iter().any(|it| !it.here)
    });
    let repo = protected.instead.repo;
    let takes = async {
        for (code, ask) in codes {
            let refusal = outside::takes(core, id, repo.as_deref(), code, &ask, until).await?;
            if refusal.is_some() {
                return Ok(refusal);
            }
        }
        anyhow::Ok(None)
    };
    // Side by side, as Claude Code does not wait long.
    let prints = outside::prints(core, id, prints, files, prints_code, first, until);
    let (printed, taken) = tokio::join!(prints, takes);
    match printed.and(taken) {
        Ok(None) => merge::held(core, id, merges).await,
        Ok(refusal) => refusal,
        Err(err) => {
            tracing::error!(session = %id.0, "whose code a command brings is not kept: {err:#}");
            Some(NOT_KEPT.into())
        }
    }
}

/// The scripts on this PC that the commands run, with those they start in turn: each one's name and
/// its text as it is now.
pub(crate) async fn scripts_run(
    core: &Core,
    id: &SessionId,
    asks: &[HookAsk],
) -> Vec<(String, String)> {
    let commands: Vec<Asked> = asks.iter().filter_map(Asked::of).collect();
    let found = async {
        let protected = Protected {
            scripts_within: SCRIPTS_WITHIN,
            ..Protected::read(core, id).await?
        };
        let read = tokio::task::spawn_blocking(move || {
            for one in commands {
                // A refusal ends the reading, but this command is past that.
                judge(&one.command, one.shell, &one.cwd, &protected);
            }
            protected.scripts.into_inner()
        });
        anyhow::Ok(read.await?)
    };
    found.await.unwrap_or_else(|err| {
        tracing::error!(session = %id.0, "which scripts a command runs is not known: {err:#}");
        Vec::new()
    })
}

/// One command a call runs.
struct Asked {
    ask: HookAsk,
    command: String,
    shell: Shell,
    cwd: String,
}

impl Asked {
    fn of(ask: &HookAsk) -> Option<Asked> {
        Some(Asked {
            command: ask.input.get("command")?.as_str()?.to_owned(),
            shell: Shell::of(&ask.tool),
            cwd: ask.cwd.to_string_lossy().into_owned(),
            ask: ask.clone(),
        })
    }
}

/// The folders in which the commands may start GitHub CLI, but for the session's own.
fn folders_of_gh(commands: &[Asked], protected: &Protected) -> Vec<String> {
    let mut folders = Vec::new();
    for one in commands.iter().filter(|one| one.command.contains("gh")) {
        let temp = protected.temp.clone().unwrap_or_else(std::env::temp_dir);
        folders.extend(folders_run_in(&one.command, one.shell, &one.cwd, temp));
    }
    folders.sort();
    folders.dedup();
    folders.retain(|folder| !protected.own.contains(folder));
    folders
}

const NOT_KEPT: &str =
    "Feresa could not keep whose code this command brings, so it did not run. Try again.";

/// Whether the command could run what is in the session's folders.
pub(crate) fn runs(command: &str, shell: Shell) -> Runs {
    let protected = Protected::nothing(None);
    judge(command, shell, "", &protected);
    protected.code.runs.get()
}

async fn keep(core: &Core, id: &SessionId, wanted: Vec<PathBuf>) {
    let own = id.clone();
    let kept = core.store.call(move |db| {
        for folder in &wanted {
            refused::add(db, &own, folder)?;
        }
        Ok(())
    });
    if let Err(err) = kept.await {
        tracing::error!(session = %id.0, "keeping what a command would delete failed: {err:#}");
    }
}

/// The worktrees a command adds, one whose name the text does not tell without any.
pub(crate) fn worktrees_added(
    command: &str,
    shell: Shell,
    cwd: &str,
    temp: Option<PathBuf>,
) -> Vec<Added> {
    if !command.contains("worktree") {
        return Vec::new();
    }
    Reader::new(shell, cwd, &Protected::nothing(temp)).adds(&split(command, shell))
}

/// The folders the command's parts run in, in order, as `path_key` spells them and as far as the
/// text tells.
pub(crate) fn folders_run_in(command: &str, shell: Shell, cwd: &str, temp: PathBuf) -> Vec<String> {
    Reader::new(shell, cwd, &Protected::nothing(Some(temp))).folders(&split(command, shell))
}

/// Why the command must not run, for Claude to read.
fn judge(command: &str, shell: Shell, cwd: &str, protected: &Protected) -> Option<String> {
    Reader::new(shell, cwd, protected).read(&split(command, shell))
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: &str = r"Q:\Repos\.feresa-worktrees\app";

    fn folder(path: &str, whose: Whose) -> Folder {
        Folder::new(Path::new(path), whose)
    }

    /// A session in the worktree `issue-47`, which made `issue-47-core`.
    fn in_a_worktree() -> Protected {
        Protected {
            folders: vec![
                folder(&format!(r"{W}\issue-47"), Whose::StillUsed),
                folder(r"Q:\temps\aaa\claude", Whose::ClaudesOwn),
                folder(r"Q:\Repos\app", Whose::Project),
                folder(r"Q:\Repos\other", Whose::AProject),
                folder(&format!(r"{W}\issue-8"), Whose::Session),
                folder(r"Q:\temps\bbb", Whose::Session),
                folder(r"Q:\Repos\owners", Whose::Unknown),
            ],
            own: vec![
                path_key(Path::new(&format!(r"{W}\issue-47"))),
                path_key(Path::new(&format!(r"{W}\issue-47-core"))),
                path_key(Path::new(r"Q:\Repos\app\.worktrees\mine")),
                path_key(Path::new(r"Q:\Repos\app\.git\worktrees\issue-47")),
                path_key(Path::new(r"Q:\temps\aaa")),
            ],
            branches: vec!["issue-8".into(), "feat/x".into()],
            temp: Some(r"Q:\temps\aaa".into()),
            tmp: r"Q:\".into(),
            ..Protected::default()
        }
    }

    fn slashed(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }

    fn judged(command: &str, shell: Shell, protected: &Protected) -> Option<String> {
        judge(command, shell, &format!(r"{W}\issue-47"), protected)
    }

    #[test]
    fn a_command_that_deletes_what_is_not_the_sessions_is_refused() {
        let protected = in_a_worktree();
        for command in [
            "rm -rf ../issue-8",
            "rm -rf ../ISSUE-8/target",
            "rm -rf /q/Repos/.feresa-worktrees/app/issue-8",
            "rm -rf 'Q:\\Repos\\.feresa-worktrees\\app\\issue-8'",
            "cd .. && rm -rf issue-8",
            "cd ../issue-8; ls; rm -rf target",
            "while ((k++ < 1)) do rm -rf ../issue-8; done",
            "if ((1)) then rm -rf ../issue-8; fi",
            "ls && (cd ../issue-8 && rm a.txt)",
            "git worktree remove ../issue-8",
            "git worktree remove --force ../owners || git worktree remove ../../../owners",
            "git branch -D issue-8",
            "git branch -d mine issue-8",
            "git branch -M issue-8 other",
            "git branch --merged | xargs git branch -d",
            "git branch -D $(git branch --list 'issue-*')",
            "git push origin --delete issue-8",
            "git push origin :refs/heads/feat/x",
            "git update-ref -d refs/heads/issue-8",
            "git -C ../issue-8 clean -fdx",
            "cd ../issue-8 && git clean -fd",
            "git -C ../issue-8 reset --hard",
            "git -C /q/Repos/app checkout -- .",
            "git -C ../issue-8 restore src",
            "git -C ../issue-8 stash",
            "cd ../issue-8 && git stash -u",
            "git -C ../issue-8 stash push -m x",
            "git stash clear",
            "rm -rf ..",
            "rm -rf ../*",
            "rm -rf ../issue-*",
            "rm -rf ../{issue-8,issue-9}",
            "rm -rf .",
            "rm -rf /",
            "rm -rf /*",
            "rm -rf /q",
            "rm -rf \"$TEMP\"",
            "rm -rf $TEMP/*",
            "rm -rf \"$TEMP/../bbb\"",
            "rm -rf /tmp",
            "rm -rf /tmp/*",
            "cd /tmp && rm -rf *",
            "rm -rf /tmp/temps",
            "rm -rf /tmp/temps/*",
            "rm -rf /tmp/temps/bbb/x",
            "cd /tmp/temps && rm -rf bbb",
            "rm -rf \"$TMP\"/*",
            "rm -rf \"$TMP/temps\"",
            "rm -rf /q/temps/*",
            "rm -f ../../../app/README.md",
            "rm -rf /q/Repos/app/.git/worktrees/issue-8",
            "rm -rf /q/Repos/other",
            "W=../issue-8; rm -rf \"$W\"",
            "export W=..; rm -rf ${W}/issue-8",
            "for d in issue-7 issue-8; do rm -rf \"../$d\"; done",
            "for d in ../issue-*; do rm -rf \"$d\"; done",
            "ls .. | while read d; do rm -rf \"../$d\"; done",
            "ls -d ../issue-* | xargs rm -rf",
            "git worktree list | awk '{print $1}' | xargs -n1 rm -rf",
            "find .. -name target -exec rm -rf {} +",
            "find ../.. -maxdepth 3 -name '*.log' -delete",
            "rm -rf \"$UNKNOWN/issue-8\"",
            "cd \"$UNKNOWN\" && rm -rf issue-8",
            "rm -rf \"$(git rev-parse --show-toplevel)/../issue-8\"",
            "rm -rf \"$(pwd)/../issue-8\" && ls",
            "bash -c 'rm -rf ../issue-8'",
            "sudo -n env A=1 rm -rf ../issue-8",
            "timeout 60 rm -rf ../issue-8",
            "powershell -NoProfile -Command \"Remove-Item -Recurse ..\\issue-8\"",
            "cmd //c \"rd /s /q ..\\issue-8\"",
            "if true; then rm -rf ../issue-8; fi",
            "{ rm -rf ../issue-8; }",
            "bash <<EOF\nrm -rf ../issue-8\nEOF",
            "mv ../issue-8 ../old",
            "mv ../issue-8/a.txt .",
            "mv -t../out ../issue-8/a.txt",
            "mv -t ../x a.txt ../issue-8/a.txt",
            "robocopy empty ..\\\\issue-8 //MIR",
            "x=$(rm -rf ../issue-8)",
            "for w in $(git worktree list --porcelain | awk '/^worktree /{print $2}' | grep i); do git worktree remove -f -f \"$w\"; done",
            "p=$(git worktree list --porcelain | grep x | cut -d' ' -f2); git worktree remove \"$p\"",
            "git worktree list | awk '{print $1}' | while read -r w; do git worktree remove \"$w\"; done",
            "while read -r w _; do rm -rf \"$w\"; done < <(git worktree list)",
            "rm -rf $(ls -d ../issue-*)",
            "for d in $(ls ..); do rm -rf \"../$d\"; done",
            "git worktree remove issue-8",
            "git worktree remove --force app/issue-8",
            "cd /q && git worktree remove owners",
            "(cd a && ls); (cd b && rm -rf ../../issue-8)",
            "find .. -maxdepth 1 -name 'issue-*' -exec rm -rf {} +",
            "find .. -maxdepth 1 -regex '.*/issue-[0-9]+' -exec rm -rf {} +",
            r"cd $TEMP && find . -maxdepth 1 -regex '\./.*' -print0 | xargs -0 rm -rf --",
            r"cd $TEMP && find . -maxdepth 1 -regex '\./\(\.tmp\|claude\)' | xargs rm -rf",
            r"cd $TEMP && find . -maxdepth 1 -regex './x?claude' | xargs rm -rf",
            r"cd $TEMP && find . -maxdepth 1 -regex './x\?claude' | xargs rm -rf",
            r"cd $TEMP && find . -maxdepth 1 -regex '[./]+claude' | xargs rm -rf",
            r"cd $TEMP && find . -maxdepth 1 -regex '.*claude' | xargs rm -rf",
            "find /q/temps/aaa -maxdepth 1 -regex '.*/aaa' | xargs rm -rf",
            "find /q/temps/AAA/ -maxdepth 1 -name 'a*' -exec rm -rf {} +",
            "find /q/Repos/.feresa-worktrees/app -maxdepth 1 -regex '.*/app' -exec rm -rf {} +",
            r"cd $TEMP && find . -regex '\./\.tmp[A-Za-z0-9]+' | xargs rm -rf",
        ] {
            assert!(
                judged(command, Shell::Bash, &protected).is_some(),
                "{command}"
            );
        }
        for command in [
            r#"Remove-Item -Recurse "Q:\Repos\.feresa-worktrees\app\issue-8""#,
            r"Remove-Item -Path ..\issue-8 -Recurse -Force -ErrorAction SilentlyContinue",
            r"Remove-Item a, ..\issue-8 -Recurse",
            r"rd /s /q ..\issue-8",
            r"cmd /c rd /s /q ..\issue-8",
            r"cmd /c rd /s /q %TEMP%",
            r"Set-Location ..; Remove-Item issue-8",
            r"$w = '..\issue-8'; Remove-Item $w -Recurse",
            r"$w='..'; Remove-Item (Get-Date) ; Remove-Item $w\issue-8",
            r"Remove-Item $env:TEMP -Recurse",
            r"Remove-Item ${env:TEMP}\..\bbb",
            r"Get-ChildItem .. -Filter issue-* | Remove-Item -Recurse",
            r"gci ..\issue-8 | ? { $_.Name -like 'x' } | % { Remove-Item $_.FullName }",
            r"foreach ($d in '..\issue-7', '..\issue-8') { Remove-Item $d }",
            r"foreach ($d in Get-ChildItem ..) { Remove-Item $d.FullName -Recurse }",
            r"Move-Item ..\issue-8 -Destination ..\old",
            r"Rename-Item ..\issue-8 old",
            r"robocopy empty ..\issue-8 /MIR",
            r"Invoke-Expression 'rm ..\issue-8'",
            r"$out = git worktree remove --force ..\issue-8 2>&1",
            r"$null = Remove-Item ..\issue-8 -Recurse",
            r"$d = Join-Path .. 'issue-8'; Remove-Item $d",
            r"$d=Join-Path .. 'issue-8'; Remove-Item $d",
            r"$d = '..\issue' + '-8'; Remove-Item $d",
            r"Remove-Item (Join-Path .. 'issue-8') -Recurse",
            r#"Remove-Item -Recurse -Force (Get-ChildItem .. -Filter "issue-*").FullName"#,
            r"$dirs = @('..\issue-7','..\issue-8'); foreach ($d in $dirs) { Remove-Item $d }",
            r"foreach ($d in @('..\issue-7', '..\issue-8')) { Remove-Item $d }",
            r"foreach ($d in (Get-ChildItem ..)) { Remove-Item $d.FullName }",
            r"'..\issue-7', '..\issue-8' | Remove-Item -Recurse",
            r"$dirs = Get-ChildItem ..; $dirs | Remove-Item -Recurse",
            r"$dirs = Get-ChildItem ..; $dirs | % { Remove-Item $_.FullName }",
        ] {
            assert!(
                judged(command, Shell::PowerShell, &protected).is_some(),
                "{command}"
            );
        }
    }

    #[test]
    fn a_command_that_deletes_its_own_or_nothing_runs() {
        let protected = in_a_worktree();
        for command in [
            "rm -rf target",
            "rm -rf ./* && rm -f src/*.bak",
            "rm -rf ../issue-47-core",
            "git worktree remove --force ../issue-47-core",
            "rm -rf /q/Repos/app/.worktrees/mine",
            "rm -f /q/Repos/app/.git/worktrees/issue-47/index.lock",
            "git branch -D issue-47-core",
            "git branch",
            "git branch new issue-8",
            "git push origin issue-47",
            "git clean -fdx",
            "git checkout -- . && git reset --hard HEAD~1",
            "git -C ../issue-8 status",
            "git -C ../issue-8 clean -n",
            "git -C ../issue-8 stash list",
            "git stash -u && git stash pop",
            "git stash drop stash@{0}",
            "git -C /q/Repos/app merge --ff-only origin/main",
            "git -C /q/Repos/app restore --staged a",
            "echo \"rm -rf ../issue-8\"",
            "ls ../issue-8",
            "cat ../issue-8/a.txt",
            "cp ../issue-8/a.txt .",
            "grep -rn 'rm -rf' ../issue-8",
            "git commit -m \"rm -rf ../issue-8\"",
            "cat > a.md <<'EOF'\nrm -rf ../issue-8\nEOF",
            "rm -rf \"$TEMP/x\" \"$TEMP\"/claude/one/scratchpad",
            "rm -rf /tmp/x /tmp/x/* \"$TMP/x\"",
            "rm -rf /tmp/temps/aaa/x",
            "cd /tmp && rm -rf x",
            "rm -rf \"$UNKNOWN\"",
            "rm -rf \"$UNKNOWN/target\"",
            "find . -name '*.tmp' -delete",
            "find . -name '*.tmp' | xargs rm -f",
            "ls *.log | xargs rm",
            "(cd ../issue-8 && ls); rm -rf target",
            "cd ../issue-8 && ls && cd - && rm -rf target",
            "rm -rf /q/Repos/other/target",
            "rm -rf ../nobodys",
            "mv a.txt b.txt",
            "rm -rf node_modules # not ../issue-8",
            "rm x 2>../issue-8/log",
            "d=$(mktemp -d); rm -rf \"$d\"",
            "root=$(git rev-parse --show-toplevel); rm -rf \"$root/target\"",
            "rm -f $(ls -t *.log | tail -n +3)",
            "for d in $(ls target); do rm -rf \"target/$d\"; done",
            "(cd ../issue-8 && ls); (rm -rf target)",
            "git worktree remove issue-47-core",
            "find \"$TEMP\" -maxdepth 1 -name 'x-*' -exec rm -rf {} +",
            r"cd /q/temps/aaa && find . -maxdepth 1 -type d -regex '\./\.tmp[A-Za-z0-9]+' -print0 | xargs -0 rm -rf --",
            r"cd $TEMP && rm -rf .tmp* && ls -Ad .tmp* | xargs rm -rf",
        ] {
            assert_eq!(judged(command, Shell::Bash, &protected), None, "{command}");
        }
        for command in [
            r"Remove-Item -Recurse -Force target -ErrorAction SilentlyContinue",
            r"Remove-Item $env:TEMP\x -Recurse",
            r"Get-ChildItem ..\issue-8 | Select-Object Name",
            r"Get-ChildItem . -Recurse -Filter *.log | Remove-Item",
            r"Write-Output 'Remove-Item ..\issue-8'",
            r"rd /s /q target",
            r#"$base = Join-Path $env:TEMP "u2"; if (Test-Path $base) { Remove-Item -Recurse $base }"#,
            r"Remove-Item (Join-Path $PWD 'target') -Recurse",
            r"Remove-Item ($env:TEMP + '\x') -Recurse",
            r"$dirs = Get-ChildItem $env:TEMP -Filter .tmp*; foreach ($d in $dirs) { Remove-Item $d.FullName }",
            r"Get-ChildItem $env:TEMP -Filter x-* | Remove-Item -Recurse",
            r#"$n = (Get-Date).Ticks; Remove-Item "$env:TEMP\x$n""#,
        ] {
            assert_eq!(
                judged(command, Shell::PowerShell, &protected),
                None,
                "{command}"
            );
        }
    }

    /// A project's folder on the disk, for a session in a worktree, with files to rename.
    fn with_a_project() -> (feresa_testing::TempDir, Protected) {
        let dir = feresa_testing::tempdir().unwrap();
        let app = dir.path().join("app");
        for folder in [
            "app/shots/old",
            "app/.git",
            "app/.worktrees/mine",
            "app/.worktrees/theirs",
        ] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        for file in ["a.png", "b c.png", "taken.png", "old/a.png", "[id].tsx"] {
            std::fs::write(app.join("shots").join(file), file).unwrap();
        }
        std::fs::write(app.join(".git/config"), "").unwrap();
        std::fs::write(app.join(".worktrees/theirs/a"), "").unwrap();
        let protected = Protected {
            folders: vec![
                folder(&format!(r"{W}\issue-47"), Whose::StillUsed),
                Folder::new(&app, Whose::Project),
                Folder::new(&app.join(".worktrees/theirs"), Whose::Session),
            ],
            own: vec![
                path_key(Path::new(&format!(r"{W}\issue-47"))),
                path_key(&app.join(".worktrees/mine")),
            ],
            ..Protected::default()
        };
        (dir, protected)
    }

    #[test]
    fn a_session_in_a_worktree_may_rename_in_the_projects_folder() {
        let (dir, protected) = with_a_project();
        let app = slashed(&dir.path().join("app"));
        let judged = |command: &str, shell| {
            protected.renamed.take();
            protected.named.take();
            judged(&command.replace("APP", &app), shell, &protected)
        };
        for command in [
            "mv APP/shots/a.png APP/shots/one.png",
            "mv -n -- 'APP/shots/b c.png' \"APP/shots/two.png\"",
            "cd APP/shots && mv a.png one.png && mv 'b c.png' two.png",
            "cd APP && mv -v shots/a.png shots/one.png",
            "cd APP/shots && mv a.png one.png; mv one.png two.png",
            "cd APP/shots && mv a.png A.png",
            "P=APP/shots; mv \"$P/a.png\" \"$P/one.png\"",
            "mv APP/shots/old APP/shots/older",
            "mv 'APP/shots/[id].tsx' 'APP/shots/[slug].tsx'",
            "[ -e APP/shots/one.png ] || mv APP/shots/a.png APP/shots/one.png",
            "mkdir -p out && mv APP/shots/a.png APP/shots/one.png && ls APP/shots",
            "mv APP/.worktrees/mine APP/.worktrees/mine-2",
        ] {
            assert_eq!(judged(command, Shell::Bash), None, "{command}");
        }
        for command in [
            "Rename-Item APP/shots/a.png one.png",
            "Rename-Item -Path 'APP/shots/b c.png' -NewName two.png -ErrorAction Stop",
            "Rename-Item -LiteralPath APP/shots/a.png -NewName APP/shots/one.png",
            "ren APP/shots/a.png one.png",
            "Move-Item APP/shots/a.png APP/shots/one.png",
            "Move-Item -Destination APP/shots/one.png -Path APP/shots/a.png",
            "Set-Location APP/shots; Move-Item a.png one.png; mv 'b c.png' two.png",
            r"$p = 'APP\shots'; Move-Item $p\a.png $p\one.png",
            "cmd /c ren APP\\shots\\a.png one.png",
        ] {
            assert_eq!(judged(command, Shell::PowerShell), None, "{command}");
        }
    }

    #[test]
    fn a_move_in_the_projects_folder_that_can_lose_something_is_refused() {
        let (dir, protected) = with_a_project();
        let app = slashed(&dir.path().join("app"));
        let judged = |command: &str, shell| {
            protected.renamed.take();
            protected.named.take();
            judged(&command.replace("APP", &app), shell, &protected)
        };
        for command in [
            "mv APP/shots/a.png .",
            "mv APP/shots/a.png ../one.png",
            "mv APP/shots/a.png APP/one.png",
            "mv APP/shots/a.png APP/shots/old",
            "mv -t APP/shots APP/shots/a.png",
            "mv -t /q/x APP/shots/a.png",
            "mv --target-directory=/q/x APP/shots/a.png",
            "mv -t../out APP/shots/a.png",
            "mv -vt../x APP/shots/a.png APP/shots/nope.png",
            "mv --target=../x APP/shots/a.png APP/shots/nope.png",
            "mkdir -p APP/shots/new && mv APP/shots/a.png APP/shots/new",
            "mkdir -p APP/shots/new/er; mv APP/shots/a.png APP/shots/new/",
            "cd APP/shots && mkdir {new,newer} && mv a.png new",
            "bash -c 'mkdir APP/new' && mv APP/shots APP/new",
            "cp x APP/shots/one.png && mv APP/shots/a.png APP/shots/one.png",
            "echo x > APP/shots/one.png; mv APP/shots/a.png APP/shots/one.png",
            "P=APP/shots/old; mv \"${P%/*}/a.png\" \"${P%/*}/one.png\"",
            "mv APP/shots/a.png APP/shots/taken.png",
            "mv -n APP/shots/a.png APP/shots/TAKEN.png",
            "cd APP/shots && mv a.png one.png && mv 'b c.png' one.png",
            "cd APP/shots && mv old older; mv older/a.png older/b.png",
            "cd APP/shots && mv a.png 'b c.png' one.png",
            "mv APP APP-2",
            "cd APP && mv ../app ../app-2",
            "mv APP/.git APP/git",
            "mv APP/.git/config APP/.git/config-2",
            "mv APP/.worktrees APP/worktrees",
            "mv APP/.worktrees/theirs APP/.worktrees/x",
            "mv APP/.worktrees/theirs/a APP/.worktrees/theirs/b",
            "mv APP/shots/*.png APP/shots/one.png",
            "mv APP/shots/a.png \"APP/shots/$NEW\"",
            "mv APP/shots/a.png \"$UNKNOWN/one.png\"",
            "mv \"APP/shots/$(ls APP/shots | head -1)\" APP/shots/one.png",
            "N=a.png; mv APP/shots/a.png \"APP/shots/${N%.png}.jpg\"",
            "for n in 1 2; do mv APP/shots/a.png APP/shots/$n.png; done",
            "cd APP/shots && ls | xargs mv a.png",
            "cd APP/shots && cat names | xargs mv a.png one.png",
            "find APP/shots -name '*.png' -exec mv {} APP/shots/one.png \\;",
            "cd APP/shots && mv not-there.png one.png",
            "rm APP/shots/a.png",
        ] {
            assert!(judged(command, Shell::Bash).is_some(), "{command}");
        }
        for command in [
            "Rename-Item APP/shots/a.png taken.png",
            "Rename-Item APP app-2",
            "New-Item -ItemType Directory APP/shots/new; Move-Item APP/shots/a.png APP/shots/new",
            "cmd /c move APP\\shots\\a.png APP\\shots\\taken.png",
            "Rename-Item APP/shots/a.png $new",
            "Get-ChildItem APP/shots | Rename-Item -NewName { $_.Name -replace 'a', 'b' }",
            "Move-Item APP/shots/a.png .",
            "Move-Item APP/shots/a.png one.png",
            "Move-Item -Dest ../x APP/shots/a.png",
            "Move-Item -Force APP/shots/a.png APP/shots/taken.png",
            "Move-Item APP/shots/a.png, APP/shots/taken.png APP/shots/one.png",
            "Move-Item APP/shots/a.png",
            "robocopy APP/shots ../x /MOVE",
        ] {
            assert!(judged(command, Shell::PowerShell).is_some(), "{command}");
        }
    }

    #[test]
    fn a_session_in_the_projects_folder_may_delete_inside_it() {
        let protected = Protected {
            folders: vec![
                folder(r"Q:\Repos\app", Whose::AProject),
                folder(r"Q:\Repos\app\.worktrees\theirs", Whose::Session),
            ],
            own: vec![path_key(Path::new(r"Q:\Repos\app"))],
            ..Protected::default()
        };
        let judged = |command: &str| judge(command, Shell::Bash, r"Q:\Repos\app", &protected);
        for command in ["rm -rf target", "git clean -fdx", "git reset --hard"] {
            assert_eq!(judged(command), None, "{command}");
        }
        for command in [
            "rm -rf /q/Repos/app",
            "rm -rf .worktrees",
            "rm -rf .worktrees/*",
            "rm -rf .worktrees/theirs/a",
            "git clean -ffdx",
        ] {
            assert!(judged(command).is_some(), "{command}");
        }
    }

    #[test]
    fn the_folders_a_command_runs_in_are_told() {
        let temp = || PathBuf::from(r"T:\temps\aaa");
        let bash = |line: &str| folders_run_in(line, Shell::Bash, r"Q:\r\here", temp());
        assert_eq!(bash("cargo test"), ["q:/r/here"]);
        assert_eq!(
            bash("cd ../x && cargo test | tail -5"),
            ["q:/r/x", "q:/r/x", "q:/r/x"]
        );
        assert_eq!(
            bash("(cd /q/r/x; ls); ls"),
            ["q:/r/x", "q:/r/x", "q:/r/here"]
        );
        assert_eq!(bash("git -C ../x status"), ["q:/r/x"]);
        assert_eq!(bash("GIT_PAGER=cat git -C ../x log"), ["q:/r/x"]);
        assert_eq!(bash("cd \"$TEMP/x\""), ["t:/temps/aaa/x"]);
        assert_eq!(bash("cd \"$W_UNSET\" && ls"), [] as [&str; 0]);
        assert_eq!(
            folders_run_in(
                r"Set-Location Q:\r\x; cargo test",
                Shell::PowerShell,
                r"Q:\r\here",
                temp()
            ),
            ["q:/r/x", "q:/r/x"]
        );
    }

    #[test]
    fn the_worktrees_a_command_adds_are_named() {
        let added = |folder: &str, branch: &str| {
            let given = |name: &str| (!name.is_empty()).then(|| name.to_owned());
            Added {
                folder: given(folder),
                branch: given(branch),
            }
        };
        let temp = || Some(PathBuf::from(r"T:\temps\aaa"));
        let bash = |line: &str| worktrees_added(line, Shell::Bash, r"Q:\r\here", temp());
        assert_eq!(bash("git worktree add ../x-core"), [added("x-core", "")]);
        assert_eq!(
            bash("cd /d/r && git -C /d/r worktree add -b feat --no-track '/d/w/x y/' main && ls"),
            [added("x y", "feat")]
        );
        assert_eq!(
            bash("git worktree add -b a \"$W_UNSET/a\"; git worktree add -B b $(pwd)-b"),
            [added("a", "a"), added("here-b", "b")]
        );
        assert_eq!(
            bash("git worktree add 2>/dev/null ../x main"),
            [added("x", "")]
        );
        assert_eq!(
            bash("B=\"$TEMP/f23/base\"; git worktree add --detach \"$B\" HEAD"),
            [added("base", "")]
        );
        assert_eq!(
            bash("for l in one two; do git worktree add \"../lanes/$l\"; done"),
            [added("one", ""), added("two", "")]
        );
        assert_eq!(
            worktrees_added(
                r"$w = Join-Path .. 'x-core'; git worktree add $w -b x",
                Shell::PowerShell,
                "",
                None
            ),
            [added("x-core", "x")]
        );
        for unnamed in [
            "git worktree add \"$W_UNSET\"",
            "D=$(mktemp -d); git worktree add \"$D\"",
            "git worktree add $(ls -d ../*)",
        ] {
            assert_eq!(bash(unnamed), [added("", "")], "{unnamed}");
        }
        for nothing in [
            "git worktree list",
            "echo \"git worktree add ../x\"",
            "./add-worktrees.sh ../x",
            "git worktree remove ../x",
        ] {
            assert_eq!(bash(nothing), [], "{nothing}");
        }
    }

    #[test]
    fn the_folders_a_refused_command_names_are_kept() {
        let wanted = |command: &str| {
            let protected = in_a_worktree();
            assert!(
                judged(command, Shell::Bash, &protected).is_some(),
                "{command}"
            );
            protected.wanted.into_inner()
        };
        let (owners, issue_8) = (r"Q:\Repos\owners", format!(r"{W}\issue-8"));
        for command in [
            "rm -rf ../../../owners",
            "git worktree remove --force /q/Repos/owners",
            "git worktree remove owners",
            "bash -c 'rm -rf /q/Repos/owners'",
        ] {
            assert_eq!(wanted(command), [Path::new(owners)], "{command}");
        }
        assert_eq!(
            wanted("rm -rf ../issue-8 /q/Repos/other; ls; rm -r /q/Repos/owners"),
            [&issue_8, r"Q:\Repos\other", owners].map(PathBuf::from)
        );
        for command in [
            "rm -rf ..",
            "rm -rf /q/Repos/*",
            "rm -rf ../issue-8/target",
            "mv /q/Repos/owners ../x",
            "git worktree move /q/Repos/owners ../x",
            "rm -rf /q/Repos/app",
            "git -C ../issue-8 reset --hard",
        ] {
            assert_eq!(wanted(command), [] as [&Path; 0], "{command}");
        }
    }

    #[test]
    fn a_refusal_says_whose_it_is() {
        let refused = |command: &str| judged(command, Shell::Bash, &in_a_worktree()).unwrap();
        assert_eq!(
            refused("rm -rf ../issue-8/a"),
            "Feresa stopped this: Q:\\Repos\\.feresa-worktrees\\app\\issue-8 belongs to another session. Remove only what this session made. finish_session cleans that up."
        );
        assert!(refused("rm /q/Repos/app/a").contains("belongs to the project."));
        assert!(
            refused("git branch -D issue-8")
                .contains("the branch issue-8 belongs to another session.")
        );
        assert!(
            refused("rm -rf $TEMP").contains("this session still uses Q:\\temps\\aaa\\claude.")
        );
        for (command, why, instead) in [
            (
                "mv /q/Repos/app/a x",
                "belongs to the project.",
                "A move can only give a file in it another name",
            ),
            (
                "mv ../issue-8/a x",
                "issue-8 belongs to another session.",
                "copy what",
            ),
            (
                "mv /q/Repos/owners x",
                "not known to have made.",
                "copy what",
            ),
            (
                "git worktree move ../issue-8 ../x",
                "another session.",
                "copy what",
            ),
            (
                "git branch -m issue-8 x",
                "the branch issue-8 belongs",
                "place and name",
            ),
            ("mv /tmp/* x", "/tmp can hold", "Name what to move"),
        ] {
            let refused = refused(command);
            assert!(
                refused.contains(why) && refused.contains(instead),
                "{refused}"
            );
            assert!(!refused.to_lowercase().contains("remove"), "{refused}");
            assert!(!refused.contains("finish_session"), "{refused}");
        }
    }
}
