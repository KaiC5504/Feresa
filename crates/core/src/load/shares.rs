//! Which chats the load comes from, so that only those are asked to do less.

use std::collections::HashMap;

use feresa_protocol::{SessionId, ThreadId};

/// How much a new reading counts against the ones before it. At a reading every 2 s a build still
/// counts for some seconds after it ended, which is when its chat can be told.
const NEW: f32 = 0.2;
/// A chat using less of the PC than this, in percent, is never the cause.
const LEAST: f32 = 5.0;

/// What a chat's processes use, in percent of the whole PC.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Use {
    pub cpu: f32,
    pub ram: f32,
}

#[derive(Debug, Default)]
pub(super) struct Shares(HashMap<ThreadId, Use>);

impl Shares {
    pub fn take(&mut self, uses: HashMap<ThreadId, Use>) {
        let before = std::mem::take(&mut self.0);
        let blend = |old: f32, new: f32| old + (new - old) * NEW;
        self.0 = uses
            .into_iter()
            .map(|(chat, now)| {
                let share = before.get(&chat).map_or(now, |old| Use {
                    cpu: blend(old.cpu, now.cpu),
                    ram: blend(old.ram, now.ram),
                });
                (chat, share)
            })
            .collect();
    }

    /// The chat's share, when it is the one using most or uses at least half as much.
    pub fn heavy(&self, chat: &ThreadId, of: impl Fn(&Use) -> f32) -> Option<f32> {
        let most = self.0.values().map(&of).fold(0.0, f32::max);
        self.0
            .get(chat)
            .map(of)
            .filter(|share| *share >= LEAST && *share >= most / 2.0)
    }
}

/// What a session's folders take of a drive, when they are the largest there or at least half as
/// large, and no less than a hundredth of the drive.
pub(super) fn large<'a>(
    session: &SessionId,
    uses: impl Iterator<Item = (&'a SessionId, u64)>,
    total: u64,
) -> Option<u64> {
    let uses: HashMap<&SessionId, u64> = uses.collect();
    let most = uses.values().copied().max()?;
    let own = *uses.get(session)?;
    (own >= most / 2 && own >= total / 100 && own > 0).then_some(own)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heavy(cpu: &[f32]) -> Vec<bool> {
        let chat = |n: usize| ThreadId(n.to_string());
        let mut shares = Shares::default();
        let uses = cpu.iter().enumerate();
        shares.take(
            uses.map(|(n, &cpu)| (chat(n), Use { cpu, ram: 0.0 }))
                .collect(),
        );
        (0..cpu.len())
            .map(|n| shares.heavy(&chat(n), |share| share.cpu).is_some())
            .collect()
    }

    #[test]
    fn the_heaviest_chat_and_those_near_it_are_the_cause() {
        assert_eq!(heavy(&[70.0, 20.0, 1.0]), [true, false, false]);
        assert_eq!(heavy(&[40.0, 30.0, 10.0]), [true, true, false]);
        assert_eq!(heavy(&[16.0; 6]), [true; 6]);
    }

    #[test]
    fn no_chat_is_the_cause_when_something_else_is() {
        assert_eq!(heavy(&[4.0, 1.0]), [false, false]);
        assert_eq!(heavy(&[]), [] as [bool; 0]);
    }

    #[test]
    fn the_sessions_with_the_largest_folders_fill_a_drive() {
        let id = |n: usize| SessionId(n.to_string());
        let large_ones = |bytes: &[u64]| -> Vec<bool> {
            let ids: Vec<SessionId> = (0..bytes.len()).map(id).collect();
            ids.iter()
                .map(|own| large(own, ids.iter().zip(bytes.iter().copied()), 1000).is_some())
                .collect()
        };
        assert_eq!(large_ones(&[300, 150, 149, 0]), [true, true, false, false]);
        assert_eq!(large_ones(&[9, 9]), [false, false]);
        assert_eq!(large_ones(&[10]), [true]);
    }

    #[test]
    fn a_build_that_just_ended_still_counts_and_soon_does_not() {
        let chat = ThreadId("a".into());
        let mut shares = Shares::default();
        let mut take = |cpu: f32| {
            shares.take(HashMap::from([(chat.clone(), Use { cpu, ram: 0.0 })]));
            shares.heavy(&chat, |share| share.cpu).is_some()
        };
        assert!(take(90.0));
        assert!(take(0.0));
        assert!((0..30).any(|_| !take(0.0)));
    }
}
