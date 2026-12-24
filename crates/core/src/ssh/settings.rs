//! The hosts this PC's SSH settings name, read the way `ssh` itself reads the file.

use std::fs;
use std::path::{Path, PathBuf};

/// A file may include others, and by mistake itself.
const DEEPEST: usize = 8;
/// Names given a key for git, where nobody signs in to a shell.
const CODE_HOSTS: [&str; 5] = [
    "github.com",
    "gist.github.com",
    "gitlab.com",
    "bitbucket.org",
    "ssh.dev.azure.com",
];

/// The first name of each `Host` line that is one host and no pattern, in the file's order. Blocks.
pub(super) fn hosts(settings: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let folder = settings.parent().unwrap_or(Path::new(""));
    read(settings, folder, 0, &mut found);
    found
        .into_iter()
        .filter(|(name, at)| {
            !CODE_HOSTS.contains(&at.as_deref().unwrap_or(name).to_lowercase().as_str())
        })
        .map(|(name, _)| name)
        .collect()
}

/// Adds each host and the address it stands for.
fn read(file: &Path, folder: &Path, depth: usize, found: &mut Vec<(String, Option<String>)>) {
    let Ok(bytes) = fs::read(file) else { return };
    let mut here = None;
    for line in String::from_utf8_lossy(&bytes).lines() {
        let Some((key, words)) = words(line) else {
            continue;
        };
        match key.as_str() {
            "host" => {
                let name = words.into_iter().find(|word| is_host(word));
                here = name.and_then(|name| {
                    let known = found.iter().any(|(other, _)| *other == name);
                    (!known).then(|| {
                        found.push((name, None));
                        found.len() - 1
                    })
                });
            }
            "match" => here = None,
            "hostname" => {
                if let Some(index) = here
                    && let Some((_, at @ None)) = found.get_mut(index)
                {
                    *at = words.into_iter().next();
                }
            }
            "include" if depth < DEEPEST => {
                for path in words.iter().flat_map(|word| included(word, folder)) {
                    read(&path, folder, depth + 1, found);
                }
            }
            _ => {}
        }
    }
}

/// A line's keyword in lower case and its arguments, which may be quoted.
fn words(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let (key, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut words = vec![String::new()];
    let mut quoted = false;
    for c in rest.chars() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted && words.last().is_some_and(String::is_empty) => break,
            c if c.is_whitespace() && !quoted => words.push(String::new()),
            c => words.last_mut()?.push(c),
        }
    }
    words.retain(|word| !word.is_empty());
    Some((key.to_lowercase(), words))
}

/// The files an `Include` names; a `*` is understood in the file's name.
fn included(word: &str, folder: &Path) -> Vec<PathBuf> {
    let path = match word.strip_prefix("~/") {
        Some(rest) => folder.parent().unwrap_or(folder).join(rest),
        None => folder.join(word),
    };
    let name = path.file_name().map(|name| name.to_string_lossy());
    let (Some(name), Some(parent)) = (name, path.parent()) else {
        return Vec::new();
    };
    let Some((start, end)) = name.split_once('*') else {
        return vec![path];
    };
    let mut files: Vec<PathBuf> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.len() >= start.len() + end.len() && name.starts_with(start) && name.ends_with(end)
        })
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

/// Whether the text can only be a host to `ssh`: no pattern, and nothing it would take for an
/// option or that a proxy command's shell would read.
pub(super) fn is_host(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 255
        && !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '@' | '+'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_hosts_and_leaves_out_patterns_and_code_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("config");
        fs::create_dir(dir.path().join("more")).unwrap();
        fs::write(
            &settings,
            "# Host old\n\
             Host vps cloud # the one abroad\n  HostName 203.0.113.7\n\
             host=\"backup-box\"\n\
             Host *\n  ServerAliveInterval 5\n\
             Host *.example.com !not wild?\n\
             Host github.com\n\
             Host work-git\n  HostName GitHub.com\n\
             Include more/*.conf missing\n\
             Host vps\n  HostName github.com\n\
             Host -oProxyCommand=calc\n",
        )
        .unwrap();
        fs::write(dir.path().join("more").join("a.conf"), "Host media\n").unwrap();
        fs::write(dir.path().join("more").join("b.txt"), "Host unread\n").unwrap();
        assert_eq!(hosts(&settings), ["vps", "backup-box", "media"]);
        assert!(hosts(&dir.path().join("none")).is_empty());
    }

    #[test]
    fn a_file_that_includes_itself_ends() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("config");
        fs::write(&settings, "Host vps\nInclude config\n").unwrap();
        assert_eq!(hosts(&settings), ["vps"]);
    }
}
