//! Finding an agent's installed program and asking it for its version.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::env::claude_env;
use crate::process::{AgentProcess, Output, Spawn};

/// Long enough for a PC that is overloaded, where a program can take seconds to start.
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub exe: PathBuf,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocateError {
    NotFound { looked_in: Vec<PathBuf> },
    NotRunnable { exe: PathBuf, reason: String },
}

impl fmt::Display for LocateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LocateError::NotFound { looked_in } => {
                let dirs: Vec<String> = looked_in.iter().map(|d| d.display().to_string()).collect();
                write!(f, "not found; looked in {}", dirs.join("; "))
            }
            LocateError::NotRunnable { exe, reason } => {
                write!(f, "{} does not run: {reason}", exe.display())
            }
        }
    }
}

impl std::error::Error for LocateError {}

/// `override_exe` is the user's own setting and wins when given.
pub async fn find_claude(override_exe: Option<&Path>) -> Result<Install, LocateError> {
    let native = claude_native_dir(&|name| std::env::var_os(name))
        .map(|dir| dir.join("claude.exe"))
        .filter(|exe| exe.is_file());
    let exe = match override_exe.map(Path::to_path_buf).or(native) {
        Some(exe) => exe,
        None => search(
            "claude",
            std::env::var_os("PATH").as_deref(),
            &claude_extra_dirs(&|name| std::env::var_os(name)),
        )
        .map_err(|looked_in| LocateError::NotFound { looked_in })?,
    };
    match read_version(&exe).await {
        Ok(version) => Ok(Install { exe, version }),
        Err(reason) => Err(LocateError::NotRunnable { exe, reason }),
    }
}

/// Runs `<exe> --version`, windowless and inside its own job like any agent program.
async fn read_version(exe: &Path) -> Result<String, String> {
    let mut process = AgentProcess::spawn(Spawn {
        exe: exe.to_path_buf(),
        args: vec!["--version".into()],
        cwd: std::env::temp_dir(),
        env: claude_env(std::env::vars_os()),
    })
    .map_err(|e| e.to_string())?;
    process.close_stdin();
    let run = async {
        let mut stdout = String::new();
        while let Output::Line(line) = process.next_line().await {
            stdout.push_str(&line);
            stdout.push('\n');
        }
        (stdout, process.wait().await)
    };
    let (stdout, exit) = tokio::time::timeout(VERSION_TIMEOUT, run)
        .await
        .map_err(|_| format!("no answer to --version within {VERSION_TIMEOUT:?}"))?;
    if exit.code != Some(0) {
        return Err(format!(
            "--version exited with code {:?}: {}",
            exit.code,
            exit.stderr_tail.trim()
        ));
    }
    parse_version(&stdout)
        .ok_or_else(|| format!("unreadable --version output: {:?}", stdout.trim()))
}

/// First `<name>.exe` in the folders of `path_var`, then in `extra_dirs`. Err lists every folder
/// tried.
pub fn search(
    name: &str,
    path_var: Option<&OsStr>,
    extra_dirs: &[PathBuf],
) -> Result<PathBuf, Vec<PathBuf>> {
    // Only a .exe counts: CreateProcess cannot run a .cmd shim without cmd.exe.
    let file = format!("{name}.exe");
    // A relative PATH entry would be looked up in whatever the working folder happens to be.
    let on_path = path_var
        .into_iter()
        .flat_map(|path| std::env::split_paths(path))
        .filter(|dir| dir.is_absolute());
    let mut tried: Vec<PathBuf> = Vec::new();
    for dir in on_path.chain(extra_dirs.iter().cloned()) {
        if tried.contains(&dir) {
            continue;
        }
        let candidate = dir.join(&file);
        if candidate.is_file() {
            return Ok(candidate);
        }
        tried.push(dir);
    }
    Err(tried)
}

/// Where Claude Code's own installer puts it. Looked in first, ahead of PATH: Feresa keeps that
/// install on the newest release, and a package manager's copy may lag or sit earlier on PATH.
pub fn claude_native_dir(var: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    var("USERPROFILE")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(r".local\bin"))
}

/// The folders Claude Code's installers use, in the order they are searched after PATH.
pub fn claude_extra_dirs(var: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let var = |name: &str| {
        var(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let mut dirs = Vec::new();
    if let Some(local) = var("LOCALAPPDATA") {
        let winget = local.join(r"Microsoft\WinGet");
        dirs.extend(winget_packages(&winget.join("Packages")));
        dirs.push(winget.join("Links"));
    }
    if let Some(home) = var("USERPROFILE") {
        dirs.push(home.join(r".local\bin"));
    }
    if let Some(roaming) = var("APPDATA") {
        dirs.push(roaming.join("npm"));
    }
    dirs
}

fn winget_packages(packages: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(packages) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.starts_with("anthropic.claudecode_")
        })
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    found.sort();
    found
}

/// `"2.1.332 (Claude Code)"` gives `"2.1.332"`.
pub fn parse_version(stdout: &str) -> Option<String> {
    let first = stdout.split_whitespace().next()?;
    let is_version = first.starts_with(|c: char| c.is_ascii_digit())
        && first.contains('.')
        && first
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
    is_version.then(|| first.to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// A folder under the system temp folder, removed again when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let root =
                std::env::temp_dir().join(format!("feresa-agents-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Scratch(root)
        }

        fn dir(&self, name: &str) -> PathBuf {
            let dir = self.0.join(name);
            fs::create_dir_all(&dir).unwrap();
            dir
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn search_follows_path_order_then_extra_dirs() {
        let s = Scratch::new("order");
        let (a, b, c, d) = (s.dir("a"), s.dir("b"), s.dir("c"), s.dir("d"));
        for dir in [&b, &c, &d] {
            fs::write(dir.join("claude.exe"), b"").unwrap();
        }
        let extra = [c.clone(), d.clone()];

        let path = std::env::join_paths([&a, &b]).unwrap();
        assert_eq!(
            search("claude", Some(&path), &extra),
            Ok(b.join("claude.exe"))
        );
        let path = std::env::join_paths([&c, &b]).unwrap();
        assert_eq!(
            search("claude", Some(&path), &extra),
            Ok(c.join("claude.exe"))
        );
        let path = std::env::join_paths([&a]).unwrap();
        assert_eq!(
            search("claude", Some(&path), &extra),
            Ok(c.join("claude.exe"))
        );
        assert_eq!(
            search("claude", None, &extra[1..]),
            Ok(d.join("claude.exe"))
        );
    }

    #[test]
    fn search_ignores_a_cmd_shim_and_reports_where_it_looked() {
        let s = Scratch::new("shim");
        let (shim, empty, extra) = (s.dir("shim"), s.dir("empty"), s.dir("extra"));
        fs::write(shim.join("claude.cmd"), b"@echo off").unwrap();

        let path = std::env::join_paths([&shim, &empty]).unwrap();
        assert_eq!(
            search("claude", Some(&path), std::slice::from_ref(&extra)),
            Err(vec![shim, empty, extra])
        );
    }

    #[test]
    fn claude_extra_dirs_lists_the_known_install_folders_in_order() {
        let s = Scratch::new("extra");
        let local = s.dir("local");
        let packages = local.join(r"Microsoft\WinGet\Packages");
        let winget_b = packages.join("Anthropic.ClaudeCode_Source_b");
        let winget_a = packages.join("Anthropic.ClaudeCode_Source_a");
        fs::create_dir_all(&winget_b).unwrap();
        fs::create_dir_all(&winget_a).unwrap();
        fs::create_dir_all(packages.join("Other.Tool_Source")).unwrap();
        fs::write(packages.join("Anthropic.ClaudeCode_file"), b"").unwrap();

        let var = |name: &str| match name {
            "LOCALAPPDATA" => Some(local.clone().into_os_string()),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\someone")),
            "APPDATA" => Some(OsString::from(r"C:\Users\someone\AppData\Roaming")),
            _ => None,
        };
        assert_eq!(
            claude_extra_dirs(&var),
            vec![
                winget_a,
                winget_b,
                local.join(r"Microsoft\WinGet\Links"),
                PathBuf::from(r"C:\Users\someone\.local\bin"),
                PathBuf::from(r"C:\Users\someone\AppData\Roaming\npm"),
            ]
        );
    }

    #[test]
    fn parse_version_reads_the_number() {
        assert_eq!(
            parse_version("2.1.332 (Claude Code)\n"),
            Some("2.1.332".to_string())
        );
        assert_eq!(parse_version("hello"), None);
    }

    #[tokio::test]
    async fn find_claude_reports_a_missing_override() {
        let missing = std::env::temp_dir().join(r"feresa-agents-no-such-folder\claude.exe");
        match find_claude(Some(&missing)).await {
            Err(LocateError::NotRunnable { exe, .. }) => assert_eq!(exe, missing),
            other => panic!("expected NotRunnable, got {other:?}"),
        }
    }

    #[tokio::test]
    #[ignore = "runs the installed claude --version"]
    async fn finds_the_installed_claude() {
        let found = find_claude(None).await;
        println!("{found:#?}");
        assert!(found.is_ok());
    }
}
