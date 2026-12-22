//! Which branch is which over several devices. Each landing gives the branch an id, its line,
//! which stays with it whatever it is called on each device.

use uuid::Uuid;

use super::settings::{Setting, Settings};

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
pub(super) fn of(settings: &Settings, branch: &str) -> anyhow::Result<Lineage> {
    let line = line_of(settings, branch)?;
    let names = settings.get(branch, NAMES)?;
    let names = names.and_then(|names| names.split_once(' '));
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
            if line_of(settings, landed_as)?.as_ref() == Some(&line) =>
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

pub(super) fn line_of(settings: &Settings, branch: &str) -> anyhow::Result<Option<String>> {
    let line = settings.get(branch, LINE)?;
    let line = line.filter(|line| Uuid::parse_str(line).is_ok());
    Ok(line.map(str::to_owned))
}

/// `now` is what the branch is called before the landing gives it the name `branch`.
pub(super) fn plan(
    settings: &Settings,
    now: &str,
    branch: &str,
    lineage: &Lineage,
) -> anyhow::Result<Vec<Setting>> {
    let names = format!("{branch} {}", lineage.name);
    settings.plan(now, &[(LINE, &lineage.line), (NAMES, &names)])
}
