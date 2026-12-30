//! Commands that take in the code of a pull request, and ones that could run what is in the folder.
//! The second counts every program it does not know as one, since a stranger's code can have any
//! program run it.

use std::cell::{Cell, RefCell};

use feresa_protocol::GithubRepo;

use super::instead::{full_name, given, subcommand};
use super::reader::{Reader, UNKNOWN};
use crate::commands::{Shell, Word, is_shell};

/// Code that a command takes in or prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Taken {
    /// `owner/repo`; `None` for the project's own repository.
    pub repo: Option<String>,
    /// `None` when the text does not tell it, or for a fork's branch.
    pub number: Option<u32>,
    /// It lands in the repository, and is not only printed.
    pub here: bool,
}

/// What the commands do with others' code.
#[derive(Debug, Default)]
pub(crate) struct Code {
    pub taken: RefCell<Vec<Taken>>,
    /// Newer code of what was taken in before can come with it.
    pub updates: Cell<bool>,
    /// Patches are applied, so that what was only printed lands too.
    pub applies: Cell<bool>,
    pub runs: Cell<Runs>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Runs {
    #[default]
    Nothing,
    /// Only Git's hooks, or what Claude Code runs once the files are there.
    Hooks,
    Code,
}

/// Programs and words that run nothing out of the folder.
const HARMLESS: &str = "
    [ [[ (( : ! { } true false test if then else elif fi for foreach while until do done case esac in
    function select break continue return exit switch try catch finally throw param begin process end
    cd chdir pushd popd pwd ls dir vdir tree cat bat tac nl less more head tail wc sort uniq cut paste
    tr rev fold fmt column comm join diff cmp sdiff grep egrep fgrep rg ag ack findstr find fd locate
    sed awk gawk mawk jq yq xmllint echo printf print tee yes seq date cal sleep wait time timeout
    basename dirname realpath readlink stat file du df touch mkdir rmdir rm del erase rd md cp copy mv
    move ren ln chmod chown install shred unlink mktemp truncate dd split csplit xxd od hexdump
    strings base64 md5sum sha1sum sha256sum sha512sum cksum shasum
    zip unzip tar gzip gunzip zcat bzip2 xz 7z curl wget robocopy xcopy
    export set unset local declare typeset readonly read readarray mapfile shift getopts trap
    alias unalias hash type which where whereis command whoami hostname uname id env printenv locale
    history jobs fg bg disown kill pkill killall taskkill tasklist ps top uptime free lsof netstat ss
    ping nslookup dig ipconfig ifconfig cls clear tput stty umask ulimit let expr bc numfmt shopt
    gh git xargs eval iex invoke-expression
    ? % gc gci gi gp gm gu sls select sort group measure where foreach-object ft fl fw oh out-host
    ogv sc ac clc ni ri mi ci cpi rni rvpa sl gl gps spps iwr irm tee-object sleep write
";

/// What a cmdlet that runs nothing out of the folder begins with.
const HARMLESS_VERBS: [&str; 37] = [
    "get",
    "select",
    "where",
    "foreach",
    "sort",
    "group",
    "measure",
    "format",
    "out",
    "write",
    "test",
    "set",
    "add",
    "clear",
    "new",
    "remove",
    "copy",
    "move",
    "rename",
    "join",
    "split",
    "resolve",
    "convert",
    "convertfrom",
    "convertto",
    "compare",
    "tee",
    "push",
    "pop",
    "stop",
    "wait",
    "read",
    "expand",
    "compress",
    "export",
    "unblock",
    "receive",
];
/// Cmdlets with such a verb that load or make code all the same.
const LOADERS: [&str; 7] = [
    "add-type",
    "new-module",
    "new-object",
    "set-alias",
    "new-alias",
    "new-service",
    "foreach-parallel",
];

/// What Git runs no hook for.
const QUIET_GIT: &str = "
    status log diff show branch rev-parse rev-list ls-files ls-tree ls-remote cat-file blame annotate
    grep describe config remote fetch tag stash reflog shortlog symbolic-ref for-each-ref merge-base
    merge-tree check-ignore check-attr count-objects name-rev diff-tree diff-index diff-files show-ref
    show-branch var help version archive range-diff cherry whatchanged bundle hash-object update-index
    write-tree read-tree add reset restore rm mv clean clone init notes update-ref gc prune fsck repack
    maintenance apply format-patch sparse-checkout patch-id verify-commit verify-tag
";
const HOOKED_GIT: [&str; 11] = [
    "commit",
    "checkout",
    "switch",
    "merge",
    "pull",
    "push",
    "rebase",
    "cherry-pick",
    "revert",
    "am",
    "worktree",
];

fn is_in(list: &str, name: &str) -> bool {
    list.split_whitespace().any(|it| it == name)
}

impl Reader<'_> {
    /// Looks at one program with its arguments; the ones inside it are looked at by themselves.
    pub(super) fn looks_at(&self, first: &Word, program: &str, rest: &[Word], fed: &[String]) {
        let code = &self.protected.code;
        code.runs
            .set(code.runs.get().max(self.runs(first, program, rest)));
        match program {
            "git" => self.git_takes(rest, fed),
            "gh" => self.gh_takes(rest),
            "patch" => code.applies.set(true),
            _ => {}
        }
    }

    fn runs(&self, first: &Word, program: &str, rest: &[Word]) -> Runs {
        let text = first.text.to_lowercase();
        let powershell = self.shell == Shell::PowerShell;
        if text.is_empty() || text.starts_with('#') {
            return Runs::Nothing;
        }
        let has = |parts: &[&str]| {
            let words = rest.iter().map(|word| word.text.to_lowercase());
            words
                .chain([text.clone()])
                .any(|word| parts.iter().any(|part| word.contains(part)))
        };
        if powershell && !first.called {
            let is_expression = first.quoted
                || text.starts_with(['$', '@', '[', '(', '-', ',', '+', '='])
                || text.starts_with(|c: char| c.is_ascii_digit())
                || (text.len() > 1 && text.starts_with('.') && !text.contains(['/', '\\']));
            if is_expression {
                let starts = ["::start", ".start(", "::create", "invoke", "::load"];
                return if has(&starts) {
                    Runs::Code
                } else {
                    Runs::Nothing
                };
            }
        }
        let of_system = ["/usr/bin/", "/bin/"].iter().any(|at| {
            let name = text.strip_prefix(at);
            name.is_some_and(|name| !name.contains('/'))
        });
        if first.open || (text.contains(['/', '\\']) && !of_system) {
            return Runs::Code;
        }
        let given = |options: &[&str]| rest.iter().any(|word| options.contains(&&*word.text));
        match program {
            "git" => self.git_runs(rest),
            "fd" | "rg"
                if has(&["--exec", "--pre"]) || (program == "fd" && given(&["-x", "-X"])) =>
            {
                Runs::Code
            }
            "awk" | "gawk" | "mawk" if has(&["system(", "getline", "| \"", "|\""]) => Runs::Code,
            "gh" if matches!(
                rest.first().map(|word| &*word.text),
                Some("extension" | "ext" | "alias" | "codespace")
            ) =>
            {
                Runs::Code
            }
            // Its files can be ones that something runs by itself.
            "gh" if given(&["checkout", "co"]) => Runs::Hooks,
            "pwsh" | "powershell" => {
                match rest
                    .iter()
                    .any(|word| word.text.to_lowercase().starts_with("-c"))
                {
                    true => Runs::Nothing,
                    false => Runs::Code,
                }
            }
            "cmd" => Runs::Code,
            _ if is_shell(program) => {
                let is_line = |word: &Word| {
                    word.text.starts_with('-')
                        && !word.text.starts_with("--")
                        && word.text.ends_with('c')
                };
                match rest.iter().any(is_line) {
                    true => Runs::Nothing,
                    false => Runs::Code,
                }
            }
            _ if is_in(HARMLESS, program) => Runs::Nothing,
            _ if powershell && !LOADERS.contains(&program) => {
                let verb = program.split_once('-').map(|(verb, _)| verb);
                match verb.is_some_and(|verb| HARMLESS_VERBS.contains(&verb)) {
                    true => Runs::Nothing,
                    false => Runs::Code,
                }
            }
            _ => Runs::Code,
        }
    }

    fn git_runs(&self, words: &[Word]) -> Runs {
        let Some((_, sub, rest)) = self.git_at(words, &[]) else {
            return Runs::Nothing;
        };
        let runs_line = |word: &Word| word.text == "-x" || word.text.starts_with("--exec");
        match sub {
            "rebase" if rest.iter().any(runs_line) => Runs::Code,
            _ if HOOKED_GIT.contains(&sub) => Runs::Hooks,
            _ if is_in(QUIET_GIT, sub) => Runs::Nothing,
            _ => Runs::Code,
        }
    }

    fn takes(&self, repo: Option<String>, number: Option<u32>, here: bool) {
        let own = self.protected.instead.repo.as_deref();
        let is_own = |repo: &String| own.is_some_and(|own| own.eq_ignore_ascii_case(repo));
        let taken = Taken {
            repo: repo.filter(|repo| !is_own(repo) && !repo.contains([UNKNOWN, '$'])),
            number,
            here,
        };
        let mut all = self.protected.code.taken.borrow_mut();
        if !all.contains(&taken) {
            all.push(taken);
        }
    }

    fn git_takes(&self, words: &[Word], fed: &[String]) {
        let Some((_, sub, rest)) = self.git_at(words, fed) else {
            return;
        };
        let code = &self.protected.code;
        match sub {
            "fetch" | "pull" => code.updates.set(true),
            "remote" | "clone" | "config" => {}
            "apply" | "am" => return code.applies.set(true),
            _ => return,
        }
        if sub == "remote" && rest.first().is_some_and(|word| word.text == "update") {
            code.updates.set(true);
        }
        let values = self.values(rest, fed);
        let place = values.iter().find_map(|value| repo_at(value));
        for value in &values {
            if let Some(number) = pull_ref(value) {
                self.takes(place.clone(), number, true);
            }
        }
        // A fork by its address is the other way to a pull request's code.
        let own = self.protected.instead.repo.as_deref();
        if let (Some(place), Some(own)) = (place, own)
            && is_fork(&place, own)
        {
            self.takes(Some(place), None, true);
        }
    }

    fn gh_takes(&self, words: &[Word]) {
        let texts = self.values(words, &[]);
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let Some((first, rest)) = texts.split_first() else {
            return;
        };
        let named = given(rest, "-R", "--repo").map(full_name);
        match (*first, subcommand(rest)) {
            ("pr", Some(sub @ ("checkout" | "co" | "diff"))) => {
                let here = sub != "diff";
                if here {
                    self.protected.code.updates.set(true);
                }
                let at = rest.iter().position(|word| *word == sub).unwrap_or(0);
                let mut after = rest[at + 1..].iter();
                let mut asked = None;
                while let Some(word) = after.next() {
                    match *word {
                        "-R" | "--repo" | "-b" | "--branch" | "--color" | "-e" | "--exclude" => {
                            after.next();
                        }
                        option if option.starts_with('-') => {}
                        pull => {
                            asked = Some(pull);
                            break;
                        }
                    }
                }
                match asked {
                    // The pull request of the branch checked out, whose code is here already.
                    None if !here => {}
                    None => self.takes(named, None, here),
                    Some(asked) => {
                        let page = crate::outside::github_page(asked).map(|page| page.repo);
                        let number = asked.trim_start_matches('#').parse().ok();
                        let number = number.or_else(|| pull_ref(asked).flatten());
                        self.takes(page.or(named), number, here);
                    }
                }
            }
            ("repo", Some("clone")) => {
                let own = self.protected.instead.repo.as_deref();
                let forks = rest.iter().filter(|word| word.contains('/'));
                for fork in forks.map(|word| full_name(word)) {
                    if own.is_some_and(|own| is_fork(&fork, own)) {
                        self.takes(Some(fork), None, true);
                    }
                }
            }
            ("api", _) => {
                for word in rest {
                    let Some((repo, after)) = word.split_once("/pulls/") else {
                        continue;
                    };
                    let number = after.split(['/', '?']).next().unwrap_or_default();
                    let mut parts = repo.rsplit('/');
                    let (name, owner) = (parts.next(), parts.next());
                    let repo = owner
                        .zip(name)
                        .map(|(owner, name)| format!("{owner}/{name}"));
                    let repo = repo.filter(|repo| !repo.contains('{'));
                    self.takes(repo, number.parse().ok(), false);
                }
            }
            _ => {}
        }
    }
}

/// The number in a `refs/pull/5/head` or an address of the pull request; `Some(None)` when it
/// names all of them or one the text does not tell.
fn pull_ref(text: &str) -> Option<Option<u32>> {
    let at = text.starts_with("pull/").then_some(5);
    let at = at.or_else(|| text.find("/pull/").map(|at| at + 6))?;
    let number = text[at..].split(['/', ':', '?', '#']).next();
    Some(number.and_then(|number| number.parse().ok()))
}

/// `owner/repo` in small letters of an address of a repository on GitHub.
fn repo_at(address: &str) -> Option<String> {
    let address = address.to_lowercase();
    let (_, path) = address.split_once("github.com")?;
    let mut parts = path.trim_start_matches([':', '/']).split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let name = name.split(['?', '#']).next().unwrap_or_default();
    let name = name.strip_suffix(".git").unwrap_or(name);
    (!owner.is_empty() && !name.is_empty()).then(|| format!("{owner}/{name}"))
}

/// The same name under somebody else's account.
fn is_fork(repo: &str, own: &str) -> bool {
    let (repo, own) = (repo.to_lowercase(), own.to_lowercase());
    match (repo.split_once('/'), own.split_once('/')) {
        (Some((by, name)), Some((owner, own))) => by != owner && name == own,
        _ => false,
    }
}

pub(crate) fn github_repo(text: &str) -> Option<GithubRepo> {
    let (owner, repo) = text.split_once('/')?;
    Some(GithubRepo {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Instead, Protected, judge};
    use super::*;

    fn read(command: &str, shell: Shell) -> Code {
        let protected = Protected {
            instead: Instead {
                browser: false,
                repo: Some("Owner/App".into()),
            },
            ..Protected::default()
        };
        judge(command, shell, r"Q:\Repos\app", &protected);
        protected.code
    }

    #[test]
    fn what_could_run_the_folders_code_is_told() {
        for command in [
            "npm ci",
            "npm run build 2>&1 | tail -20",
            "cd web && CI=1 pnpm install",
            "cargo test -p core",
            "make",
            "./gradlew test",
            "bash build.sh",
            "bash <<EOF\nls\nEOF",
            "source ./env.sh",
            ". env.sh",
            "python -m pytest",
            "node -e 'require(\"./x\")'",
            "timeout 60 npm test",
            "ls | xargs -n1 node",
            "find . -name '*.test.js' -exec node {} +",
            "bash -c 'npm ci'",
            "x=$(npm ls)",
            "for f in *.js; do node $f; done",
            "if [ -f a ]; then npm ci; fi",
            "node_modules/.bin/ls",
            "./cat",
            "$RUNNER test",
            "feresa-core on laptop -- cargo test",
            "ssh mac 'xcodebuild'",
            "git bisect run npm test",
            "git rebase -x 'npm test' main",
            "git submodule foreach ls",
            "git co-and-build",
            "awk 'BEGIN{system(\"npm ci\")}'",
            "fd -e js -x node",
            "gh pr checkout 5 && npm ci",
            "cmd //c build.bat",
        ] {
            let runs = read(command, Shell::Bash).runs.get();
            assert_eq!(runs, Runs::Code, "{command}");
        }
        for command in [
            "npm ci",
            r".\build.ps1",
            r"& .\build.ps1 -Fast",
            "& $tool test",
            "$out = npm test 2>&1",
            "if (Test-Path a) { cargo build }",
            "Start-Process npm",
            "[Diagnostics.Process]::Start('npm')",
            "Import-Module ./x.psm1",
            "Add-Type -Path x.cs",
            "pwsh -File x.ps1",
            "pwsh -Command \"npm ci\"",
            "iex 'npm ci'",
            "Get-ChildItem *.js | % { node $_.FullName }",
        ] {
            let runs = read(command, Shell::PowerShell).runs.get();
            assert_eq!(runs, Runs::Code, "{command}");
        }
    }

    #[test]
    fn reading_and_changing_files_runs_none_of_it() {
        for command in [
            "ls -la && cat package.json | head -50",
            "cd src && grep -rn 'npm ci' . | sort | uniq -c",
            "git status && git diff main...HEAD -- src",
            "git -C ../app log --oneline -5",
            "sed -n 1,80p build.rs; wc -l build.rs",
            "find . -name '*.rs' -exec grep -l unsafe {} +",
            "for f in a b; do echo \"$f\"; cat \"$f\"; done",
            "if [ -f a ]; then echo yes; else echo no; fi",
            "gh pr view 5 --json files",
            "gh pr diff 5 > /tmp/x.diff",
            "N=5; echo $N",
            "mkdir -p a && cp x a/ && rm -f y",
            "curl -s https://example.invalid/a.json | jq .a",
            "/usr/bin/ls",
            "bash -c 'ls; cat a'",
            "awk '{print $1}' a | tr a b",
            "echo \"$(cat a)\"",
            "sleep 5 && ps",
        ] {
            let runs = read(command, Shell::Bash).runs.get();
            assert_eq!(runs, Runs::Nothing, "{command}");
        }
        for command in [
            "Get-Content a.json | ConvertFrom-Json | Select-Object -First 1",
            "$x = Get-Content a; $x.Length",
            "if (Test-Path a) { Write-Output 'yes' } else { 'no' }",
            "Get-ChildItem | ? { $_.Name -like 'x' } | % { $_.FullName }",
            "(Get-Content a).Count",
            "foreach ($f in 'a', 'b') { Get-Content $f }",
            "New-Item -ItemType Directory x | Out-Null",
        ] {
            let runs = read(command, Shell::PowerShell).runs.get();
            assert_eq!(runs, Runs::Nothing, "{command}");
        }
        for command in [
            "git commit -m x",
            "git checkout pr-5",
            "git worktree add ../x pr-5",
            "gh pr checkout 5",
            "git pull && git push",
        ] {
            let runs = read(command, Shell::Bash).runs.get();
            assert_eq!(runs, Runs::Hooks, "{command}");
        }
    }

    #[test]
    fn the_pull_request_whose_code_comes_is_named() {
        let own = |number: u32, here| (None, Some(number), here);
        let of = |repo: &str, number, here| (Some(repo.to_owned()), number, here);
        for (command, taken) in [
            ("gh pr checkout 5", own(5, true)),
            ("gh pr checkout --detach 5 -b x", own(5, true)),
            ("gh pr checkout -b x 5", own(5, true)),
            (
                "gh pr checkout https://github.com/Owner/App/pull/5",
                own(5, true),
            ),
            (
                "gh pr checkout 5 -R other/thing",
                of("other/thing", Some(5), true),
            ),
            ("gh pr checkout mika:patch-1", (None, None, true)),
            ("gh pr diff 5 | head -200", own(5, false)),
            ("gh api repos/owner/app/pulls/5/files", own(5, false)),
            ("gh api repos/{owner}/{repo}/pulls/5/files", own(5, false)),
            ("git fetch origin pull/5/head:pr-5", own(5, true)),
            (
                "git fetch origin +refs/pull/5/head:refs/heads/x",
                own(5, true),
            ),
            ("git pull origin refs/pull/5/merge", own(5, true)),
            ("N=5; git fetch origin pull/$N/head", own(5, true)),
            (
                "git fetch origin 'refs/pull/*/head:refs/x/*'",
                (None, None, true),
            ),
            (
                "git config --add remote.origin.fetch '+refs/pull/*/head:refs/x/*'",
                (None, None, true),
            ),
            (
                "git fetch https://github.com/other/thing pull/5/head",
                of("other/thing", Some(5), true),
            ),
            (
                "git remote add mika https://github.com/Mika/app.git",
                of("mika/app", None, true),
            ),
            (
                "git pull git@github.com:mika/app.git fix",
                of("mika/app", None, true),
            ),
            (
                "git clone https://github.com/mika/app x",
                of("mika/app", None, true),
            ),
            ("gh repo clone mika/app", of("mika/app", None, true)),
        ] {
            let code = read(command, Shell::Bash);
            let found = code
                .taken
                .take()
                .into_iter()
                .map(|it| (it.repo, it.number, it.here));
            assert_eq!(found.collect::<Vec<_>>(), [taken], "{command}");
        }
        for command in [
            "git fetch origin",
            "git pull --ff-only",
            "git clone https://github.com/other/thing",
            "git clone https://github.com/owner/app.git",
            "gh pr diff",
            "gh pr view 5 --json files",
            "gh pr merge 5",
            "git log origin/main..pull/5/head",
            "echo gh pr checkout 5",
        ] {
            assert!(
                read(command, Shell::Bash).taken.take().is_empty(),
                "{command}"
            );
        }
        assert!(read("git pull", Shell::Bash).updates.get());
        assert!(!read("git status", Shell::Bash).updates.get());
        assert!(read("gh pr diff 5 | git apply", Shell::Bash).applies.get());
        assert!(read("patch -p1 < x.diff", Shell::Bash).applies.get());
    }
}
