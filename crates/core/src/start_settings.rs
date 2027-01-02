//! How a project's sessions start: the files its new worktrees get besides what git brings, and
//! the skill the first message from an issue runs through. Also what runs once work is merged.

use feresa_protocol::{AppInstall, ProjectId, RpcError, SetStartSettingsParams, StartSettings};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::landing::{after, install};
use crate::router::bad_request;
use crate::store::prefs as stored;
use crate::{Core, prefs};

const DEFAULT_SKILL: &str = "efficient";
/// Claude Code's own files, which many projects keep out of git.
const DEFAULT_FILES: [&str; 3] = ["CLAUDE.md", "CLAUDE.local.md", ".claude/"];
/// They all go on one command line, which Windows keeps to 32,767 characters.
const MOST_FILES_CHARS: usize = 20_000;

#[derive(Serialize, Deserialize)]
pub struct Kept {
    pub skill: Option<String>,
    /// Named from the project's folder, with `/` between the parts and after a folder.
    pub files: Vec<String>,
    /// The command that runs in the project's folder after a merge.
    #[serde(default)]
    pub after_merge: Option<String>,
    #[serde(default)]
    pub after_merge_about: Option<String>,
    /// The owner's own, which wins over what the project's code names.
    #[serde(default)]
    pub app_install: Option<AppInstall>,
    /// The owner wants no install, also where the code names one.
    #[serde(default)]
    app_install_off: bool,
}

impl Kept {
    /// From the owner; `None` turns it off.
    pub fn set_install(&mut self, install: Option<AppInstall>) {
        self.app_install_off = install.is_none();
        self.app_install = install;
    }

    /// Whether the install the project's code names is the one that holds.
    pub fn leaves_install_to_code(&self) -> bool {
        self.app_install.is_none() && !self.app_install_off
    }
}

/// What the owner set, checked.
pub struct Asked {
    kept: Kept,
    /// Whether `after_merge` was among it.
    command: bool,
    /// Whether `after_merge_about` was.
    about: bool,
    /// Whether `app_install` was.
    install: bool,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            skill: Some(DEFAULT_SKILL.into()),
            files: DEFAULT_FILES.map(str::to_owned).into(),
            after_merge: None,
            after_merge_about: None,
            app_install: None,
            app_install_off: false,
        }
    }
}

fn key(project: &ProjectId) -> String {
    format!("project.start.{}", project.0)
}

pub fn get(db: &Connection, project: &ProjectId) -> anyhow::Result<Kept> {
    Ok(stored::get(db, &key(project))?.unwrap_or_default())
}

pub fn set(db: &Connection, project: &ProjectId, kept: &Kept) -> anyhow::Result<()> {
    stored::set(db, &key(project), kept)
}

pub fn change(db: &Connection, project: &ProjectId, asked: Asked) -> anyhow::Result<()> {
    let Asked {
        mut kept,
        command,
        about,
        install,
    } = asked;
    let before = get(db, project)?;
    if !command {
        kept.after_merge = before.after_merge;
    }
    if !about {
        kept.after_merge_about = before.after_merge_about;
    }
    if kept.after_merge.is_none() {
        kept.after_merge_about = None;
    }
    if install {
        kept.app_install_off = kept.app_install.is_none();
    } else {
        kept.app_install = before.app_install;
        kept.app_install_off = before.app_install_off;
    }
    set(db, project, &kept)
}

pub fn forget(db: &Connection, project: &ProjectId) -> anyhow::Result<()> {
    install::forget(db, project)?;
    after::forget(db, project)?;
    stored::remove(db, &key(project))
}

pub fn shown(db: &Connection, project: &ProjectId) -> anyhow::Result<StartSettings> {
    let Kept {
        skill,
        files,
        after_merge,
        after_merge_about,
        app_install,
        app_install_off: _,
    } = get(db, project)?;
    let commands = prefs::commands(db, project)?;
    let skill_ready = commands
        .iter()
        .any(|command| Some(&command.name) == skill.as_ref());
    Ok(StartSettings {
        skill,
        skill_ready,
        files,
        after_merge,
        after_merge_about,
        app_install,
        app_install_found: false,
    })
}

/// The settings with the install the project's code names, where that one holds.
pub async fn with_found(core: &Core, id: &ProjectId) -> Result<StartSettings, RpcError> {
    let project = core.project(id).await?;
    let id = id.clone();
    let read = core.db(move |db| Ok((shown(db, &id)?, get(db, &id)?)));
    let (mut settings, kept) = read.await?;
    if kept.leaves_install_to_code() {
        match install::known(core, &project, &kept, None).await {
            Ok(found) => {
                settings.app_install_found = found.is_some();
                settings.app_install = found;
            }
            Err(err) => {
                tracing::warn!("looking for how the iPhone app is installed failed: {err:#}")
            }
        }
    }
    Ok(settings)
}

/// `text` run through the project's skill. One the project does not have is left out, as Claude
/// Code would refuse the whole message.
pub fn with_skill(db: &Connection, project: &ProjectId, text: &str) -> anyhow::Result<String> {
    let settings = shown(db, project)?;
    Ok(match settings.skill.filter(|_| settings.skill_ready) {
        Some(skill) => format!("/{skill} {text}"),
        None => text.to_owned(),
    })
}

pub fn checked(params: SetStartSettingsParams) -> Result<Asked, RpcError> {
    let command = params.after_merge.is_some();
    let after_merge = after::checked(&params.after_merge.unwrap_or_default())?;
    let about = params.after_merge_about.is_some();
    let after_merge_about = after::checked_about(&params.after_merge_about.unwrap_or_default())?;
    let install = params.app_install.is_some();
    let app_install = params.app_install.unwrap_or_default();
    let app_install = match after::checked(&app_install.command)? {
        Some(command) => Some(AppInstall {
            command,
            paths: after::checked_paths(&app_install.paths)?,
        }),
        None => None,
    };
    let skill = params.skill;
    if let Some(name) = &skill
        && (name.is_empty() || name.starts_with('/') || name.contains(char::is_whitespace))
    {
        return Err(bad_request(format!("{name:?} is not the name of a skill.")));
    }
    let mut files: Vec<String> = Vec::new();
    for asked in params.files {
        let mut file = inside(&asked)?;
        if asked.ends_with(['/', '\\']) {
            file.push('/');
        }
        if !files.contains(&file) {
            files.push(file);
        }
    }
    if files.iter().map(|file| file.len() + 3).sum::<usize>() > MOST_FILES_CHARS {
        return Err(bad_request(
            "These are too many files to copy. Pick the folder they are in instead.",
        ));
    }
    Ok(Asked {
        kept: Kept {
            skill,
            files,
            after_merge,
            after_merge_about,
            app_install,
            app_install_off: false,
        },
        command,
        about,
        install,
    })
}

/// The path with `/` between its parts, once it is sure to stay inside the project's folder.
pub fn inside(path: &str) -> Result<String, RpcError> {
    let slashed = path.replace('\\', "/");
    let trimmed = slashed.strip_suffix('/').unwrap_or(&slashed);
    let outside = |part: &str| {
        part.is_empty()
            || part == "."
            || part == ".."
            || part.contains(':')
            || part.eq_ignore_ascii_case(".git")
    };
    if trimmed.split('/').any(outside) {
        return Err(bad_request(format!(
            "{path:?} is not a file or folder inside the project."
        )));
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use feresa_protocol::SlashCommand;

    use super::*;
    use crate::store::{
        Store,
        projects::{self, NewProject},
    };

    #[test]
    fn only_what_is_inside_the_project_is_taken() {
        assert_eq!(inside(".claude/").unwrap(), ".claude");
        assert_eq!(inside(r"certs\dev.pem").unwrap(), "certs/dev.pem");
        for outside in [
            "",
            ".",
            "..",
            "../x",
            "a/../../x",
            "/etc",
            r"C:\x",
            ".git",
            ".GIT/config",
            "a//b",
        ] {
            assert!(inside(outside).is_err(), "{outside:?}");
        }
    }

    #[tokio::test]
    async fn a_message_takes_the_skill_only_where_the_project_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("feresa.db"), None).unwrap();
        store
            .call(|db| {
                let new = NewProject {
                    name: "app".into(),
                    path: r"C:\app".into(),
                    path_key: r"c:\app".into(),
                    is_git: true,
                    github: None,
                };
                let id = projects::insert(db, new)?.unwrap().id;
                assert_eq!(with_skill(db, &id, "Go")?, "Go");
                let named = |name: &str| SlashCommand {
                    name: name.into(),
                    description: String::new(),
                };
                let commands = [named("efficient"), named("running-a-slice")];
                prefs::remember_commands(db, &id, &commands, false)?;
                assert_eq!(with_skill(db, &id, "Go")?, "/efficient Go");

                let pick = |skill: Option<&str>| {
                    let skill = skill.map(str::to_owned);
                    set(
                        db,
                        &id,
                        &Kept {
                            skill,
                            files: vec![],
                            ..Kept::default()
                        },
                    )?;
                    with_skill(db, &id, "Go")
                };
                assert_eq!(pick(Some("running-a-slice"))?, "/running-a-slice Go");
                assert_eq!(pick(Some("gone"))?, "Go");
                assert_eq!(pick(None)?, "Go");
                forget(db, &id)?;
                assert_eq!(with_skill(db, &id, "Go")?, "/efficient Go");
                Ok(())
            })
            .await
            .unwrap();
    }
}
