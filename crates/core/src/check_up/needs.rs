//! Which tools the projects of this device need, by the files in their folders.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::Tool;
use crate::areas::NEVER_IN;

/// How deep in a project its files are looked for, and in how many folders at most.
const DEPTH: u32 = 2;
const FOLDERS: usize = 300;
/// A larger file is no list of what a project needs.
const LARGEST: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Need {
    /// The project that needs it, or the newest version of it.
    pub by: String,
    pub at_least: Option<String>,
}

pub(super) fn of(projects: &[(String, PathBuf)]) -> BTreeMap<Tool, Need> {
    let mut needs = BTreeMap::new();
    for (name, folder) in projects {
        look_in(name, folder, &mut needs);
    }
    needs
}

fn look_in(project: &str, root: &Path, needs: &mut BTreeMap<Tool, Need>) {
    let mut folders = vec![(root.to_owned(), 0)];
    let mut seen = 0;
    while seen < folders.len().min(FOLDERS) {
        let (folder, depth) = folders[seen].clone();
        seen += 1;
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if depth < DEPTH && !name.starts_with('.') && !NEVER_IN.contains(&name.as_str()) {
                    folders.push((entry.path(), depth + 1));
                }
            } else if let Some((tool, at_least)) = needed_by(&name, &entry.path(), root) {
                add(needs, tool, project, at_least);
            }
        }
    }
}

/// Of two projects, the one that needs the newer version is kept.
fn add(needs: &mut BTreeMap<Tool, Need>, tool: Tool, project: &str, at_least: Option<String>) {
    let version = |it: &Option<String>| it.as_deref().and_then(numbers);
    let known = needs.get(&tool);
    if known.is_none_or(|known| version(&known.at_least) < version(&at_least)) {
        let by = project.to_owned();
        needs.insert(tool, Need { by, at_least });
    }
}

/// The tool that a file of that name, in lower case, stands for, and the oldest version that will do.
fn needed_by(name: &str, file: &Path, root: &Path) -> Option<(Tool, Option<String>)> {
    let text = || {
        let small = file.metadata().is_ok_and(|it| it.len() <= LARGEST);
        small
            .then(|| std::fs::read_to_string(file).ok())
            .flatten()
            .unwrap_or_default()
    };
    let has = |names: &[&str]| {
        let mut places = names
            .iter()
            .flat_map(|it| [file.with_file_name(it), root.join(it)]);
        places.any(|it| it.exists())
    };
    Some(match name {
        // `rustup` fetches the version that such a file names for the project by itself.
        "cargo.toml" if has(&["rust-toolchain.toml", "rust-toolchain"]) => (Tool::Rust, None),
        "cargo.toml" => (Tool::Rust, setting(&text(), "rust-version", '=')),
        "package.json" => (Tool::Node, node(&text())),
        // `uv` and `pyenv` get the Python of such a project.
        "pyproject.toml" | "requirements.txt" if has(&["uv.lock", ".python-version"]) => {
            return None;
        }
        "pyproject.toml" => (Tool::Python, setting(&text(), "requires-python", '=')),
        "requirements.txt" => (Tool::Python, None),
        // The project keeps a Flutter of its own, which `fvm` gets.
        "pubspec.yaml" if has(&[".fvmrc", ".fvm"]) => return None,
        "pubspec.yaml" => {
            let text = text();
            if !text.lines().any(|line| line.trim() == "sdk: flutter") {
                return None;
            }
            (Tool::Flutter, setting(&text, "flutter", ':'))
        }
        "go.mod" => (Tool::Go, None),
        // The older kind is built by Visual Studio, and Unity writes both kinds for its editor.
        _ if name.ends_with(".csproj") && !has(&["ProjectSettings"]) && text().contains("Sdk=") => {
            (Tool::DotNet, None)
        }
        _ => return None,
    })
}

/// The oldest version that a line such as `rust-version = "1.85"` allows.
fn setting(text: &str, name: &str, sign: char) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line.trim().strip_prefix(name)?.trim_start();
        oldest(value.strip_prefix(sign)?.trim().trim_matches(['"', '\'']))
    })
}

fn node(text: &str) -> Option<String> {
    let package: Value = serde_json::from_str(text).ok()?;
    oldest(package["engines"]["node"].as_str()?)
}

/// The oldest version within a range such as `^20.19 || >=22.12` or `>=3.11,<4`; `None` when it
/// has no lower end.
fn oldest(range: &str) -> Option<String> {
    let lower = |part: &str| {
        let ends = part.split([',', ' ']).filter(|it| !it.is_empty());
        let mut after_less = false;
        for end in ends {
            // `< 4` can have its number in a word of its own.
            let less = end.starts_with(['<', '!']);
            if !less
                && !after_less
                && let Some(version) = version_in(end)
            {
                return Some(version);
            }
            after_less = less && version_in(end).is_none();
        }
        None
    };
    let parts: Option<Vec<String>> = range.split("||").map(lower).collect();
    parts?.into_iter().min_by_key(|it| numbers(it))
}

/// The first version in the text, as it is written there: `1.92.0` in `rustc 1.92.0 (abc 2026)`.
pub(super) fn version_in(text: &str) -> Option<String> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.');
    Some(
        rest[..end.unwrap_or(rest.len())]
            .trim_end_matches('.')
            .to_owned(),
    )
}

/// For comparing, with a zero for each part that is not there.
pub(super) fn numbers(version: &str) -> Option<[u32; 3]> {
    let version = version_in(version)?;
    let mut parts = version.split('.').map(|it| it.parse().unwrap_or(0));
    Some([
        parts.next()?,
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_version_of_a_range_is_its_lower_end() {
        for (range, is) in [
            (">=22", Some("22")),
            ("^20.19.0 || >=22.12.0", Some("20.19.0")),
            (">=22.12 || ^20.19", Some("20.19")),
            (">=3.10, <3.15", Some("3.10")),
            ("< 4 >= 3.2", Some("3.2")),
            ("<23", None),
            ("18.x || <12", None),
            ("*", None),
        ] {
            assert_eq!(oldest(range).as_deref(), is, "{range}");
        }
        assert!(numbers("1.100.1") > numbers("1.96"));
        assert!(numbers("v24.12.0") == numbers("24.12"));
    }

    #[test]
    fn a_project_needs_what_its_files_say() {
        let dir = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("one/Cargo.toml", "[package]\nrust-version = \"1.85\"\n");
        write(
            "two/Cargo.toml",
            "[workspace.package]\nrust-version = \"1.100\"\n",
        );
        write("two/crates/a/Cargo.toml", "rust-version.workspace = true\n");
        write(
            "two/apps/web/package.json",
            r#"{"engines": {"node": ">=22"}}"#,
        );
        write("two/node_modules/x/go.mod", "module x\n");
        write(
            "three/pubspec.yaml",
            "environment:\n  flutter: \">=3.41.0\"\ndependencies:\n  flutter:\n    sdk: flutter\n",
        );
        write("dart/pubspec.yaml", "environment:\n  sdk: ^3.0.0\n");
        write("pinned/Cargo.toml", "rust-version = \"1.200\"\n");
        write("pinned/rust-toolchain.toml", "");
        write("own/pubspec.yaml", "flutter: \">=9.0\"\nsdk: flutter\n");
        write("own/.fvmrc", "{}");
        write("own/tool/pyproject.toml", "requires-python = \">=3.99\"\n");
        write("own/tool/uv.lock", "");
        let sdk = r#"<Project Sdk="Microsoft.NET.Sdk">"#;
        write("game/Game.csproj", sdk);
        write("game/ProjectSettings/ProjectVersion.txt", "");
        write("old/Old.sln", "");
        write("old/Old.csproj", r#"<Project ToolsVersion="15.0">"#);
        write("net/src/Net/Net.csproj", sdk);
        let projects = [
            "one", "two", "three", "dart", "pinned", "own", "game", "old", "net", "gone",
        ];
        let needs = of(&projects.map(|it| (it.to_owned(), dir.path().join(it))));
        let needs: Vec<_> = needs
            .iter()
            .map(|(tool, need)| (tool.name(), &*need.by, need.at_least.as_deref()))
            .collect();
        assert_eq!(
            needs,
            [
                ("Rust", "two", Some("1.100")),
                ("Node", "two", Some("22")),
                ("Flutter", "three", Some("3.41.0")),
                (".NET", "net", None),
            ]
        );
    }
}
