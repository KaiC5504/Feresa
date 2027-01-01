//! Where else in its project a file or folder is that commands did not find.

use std::collections::HashMap;
use std::path::Path;

use feresa_protocol::{TripId, TripKind};
use ignore::WalkBuilder;

use crate::store::trips::Kept;

/// A name that more folders have than this, such as `mod.rs`, says nothing.
const MOST_PLACES: usize = 3;
/// A project with more than this is not looked through to its end.
const MOST_ENTRIES: usize = 50_000;
/// Left out also where no `.gitignore` names them.
const MADE: [&str; 6] = [".git", "node_modules", "target", "dist", "build", ".venv"];

/// By entry, the folders that have one of its name. Without those that cannot be told.
pub(super) fn of(trips: &[Kept]) -> HashMap<TripId, Vec<String>> {
    let mut by_folder: HashMap<&str, Vec<&Kept>> = HashMap::new();
    for trip in trips.iter().filter(|trip| trip.kind == TripKind::Path) {
        if let Some(project) = &trip.project {
            by_folder.entry(&project.folder).or_default().push(trip);
        }
    }
    let mut places = HashMap::new();
    for (folder, trips) in by_folder {
        let names: Vec<&str> = trips.iter().map(|trip| last(&trip.name)).collect();
        for (trip, found) in trips.iter().zip(look(Path::new(folder), &names)) {
            if let Some(found) = found {
                places.insert(trip.id.clone(), found);
            }
        }
    }
    places
}

fn last(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

fn look(root: &Path, names: &[&str]) -> Vec<Option<Vec<String>>> {
    let mut found = look_in(root, names, true);
    let is_missed = |found: &Option<Vec<String>>| found.as_ref().is_some_and(Vec::is_empty);
    let missed: Vec<usize> = (0..names.len())
        .filter(|at| is_missed(&found[*at]))
        .collect();
    if !missed.is_empty() {
        // Such as an `.env`, which git ignores and worktrees do not get.
        let names: Vec<&str> = missed.iter().map(|at| names[*at]).collect();
        for (at, places) in missed.into_iter().zip(look_in(root, &names, false)) {
            found[at] = places;
        }
    }
    found
}

fn look_in(root: &Path, names: &[&str], without_ignored: bool) -> Vec<Option<Vec<String>>> {
    let mut found = vec![Vec::new(); names.len()];
    let mut walk = WalkBuilder::new(root);
    walk.standard_filters(without_ignored);
    walk.hidden(false).filter_entry(|entry| {
        let name = entry.file_name().to_str();
        !name.is_some_and(|name| MADE.contains(&name))
    });
    let mut looked = 0;
    for entry in walk.build().flatten().filter(|entry| entry.depth() > 0) {
        looked += 1;
        if looked > MOST_ENTRIES {
            return vec![None; names.len()];
        }
        for (name, places) in names.iter().zip(&mut found) {
            if !entry.file_name().eq_ignore_ascii_case(name) {
                continue;
            }
            let parent = entry.path().parent().unwrap_or(root);
            let parent = parent.strip_prefix(root).unwrap_or(parent);
            places.push(parent.to_string_lossy().replace('\\', "/"));
        }
    }
    let told = |mut places: Vec<String>| {
        places.sort_by_key(|place| (place.matches('/').count(), place.clone()));
        (places.len() <= MOST_PLACES).then_some(places)
    };
    found.into_iter().map(told).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_same_name_elsewhere_is_told_but_not_what_was_made_or_is_everywhere() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for file in [
            "apps/desktop/package.json",
            "node_modules/solid/package.json",
            "docs/old/plan.md",
            "plan.md",
            "a/mod.rs",
            "b/mod.rs",
            "c/mod.rs",
            "d/mod.rs",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        fs::write(root.join(".ignore"), ".env").unwrap();
        fs::write(root.join("docs/.env"), "").unwrap();
        let names = [
            "package.json",
            "plan.md",
            "mod.rs",
            "gone.md",
            "old",
            ".env",
        ];
        let found = look(root, &names);
        let places = |names: &[&str]| Some(names.iter().map(|it| (*it).to_owned()).collect());
        assert_eq!(
            found,
            [
                places(&["apps/desktop"]),
                places(&["", "docs/old"]),
                None,
                places(&[]),
                places(&["docs"]),
                places(&["docs"]),
            ]
        );
    }
}
