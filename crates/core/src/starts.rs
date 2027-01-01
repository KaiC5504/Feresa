//! Sessions given a worktree at the same time share what they can: those of one repository go by
//! one fetch, and many files are copied for one session after another, as together they only
//! fight over the disk. Each step is told to the windows and its time logged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use feresa_protocol::MakingStep;

use crate::git::Hooks;
use crate::lock;

/// A row of starts that goes on for longer fetches again.
const FETCH_LASTS: Duration = Duration::from_secs(60);
/// So few files wait for no other session's.
const FEW_FILES: usize = 200;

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
    /// Names it in the log.
    name: String,
    /// What may run as its files are checked out.
    pub(crate) hooks: Hooks,
}

/// Logs how long its step took.
pub(crate) struct Turn<'a> {
    _turn: Option<tokio::sync::MutexGuard<'a, ()>>,
    start: &'a Start,
    step: MakingStep,
    began: Instant,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.start.log(&self.step, self.began);
    }
}

impl Turn<'_> {
    /// Tells the step again after another one within its turn, whose time is not its own.
    pub(crate) fn goes_on(&mut self) {
        (self.start.tell)(self.step.clone());
        self.began = Instant::now();
    }
}

impl Starts {
    pub(crate) fn begin(&self, repo: &Path, name: String, tell: Tell) -> Start {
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
            name,
            hooks: Hooks::Off,
        }
    }
}

impl Start {
    pub(crate) fn with_hooks(self, hooks: Hooks) -> Self {
        Self { hooks, ..self }
    }

    #[cfg(test)]
    pub(crate) fn alone() -> Self {
        Starts::default().begin(Path::new(""), String::new(), Box::new(|_| {}))
    }

    fn log(&self, step: &MakingStep, began: Instant) {
        tracing::info!("{}: {step:?} took {:?}", self.name, began.elapsed());
    }

    pub(crate) async fn fetch<T>(&self, fetch: impl Future<Output = T>) -> T {
        (self.tell)(MakingStep::Fetching);
        let began = Instant::now();
        let fetched = fetch.await;
        self.log(&MakingStep::Fetching, began);
        fetched
    }

    /// Runs `fetch` unless another start of the repository, one this one overlaps with, just did.
    pub(crate) async fn fetch_once(&self, fetch: impl Future<Output = ()>) {
        let mut fetched = self.repo.fetched.lock().await;
        if fetched.is_some_and(|at| at.elapsed() < FETCH_LASTS) {
            return;
        }
        *fetched = Some(Instant::now());
        self.fetch(fetch).await;
    }

    /// The turn to pick a free branch name and add its worktree.
    pub(crate) async fn adding(&self) -> Turn<'_> {
        let turn = self.repo.adding.lock().await;
        self.turn(Some(turn), MakingStep::Adding)
    }

    pub(crate) async fn copying(&self, files: usize) -> Turn<'_> {
        let turn = match files {
            0..FEW_FILES => None,
            _ => Some(self.copying.lock().await),
        };
        let files = files.try_into().unwrap_or(u32::MAX);
        self.turn(turn, MakingStep::Copying { files })
    }

    fn turn<'a>(
        &'a self,
        turn: Option<tokio::sync::MutexGuard<'a, ()>>,
        step: MakingStep,
    ) -> Turn<'a> {
        (self.tell)(step.clone());
        Turn {
            _turn: turn,
            start: self,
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
        let begin = |repo: &str| starts.begin(Path::new(repo), repo.to_owned(), Box::new(|_| {}));
        let fetches = AtomicUsize::new(0);
        let fetch = async |start: &Start| {
            let one = async {
                tokio::task::yield_now().await;
                fetches.fetch_add(1, Ordering::SeqCst);
            };
            start.fetch_once(one).await;
            fetches.load(Ordering::SeqCst)
        };

        let (first, second) = (begin("app"), begin("app"));
        assert_eq!(tokio::join!(fetch(&first), fetch(&second)), (1, 1));
        assert_eq!(fetch(&begin("other")).await, 2);
        drop(first);
        let third = begin("app");
        assert_eq!(fetch(&third).await, 2);
        drop((second, third));
        assert_eq!(fetch(&begin("app")).await, 3);
    }

    #[tokio::test]
    async fn only_many_files_wait_for_another_sessions() {
        let starts = Starts::default();
        let begin = |repo: &str| starts.begin(Path::new(repo), repo.to_owned(), Box::new(|_| {}));
        let (big, small, bigger) = (begin("big"), begin("small"), begin("bigger"));
        let copying = big.copying(16_000).await;
        drop(small.copying(1).await);
        let mut waits = Box::pin(bigger.copying(FEW_FILES));
        assert!(futures_util::poll!(&mut waits).is_pending());
        drop(copying);
        waits.await;
    }
}
