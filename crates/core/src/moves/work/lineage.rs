//! Which branch is which over several devices. Each landing gives the branch an id, its line,
//! which stays with it whatever it is called on each device.

use std::path::Path;

use uuid::Uuid;

use super::settings::{Setting, plan, read};

const LINE: &str = "feresa-line";
/// `<landed as> <name>`: a device where the name was taken calls the branch by another one,
/// which is not to come back as a new name.
const NAMES: &str = "feresa-name";

pub(super) struct Lineage {
    pub(super) line: String,
    /// What the owner calls the branch.
    pub(super) name: String,
}

pub(super) fn is_key(key: &str) -> bool {
    [LINE, NAMES].contains(&key)
}

/// A branch that never landed gets a new line, which only its next landing writes down.
pub(super) async fn of(folder: &Path, branch: &str) -> anyhow::Result<Lineage> {
    let line = line_of(folder, branch).await?;
    let names = read(folder, branch, NAMES).await?;
    let names = names.as_deref().and_then(|names| names.split_once(' '));
    let name = branch.to_owned();
    let line = match (line, names) {
        (Some(line), Some((landed_as, name))) if landed_as == branch => {
            return Ok(Lineage {
                line,
                name: name.to_owned(),
            });
        }
        // `git branch -c` copies the settings too, and the first one keeps the line.
        (Some(line), Some((landed_as, _)))
            if line_of(folder, landed_as).await?.as_ref() == Some(&line) =>
        {
            None
        }
        (line, _) => line,
    };
    Ok(Lineage {
        line: line.unwrap_or_else(|| Uuid::now_v7().to_string()),
        name,
    })
}

pub(super) async fn line_of(repo: &Path, branch: &str) -> anyhow::Result<Option<String>> {
    let line = read(repo, branch, LINE).await?;
    Ok(line.filter(|line| Uuid::parse_str(line).is_ok()))
}

/// `now` is what the branch is called before the landing gives it the name `branch`.
pub(super) async fn settings(
    repo: &Path,
    now: &str,
    branch: &str,
    lineage: &Lineage,
) -> anyhow::Result<Vec<Setting>> {
    let names = format!("{branch} {}", lineage.name);
    plan(repo, now, &[(LINE, &lineage.line), (NAMES, &names)]).await
}
