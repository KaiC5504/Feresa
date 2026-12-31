//! What Feresa offers to install. Only names from the list here are ever given to an installer: one
//! from a failure can be a stranger's, who had malware ready under it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use feresa_agents::update::run_to_log;
use feresa_agents::{scrubbed_env, spawn_alone};
use feresa_protocol::TripKind;
use futures_util::future::BoxFuture;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// An installer still at work after this goes on by itself.
const INSTALL_MAX: Duration = Duration::from_secs(10 * 60);
/// How long looking for libraries may keep the list waiting.
const LOOK_MAX: Duration = Duration::from_secs(10);
const FIND_LIBRARIES: &str = "import importlib.util, sys
for name in sys.argv[1:]:
    if importlib.util.find_spec(name): print(name)";

#[derive(Debug, PartialEq, Eq)]
pub struct Package {
    pub kind: TripKind,
    /// What a command fails on without it.
    pub name: &'static str,
    /// What the owner knows it as.
    pub shown: &'static str,
    /// Its name at PyPI or winget.
    pub id: &'static str,
}

const fn library(name: &'static str, id: &'static str) -> Package {
    Package {
        kind: TripKind::PythonLibrary,
        name,
        shown: id,
        id,
    }
}

const fn program(name: &'static str, id: &'static str) -> Package {
    Package {
        kind: TripKind::Program,
        name,
        shown: name,
        id,
    }
}

const PACKAGES: &[Package] = &[
    library("PIL", "Pillow"),
    library("fontTools", "fonttools"),
    library("bs4", "beautifulsoup4"),
    library("brotli", "Brotli"),
    library("cv2", "opencv-python"),
    library("dateutil", "python-dateutil"),
    library("docx", "python-docx"),
    library("dotenv", "python-dotenv"),
    library("httpx", "httpx"),
    library("jinja2", "Jinja2"),
    library("jwt", "PyJWT"),
    library("lxml", "lxml"),
    library("markdown", "Markdown"),
    library("matplotlib", "matplotlib"),
    library("numpy", "numpy"),
    library("openpyxl", "openpyxl"),
    library("pandas", "pandas"),
    library("pptx", "python-pptx"),
    library("psutil", "psutil"),
    library("pypdf", "pypdf"),
    library("pytest", "pytest"),
    library("requests", "requests"),
    library("rich", "rich"),
    library("scipy", "scipy"),
    library("tqdm", "tqdm"),
    library("yaml", "PyYAML"),
    program("fd", "sharkdp.fd"),
    program("ffmpeg", "Gyan.FFmpeg"),
    program("ffprobe", "Gyan.FFmpeg"),
    program("hyperfine", "sharkdp.hyperfine"),
    program("jq", "jqlang.jq"),
    program("rg", "BurntSushi.ripgrep.MSVC"),
    program("shellcheck", "koalaman.shellcheck"),
    program("sqlite3", "SQLite.SQLite"),
    program("uv", "astral-sh.uv"),
    program("yq", "MikeFarah.yq"),
];

pub(super) fn package(kind: TripKind, name: &str) -> Option<&'static Package> {
    PACKAGES
        .iter()
        .find(|package| package.kind == kind && package.name == name)
}

impl Package {
    fn command(&self) -> (&'static str, Vec<&'static str>) {
        if self.kind == TripKind::PythonLibrary {
            let args = ["-m", "pip", "install", "--no-input", self.id];
            return ("python", args.to_vec());
        }
        let args = [
            "install",
            "--id",
            self.id,
            "--exact",
            "--source",
            "winget",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--disable-interactivity",
        ];
        ("winget", args.to_vec())
    }

    pub(super) fn command_line(&self) -> String {
        let (program, args) = self.command();
        format!("{program} {}", args.join(" "))
    }
}

/// A library or program, by the name a command failed on.
pub type Missing = (TripKind, String);

/// Installs on this device; tests give their own.
pub trait Installer: Send + Sync + 'static {
    /// Those of these libraries and programs that are there. Their names can be anybody's.
    fn here(&self, missing: Vec<Missing>) -> BoxFuture<'static, Vec<Missing>>;
    /// Whether chats find it only after a restart, once it is there, or why it is not.
    fn install(&self, package: &'static Package) -> BoxFuture<'static, Result<bool, String>>;
}

/// pip for the Python that `python` starts, and winget. They print into `logs`.
pub struct SystemInstaller {
    pub logs: PathBuf,
}

impl Installer for SystemInstaller {
    fn here(&self, missing: Vec<Missing>) -> BoxFuture<'static, Vec<Missing>> {
        let logs = self.logs.clone();
        Box::pin(async move { here(missing, &logs).await })
    }

    fn install(&self, package: &'static Package) -> BoxFuture<'static, Result<bool, String>> {
        let logs = self.logs.clone();
        Box::pin(async move {
            let (program, args) = package.command();
            let exe =
                on_path(program).ok_or_else(|| format!("There is no {program} on this device."))?;
            let args: Vec<_> = args.into_iter().map(Into::into).collect();
            let log = logs.join("install.log");
            let ran = tokio::time::timeout(INSTALL_MAX, run_to_log(&exe, &args, &log));
            ran.await
                .map_err(|_| "It takes too long, and goes on by itself.".to_owned())??;
            if package.kind == TripKind::Program {
                // Chats have the folders to look in from when Feresa's programs started.
                return Ok(on_path(package.name).is_none());
            }
            let wanted = vec![(package.kind, package.name.to_owned())];
            if here(wanted, &logs).await.is_empty() {
                return Err("Python still does not find it.".into());
            }
            Ok(false)
        })
    }
}

async fn here(missing: Vec<Missing>, folder: &Path) -> Vec<Missing> {
    let libraries: Vec<&str> = missing
        .iter()
        .filter(|(kind, _)| *kind == TripKind::PythonLibrary)
        .map(|(_, name)| name.as_str())
        .collect();
    let found = match libraries.is_empty() {
        true => None,
        false => libraries_here(&libraries, folder).await,
    };
    let found = found.unwrap_or_default();
    let is_here = |(kind, name): &Missing| match kind {
        TripKind::PythonLibrary => found.lines().any(|it| it == name),
        TripKind::Program => on_path(name).is_some() || from_winget(name),
        _ => false,
    };
    missing.into_iter().filter(is_here).collect()
}

/// Whether winget has put it on the device, where this core's `PATH` from before does not lead.
fn from_winget(name: &str) -> bool {
    let (Some(package), Some(local)) = (
        package(TripKind::Program, name),
        std::env::var_os("LOCALAPPDATA"),
    ) else {
        return false;
    };
    let packages = Path::new(&local).join(r"Microsoft\WinGet\Packages");
    let begins = format!("{}_", package.id);
    std::fs::read_dir(packages)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().starts_with(&begins))
}

/// Asks in `folder`, as Python takes a file beside it for the library of that name.
async fn libraries_here(names: &[&str], folder: &Path) -> Option<String> {
    let mut python = tokio::process::Command::new(on_path("python")?);
    python
        .args(["-c", FIND_LIBRARIES])
        .args(names)
        .current_dir(folder)
        .env_clear()
        .envs(scrubbed_env(std::env::vars_os()))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .creation_flags(CREATE_NO_WINDOW);
    let asked = spawn_alone(&mut python).ok()?.wait_with_output();
    let output = tokio::time::timeout(LOOK_MAX, asked).await.ok()?.ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|folder| ["exe", "cmd"].map(|end| folder.join(format!("{program}.{end}"))))
        // Those in WindowsApps are links that only `symlink_metadata` can look at.
        .find(|file| file.symlink_metadata().is_ok_and(|it| !it.is_dir()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_on_the_list_is_offered() {
        let pillow = package(TripKind::PythonLibrary, "PIL").unwrap();
        assert_eq!(
            pillow.command_line(),
            "python -m pip install --no-input Pillow"
        );
        let jq = package(TripKind::Program, "jq").unwrap();
        assert!(
            jq.command_line()
                .starts_with("winget install --id jqlang.jq --exact")
        );
        for (kind, name) in [
            (TripKind::PythonLibrary, "pil"),
            (TripKind::PythonLibrary, "Pillow"),
            (TripKind::PythonLibrary, "jq"),
            (TripKind::Program, "PIL"),
            (TripKind::Path, "jq"),
            (TripKind::PythonLibrary, "reqeusts"),
        ] {
            assert_eq!(package(kind, name), None, "{name}");
        }
    }
}
