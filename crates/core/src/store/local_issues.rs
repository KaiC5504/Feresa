//! Issues of projects without a GitHub remote. They are kept by the project's folder, so they are
//! there again when a project that was removed from Feresa is added once more.

use feresa_protocol::{GithubClosedAs, GithubLink, ProjectId, TimelineEntry};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalIssue {
    pub number: u32,
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub author: String,
    pub open: bool,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub timeline: Vec<TimelineEntry>,
    /// Where it is on GitHub since the owner posted it there. Its number is not given out again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posted: Option<GithubLink>,
    /// Absent while it is open, and for one closed as done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_as: Option<GithubClosedAs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<u32>,
    /// The description was edited.
    #[serde(default)]
    pub edited: bool,
    /// The titles it had before. Cards in chats, and sessions that were on another device meanwhile,
    /// know an issue by its number and title.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub old_titles: Vec<String>,
}

impl LocalIssue {
    /// Whether it is or was called that.
    pub fn goes_by(&self, title: &str) -> bool {
        self.title == title || self.old_titles.iter().any(|old| old == title)
    }

    pub fn comments(&self) -> u32 {
        let comments = self.timeline.iter();
        let comments = comments.filter(|entry| matches!(entry, TimelineEntry::Comment(_)));
        u32::try_from(comments.count()).unwrap_or(u32::MAX)
    }
}

/// What a project's issues are kept by.
pub fn folder(db: &Connection, project: &ProjectId) -> anyhow::Result<Option<String>> {
    let sql = "SELECT path_key FROM projects WHERE id = ?1";
    Ok(db
        .query_row(sql, [&project.0], |row| row.get(0))
        .optional()?)
}

/// Those not posted to GitHub, newest first.
pub fn list(db: &Connection, project: &ProjectId) -> anyhow::Result<Vec<LocalIssue>> {
    let mut statement = db.prepare_cached(
        "SELECT i.json FROM local_issues i JOIN projects p ON p.path_key = i.path_key
         WHERE p.id = ?1 ORDER BY i.number DESC",
    )?;
    let rows = statement
        .query_map([&project.0], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut issues = Vec::with_capacity(rows.len());
    for json in &rows {
        let issue: LocalIssue = serde_json::from_str(json)?;
        if issue.posted.is_none() {
            issues.push(issue);
        }
    }
    Ok(issues)
}

/// Also one posted to GitHub.
pub fn get(
    db: &Connection,
    project: &ProjectId,
    number: u32,
) -> anyhow::Result<Option<LocalIssue>> {
    let json: Option<String> = db
        .query_row(
            "SELECT i.json FROM local_issues i JOIN projects p ON p.path_key = i.path_key
             WHERE p.id = ?1 AND i.number = ?2",
            params![project.0, number],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json.as_deref().map(serde_json::from_str).transpose()?)
}

/// Keeps it under the folder's next number. `None` when there is no such project.
pub fn insert(
    db: &Connection,
    project: &ProjectId,
    mut issue: LocalIssue,
) -> anyhow::Result<Option<LocalIssue>> {
    let Some(folder) = folder(db, project)? else {
        return Ok(None);
    };
    issue.number = db.query_row(
        "SELECT COALESCE(MAX(number), 0) + 1 FROM local_issues WHERE path_key = ?1",
        [&folder],
        |row| row.get(0),
    )?;
    db.execute(
        "INSERT INTO local_issues (path_key, number, json) VALUES (?1, ?2, ?3)",
        params![folder, issue.number, serde_json::to_string(&issue)?],
    )?;
    Ok(Some(issue))
}

/// Puts a changed issue in the place of the one with its number.
pub fn save(db: &Connection, folder: &str, issue: &LocalIssue) -> anyhow::Result<()> {
    db.execute(
        "UPDATE local_issues SET json = ?3 WHERE path_key = ?1 AND number = ?2",
        params![folder, issue.number, serde_json::to_string(issue)?],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::projects::{self, NewProject};
    use crate::store::testing;

    fn project(db: &Connection, name: &str) -> ProjectId {
        let new = NewProject {
            name: name.into(),
            path: format!(r"C:\{name}"),
            path_key: format!(r"c:\{name}"),
            is_git: false,
            github: None,
        };
        projects::insert(db, new).unwrap().unwrap().id
    }

    fn issue(title: &str) -> LocalIssue {
        LocalIssue {
            number: 0,
            title: title.into(),
            body: String::new(),
            labels: Vec::new(),
            assignees: Vec::new(),
            author: "You".into(),
            open: true,
            created_ms: 1,
            updated_ms: 1,
            ..LocalIssue::default()
        }
    }

    #[test]
    fn a_project_added_again_has_its_issues_still() {
        let db = testing::db();
        let first = project(&db, "app");
        let other = project(&db, "other");
        for title in ["One", "Two"] {
            insert(&db, &first, issue(title)).unwrap().unwrap();
        }
        assert_eq!(insert(&db, &other, issue("A")).unwrap().unwrap().number, 1);
        assert!(projects::remove(&db, &first).unwrap());
        assert!(list(&db, &first).unwrap().is_empty());

        let again = project(&db, "app");
        let titles = |id| -> Vec<String> {
            let issues = list(&db, id).unwrap().into_iter();
            issues.map(|issue| issue.title).collect()
        };
        assert_eq!(titles(&again), ["Two", "One"]);
        assert_eq!(titles(&other), ["A"]);
    }

    #[test]
    fn a_posted_issue_leaves_the_list_and_keeps_its_number() {
        let db = testing::db();
        let project = project(&db, "app");
        let mut first = insert(&db, &project, issue("One")).unwrap().unwrap();
        first.posted = Some(GithubLink {
            kind: feresa_protocol::GithubKind::Issue,
            number: 40,
            title: "One".into(),
            url: "https://github.com/o/app/issues/40".into(),
            state: None,
            head: None,
        });
        let folder = folder(&db, &project).unwrap().unwrap();
        save(&db, &folder, &first).unwrap();
        assert_eq!(get(&db, &project, 1).unwrap(), Some(first));
        assert!(list(&db, &project).unwrap().is_empty());
        let next = insert(&db, &project, issue("Two")).unwrap().unwrap();
        assert_eq!(next.number, 2);
        assert_eq!(get(&db, &project, 2).unwrap(), Some(next));
    }
}
