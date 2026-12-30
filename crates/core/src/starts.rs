//! Sessions given a worktree at the same time share what they can: those of one repository go by
//! one fetch, and files are copied for one session after another, as together they only fight
//! over the disk. Each step is told to the windows and its time logged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use feresa_protocol::MakingStep;

use crate::lock;

/// A row of starts that goes on for longer fetches again.
const FETCH_LASTS: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct Starts {
    repos: Mutex<HashMap<PathBuf, Weak<Repo>>>,
    copying: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Default)]
struct Repo {
    /// When the last fetch began, whether it succeeded or not.
    fetched: tokio::sync::Mutex<Option<Instant>>,
    adding: tokio::sync::Mutex<()>,
}

type Tell = Box<dyn Fn(MakingStep) + Send + Sync>;

/// One session being given a worktree, for as long as it is held.
pub(crate) struct Start {
    repo: Arc<Repo>,
    copying: Arc<tokio::sync::Mutex<()>>,
    tell: Tell,
}

/// Logs how long its step took.
pub(crate) struct Turn<'a> {
    _turn: tokio::sync::MutexGuard<'a, ()>,
    step: MakingStep,
    began: Instant,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        tracing::info!("{:?} took {:?}", self.step, self.began.elapsed());
    }
}

impl Starts {
    pub(crate) fn begin(&self, repo: &Path, tell: Tell) -> Start {
        let mut repos = lock(&self.repos);
        repos.retain(|_, shared| shared.strong_count() > 0);
        let shared = repos.get(repo).and_then(Weak::upgrade);
        let shared = shared.unwrap_or_else(|| {
            let new = Arc::default();
            repos.insert(repo.to_path_buf(), Arc::downgrade(&new));
            new
        });
        Start {
            repo: shared,
            copying: self.copying.clone(),
            tell,
        }
    }
}

impl Start {
    #[cfg(test)]
    pub(crate) fn alone() -> Self {
        Starts::default().begin(Path::new(""), Box::new(|_| {}))
    }

    pub(crate) fn fetching(&self) {
        (self.tell)(MakingStep::Fetching);
    }

    /// Runs `fetch` unless another start of the repository, one this one overlaps with, just did.
    pub(crate) async fn fetch_once(&self, fetch: impl Future<Output = ()>) {
        let mut fetched = self.repo.fetched.lock().await;
        if fetched.is_some_and(|at| at.elapsed() < FETCH_LASTS) {
            return;
        }
        self.fetching();
        let began = Instant::now();
        *fetched = Some(began);
        fetch.await;
        tracing::info!("Fetching took {:?}", began.elapsed());
    }

    /// The turn to pick a free branch name and add its worktree.
    pub(crate) async fn adding(&self) -> Turn<'_> {
        self.turn(&self.repo.adding, MakingStep::Adding).await
    }

    pub(crate) async fn copying(&self, files: usize) -> Turn<'_> {
        let files = files.try_into().unwrap_or(u32::MAX);
        self.turn(&self.copying, MakingStep::Copying { files })
            .await
    }

    async fn turn<'a>(&self, of: &'a tokio::sync::Mutex<()>, step: MakingStep) -> Turn<'a> {
        let turn = of.lock().await;
        (self.tell)(step.clone());
        Turn {
            _turn: turn,
            step,
            began: Instant::now(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn starts_that_overlap_share_one_fetch() {
        let starts = Starts::default();
        let begin = |repo: &str| starts.begin(Path::new(repo), Box::new(|_| {}));
        let fetches = AtomicUsize::new(0);
        let fetch = async |start: &Start| {
            let one = async {
                fetches.fetch_add(1, Ordering::SeqCst);
            };
            start.fetch_once(one).await;
            fetches.load(Ordering::SeqCst)
        };

        let first = begin("app");
        assert_eq!(fetch(&first).await, 1);
        let second = begin("app");
        assert_eq!(fetch(&second).await, 1);
        assert_eq!(fetch(&begin("other")).await, 2);
        drop(first);
        let third = begin("app");
        assert_eq!(fetch(&third).await, 2);
        drop((second, third));
        assert_eq!(fetch(&begin("app")).await, 3);
    }
}
