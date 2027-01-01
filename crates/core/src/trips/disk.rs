//! Looks for the missing files themselves, on a disk that can have to wake or be away.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_protocol::{TripId, TripKind};
use futures_util::future::join_all;

use super::install::LOOK_MAX;
use super::places;
use crate::store::trips::Kept;
use crate::{git, lock, worktrees};

/// The places that did not answer in time and still have not. Each holds on to a thread, so none
/// is asked again meanwhile.
#[derive(Default)]
pub(super) struct Slow(Arc<Mutex<HashSet<PathBuf>>>);

impl Slow {
    /// What `work` finds in `place`, or `None` when that takes too long.
    async fn look<T: Send + 'static>(
        &self,
        place: &Path,
        limit: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        if lock(&self.0).contains(place) {
            return None;
        }
        let mut looking = tokio::task::spawn_blocking(work);
        if let Ok(found) = tokio::time::timeout(limit, &mut looking).await {
            return found.ok();
        }
        tracing::info!("{} does not answer in time", place.display());
        let (slow, place) = (self.0.clone(), place.to_path_buf());
        lock(&slow).insert(place.clone());
        tokio::spawn(async move {
            let _ = looking.await;
            lock(&slow).remove(&place);
        });
        None
    }

    /// Those of the missing files and folders that are there by now.
    pub(super) async fn there(&self, kept: &[Kept]) -> HashSet<TripId> {
        let paths = kept.iter().filter(|trip| trip.kind == TripKind::Path);
        let mut by_folder: HashMap<(PathBuf, bool), Vec<&Kept>> = HashMap::new();
        for trip in paths {
            let folder = match &trip.project {
                Some(project) => &project.folder,
                None => &trip.name,
            };
            let place = (folder.into(), trip.in_worktree);
            by_folder.entry(place).or_default().push(trip);
        }
        let looks = by_folder
            .into_iter()
            .map(|((folder, in_worktree), trips)| async move {
                let names = trips.iter().map(|trip| trip.name.clone()).collect();
                let there = self.names_there(&folder, in_worktree, names).await;
                let found = trips.into_iter().zip(there.unwrap_or_default());
                found
                    .filter(|(_, is_there)| *is_there)
                    .map(|(trip, _)| trip.id.clone())
                    .collect::<Vec<_>>()
            });
        join_all(looks).await.into_iter().flatten().collect()
    }

    /// `None` when nobody can tell.
    async fn names_there(
        &self,
        folder: &Path,
        in_worktree: bool,
        names: Vec<String>,
    ) -> Option<Vec<bool>> {
        let root = folder.to_path_buf();
        if in_worktree {
            // Git would wait for a disk that sleeps too, and nobody would know of it.
            let awake = root.clone();
            self.look(folder, LOOK_MAX, move || awake.exists()).await?;
            let asked = git::with_limit(LOOK_MAX, in_new_worktrees(folder, &names));
            match tokio::time::timeout(LOOK_MAX, asked).await.ok()? {
                Ok(Some(there)) => return Some(there),
                Ok(None) => {}
                Err(err) => {
                    tracing::info!("what new worktrees get is not known: {err:#}");
                    return None;
                }
            }
        }
        // A name from its root on takes the place of the folder.
        let look = move || names.iter().map(|it| root.join(it).exists()).collect();
        self.look(folder, LOOK_MAX, look).await
    }

    /// By entry, the folders of its project that have one of its name.
    pub(super) async fn places(&self, kept: &[Kept]) -> HashMap<TripId, Vec<String>> {
        let mut by_folder: HashMap<&str, Vec<Kept>> = HashMap::new();
        for trip in kept.iter().filter(|trip| trip.kind == TripKind::Path) {
            if let Some(project) = &trip.project {
                let trips = by_folder.entry(&project.folder).or_default();
                trips.push(trip.clone());
            }
        }
        let looks = by_folder.into_iter().map(|(folder, trips)| {
            let folder = Path::new(folder);
            self.look(folder, LOOK_MAX, move || places::of(&trips))
        });
        let found = join_all(looks).await;
        found.into_iter().flatten().flatten().collect()
    }
}

/// Whether a new worktree of the project has each of these, which is only what git keeps. `None`
/// where there is no git.
async fn in_new_worktrees(folder: &Path, names: &[String]) -> anyhow::Result<Option<Vec<bool>>> {
    let Some(base) = worktrees::known_base(folder).await? else {
        return Ok(None);
    };
    // With the folders, which are trees to git.
    let args = ["ls-tree", "-r", "-t", "-z", "--name-only", &base];
    let listed = git::run(folder, &args).await?;
    let mut there = vec![false; names.len()];
    for file in listed.split(|byte| *byte == 0) {
        for (name, is_there) in names.iter().zip(&mut there) {
            let name = name.trim_end_matches('/');
            *is_there |= file.eq_ignore_ascii_case(name.as_bytes());
        }
    }
    Ok(Some(there))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[tokio::test]
    async fn a_place_without_an_answer_holds_nothing_up_and_is_asked_once() {
        let slow = Slow::default();
        let (away, soon) = (Path::new("E:/away"), Duration::from_millis(20));
        let (wakes, asleep) = mpsc::channel::<()>();
        let looked = slow.look(away, soon, move || asleep.recv().is_ok()).await;
        assert_eq!(looked, None);

        let again = slow.look(away, LOOK_MAX, || panic!("asked twice"));
        assert_eq!(again.await, None::<()>);
        let other = slow.look(Path::new("D:/here"), LOOK_MAX, || 1).await;
        assert_eq!(other, Some(1));

        wakes.send(()).unwrap();
        feresa_testing::until("it is asked again", || lock(&slow.0).is_empty()).await;
        assert_eq!(slow.look(away, LOOK_MAX, || 2).await, Some(2));
    }
}
