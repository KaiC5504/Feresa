//! What a host runs in place of its plain login shell, so that the shell says which folder it is
//! in and when a command starts. Both go out as an escape sequence that terminals skip and the
//! window reads: `ESC ] 6973 ; cwd=<folder> BEL` before each prompt, `run` before each command.
//!
//! The host's own shell, which may be any, reads the line first. So it is one line in single
//! quotes, with nothing inside them that csh or fish would read: no `'`, no `!`, no `\\`.

/// zsh reads its hooks from no variable, so it is led to a folder whose `.zshenv` puts everything
/// back, that folder included, before it adds them.
pub(super) const LOGIN: &str = concat!(
    "exec sh -c '",
    // With a command to run, sshd leaves its welcome out.
    "[ -e ~/.hushlogin ] || cat /run/motd.dynamic /etc/motd 2>/dev/null; ",
    r#"case "${SHELL##*/}" in "#,
    r#"bash) export PROMPT_COMMAND="printf \"\033]6973;cwd=%s\007\" \"\$PWD\"" PS0="\e]6973;run\a"; exec "$SHELL" -l ;; "#,
    r#"zsh) if d=$(mktemp -d) && printf %s ""#,
    r#"rm -f \"\$ZDOTDIR/.zshenv\"; rmdir \"\$ZDOTDIR\"; "#,
    r#"if [ -n \"\$FERESA_ZDOTDIR\" ]; then export ZDOTDIR=\"\$FERESA_ZDOTDIR\"; else unset ZDOTDIR; fi; unset FERESA_ZDOTDIR; "#,
    r#"_feresa_cwd() { printf \"\033]6973;cwd=%s\007\" \"\$PWD\"; }; _feresa_run() { printf \"\033]6973;run\007\"; }; "#,
    r#"autoload -Uz add-zsh-hook; add-zsh-hook precmd _feresa_cwd; add-zsh-hook preexec _feresa_run; "#,
    r#"if [ -f \"\${ZDOTDIR:-\$HOME}/.zshenv\" ]; then . \"\${ZDOTDIR:-\$HOME}/.zshenv\"; fi"#,
    r#"" > "$d/.zshenv"; then export FERESA_ZDOTDIR="$ZDOTDIR" ZDOTDIR="$d"; fi; exec "$SHELL" -l ;; "#,
    r#"fish) exec "$SHELL" -l -C "#,
    r#""function _feresa_cwd --on-event fish_prompt; printf \"\033]6973;cwd=%s\007\" \"\$PWD\"; end; "#,
    r#"function _feresa_run --on-event fish_preexec; printf \"\033]6973;run\007\"; end" ;; "#,
    r#"*) exec "${SHELL:-sh}" -l ;; esac"#,
    "'",
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shell_takes_the_line_as_it_is() {
        let inside = LOGIN
            .strip_prefix("exec sh -c '")
            .and_then(|rest| rest.strip_suffix('\''))
            .unwrap();
        for read in ["'", "!", r"\\", "\n"] {
            assert!(!inside.contains(read), "{read:?} is in {inside}");
        }
    }
}
