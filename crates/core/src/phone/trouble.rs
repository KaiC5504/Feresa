//! Why a paired phone cannot be notified now, for the window and for the phone itself.

use std::sync::Arc;

use feresa_phone_protocol::{NotifyLeave, NotifyTrouble, PushSetup};
use feresa_protocol as window;

use super::tell::RETRY_LAST_OWED;
use super::{Known, Phones, State};
use crate::Core;

/// Pushes in a row that did not reach Apple before that is worth telling: a PC that wakes up
/// takes a moment to be on the internet.
const MISSES: u32 = 3;

/// `None` when notifications arrive. What the owner chose comes first, then what they must mend
/// here, then what they must mend on the phone.
fn why(
    setup: &PushSetup,
    has_key: bool,
    key_refused: bool,
    apple_away: bool,
) -> Option<NotifyTrouble> {
    // A phone that has not said a thing yet did not switch them off.
    if !setup.notify && *setup != PushSetup::default() {
        return Some(NotifyTrouble::SwitchedOff);
    }
    if !has_key {
        return Some(NotifyTrouble::NoKey);
    }
    if key_refused {
        return Some(NotifyTrouble::KeyRefused);
    }
    match setup.leave {
        Some(NotifyLeave::Denied) => return Some(NotifyTrouble::Denied),
        Some(NotifyLeave::NotAsked) => return Some(NotifyTrouble::NotAsked),
        Some(NotifyLeave::Allowed | NotifyLeave::Unknown) | None => {}
    }
    if setup.device_token.is_none() {
        return Some(NotifyTrouble::NoToken);
    }
    apple_away.then_some(NotifyTrouble::AppleAway)
}

/// As the window is told it.
pub(super) fn shown(trouble: NotifyTrouble) -> Option<window::NotifyTrouble> {
    Some(match trouble {
        NotifyTrouble::SwitchedOff => window::NotifyTrouble::SwitchedOff,
        NotifyTrouble::NoKey => window::NotifyTrouble::NoKey,
        NotifyTrouble::KeyRefused => window::NotifyTrouble::KeyRefused,
        NotifyTrouble::Denied => window::NotifyTrouble::Denied,
        NotifyTrouble::NotAsked => window::NotifyTrouble::NotAsked,
        NotifyTrouble::NoToken => window::NotifyTrouble::NoToken,
        NotifyTrouble::AppleAway => window::NotifyTrouble::AppleAway,
        // Only read from a newer device, never made here.
        NotifyTrouble::Unknown => return None,
    })
}

impl State {
    pub(super) fn trouble(&self, known: &Known, has_key: bool) -> Option<NotifyTrouble> {
        if !known.is_paired() {
            return None;
        }
        let refused = self.push_problem.is_some();
        why(&known.phone.push, has_key, refused, known.misses_apple())
    }
}

impl Known {
    fn misses_apple(&self) -> bool {
        self.missed >= MISSES
    }
}

impl Phones {
    /// Why this phone cannot be notified now; `None` when it can.
    pub(super) fn trouble(&self, id: &str) -> Option<NotifyTrouble> {
        let has_key = self.has_apple_key();
        let state = self.lock();
        let known = state.phones.iter().find(|known| known.phone.id == id)?;
        state.trouble(known, has_key)
    }

    pub(super) fn has_apple_key(&self) -> bool {
        self.secrets()
            .is_some_and(|secrets| secrets.apple().is_some())
    }

    /// A push to this phone did not reach Apple.
    pub(super) async fn missed_apple(&self, core: &Arc<Core>, id: &str, why: &str) {
        let missed = {
            let mut state = self.lock();
            let Some(known) = state.paired(id) else {
                return;
            };
            known.missed = known.missed.saturating_add(1);
            known.missed
        };
        if missed > MISSES {
            tracing::debug!("a push did not go: {why}");
            return;
        }
        tracing::warn!("a push did not go: {why}");
        if missed == MISSES {
            let (looking, id) = (core.clone(), id.to_owned());
            self.spawn(async move { looking.phones.look_for_apple(&looking, &id).await });
            self.announce(core).await;
        }
    }

    pub(super) async fn reached_apple(&self, core: &Arc<Core>, id: &str) {
        let was_away = {
            let mut state = self.lock();
            let Some(known) = state.paired(id) else {
                return;
            };
            let was_away = known.misses_apple();
            known.missed = 0;
            was_away
        };
        if was_away {
            tracing::info!("Apple's push service is reached again");
            self.announce(core).await;
        }
    }

    /// Asks until Apple answers, since there may be no push left whose success would say so.
    async fn look_for_apple(&self, core: &Arc<Core>, id: &str) {
        let mut pause = core.config.phone_waits.push_again;
        loop {
            tokio::time::sleep(pause).await;
            let away = {
                let mut state = self.lock();
                let known = state.paired(id).filter(|known| known.misses_apple());
                known.map(|known| known.phone.app.apple)
            };
            let Some(service) = away else {
                return;
            };
            if self.apple().answers(service).await {
                return self.reached_apple(core, id).await;
            }
            pause = (pause * 2).min(RETRY_LAST_OWED);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_thing_to_mend_is_named() {
        let fine = PushSetup {
            device_token: Some("de".into()),
            notify: true,
            leave: Some(NotifyLeave::Allowed),
            ..PushSetup::default()
        };
        let with = |leave| PushSetup {
            leave: Some(leave),
            ..fine.clone()
        };
        let off = PushSetup {
            notify: false,
            ..with(NotifyLeave::Denied)
        };
        let no_token = PushSetup {
            device_token: None,
            ..fine.clone()
        };
        let old = PushSetup {
            leave: None,
            ..fine.clone()
        };
        let silent = PushSetup::default();
        use NotifyTrouble::*;
        // Whether there is a key, whether Apple refused it, and whether Apple is away.
        for (setup, has_key, refused, away, trouble) in [
            (&fine, true, false, false, None),
            (&old, true, false, false, None),
            (&with(NotifyLeave::Unknown), true, false, false, None),
            (&off, false, true, true, Some(SwitchedOff)),
            (&fine, false, false, false, Some(NoKey)),
            (&silent, false, false, false, Some(NoKey)),
            (
                &with(NotifyLeave::Denied),
                true,
                true,
                true,
                Some(KeyRefused),
            ),
            (&with(NotifyLeave::Denied), true, false, true, Some(Denied)),
            (
                &with(NotifyLeave::NotAsked),
                true,
                false,
                true,
                Some(NotAsked),
            ),
            (&no_token, true, false, true, Some(NoToken)),
            (&silent, true, false, false, Some(NoToken)),
            (&fine, true, false, true, Some(AppleAway)),
        ] {
            assert_eq!(why(setup, has_key, refused, away), trouble, "{setup:?}");
        }
    }
}
