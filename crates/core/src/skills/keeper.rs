//! Lets a skill be approved only once the owner showed that it is them. On the owner's PC it runs in a service with
//! full rights (`service.rs`), as its file holds the PIN's hash and the lock's list is an administrator's to change:
//! whoever asks is taken for a stranger.

use std::fs;
use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use feresa_protocol::{SkillPin, SkillProof};
use ring::{digest, pbkdf2};
use serde::{Deserialize, Serialize};

use crate::instance::new_token;
use crate::moves::wire::hex;

const KEPT: &str = "kept.json";
pub(super) const PIN_LENGTH: std::ops::RangeInclusive<usize> = 6..=64;
/// So many wrong PINs cost nothing.
const FREE_TRIES: u32 = 3;
const MINUTE_MS: i64 = 60_000;
/// How long no PIN is taken after the last free try, after the next wrong one, and after every later one.
const WAITS_MS: [i64; 3] = [5 * MINUTE_MS, 15 * MINUTE_MS, 60 * MINUTE_MS];
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

#[derive(Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum Ask {
    State,
    Choose {
        proof: SkillProof,
        /// The new one.
        pin: Option<SkillPin>,
        /// The one until now.
        current: Option<SkillPin>,
        /// From who had it set up, for the first choice after that.
        key: Option<String>,
    },
    Approve {
        #[serde(flatten)]
        skill: Skill,
        pin: Option<SkillPin>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    /// The copy the owner was shown; the lock computes its fingerprint once more.
    pub folder: PathBuf,
    pub fingerprint: String,
    /// Later changes to its files need no new approval.
    pub own: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "said", rename_all = "snake_case")]
pub enum Said {
    State {
        proof: Option<SkillProof>,
        locked_until_ms: Option<i64>,
    },
    Done,
    Denied(Denied),
}

/// Why nothing was approved or changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Denied {
    NotSetUp,
    PinMissing,
    /// The new one is too short or too long.
    PinUnfit,
    PinWrong {
        tries_left: u32,
    },
    Locked {
        for_ms: i64,
    },
    /// The owner said no at the Windows prompt.
    Declined,
    FilesChanged,
    Failed {
        message: String,
    },
}

impl From<io::Error> for Denied {
    fn from(err: io::Error) -> Self {
        Denied::Failed {
            message: err.to_string(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    /// The hash of the key that the first choice has to come with, until it was made.
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    proof: Option<SkillProof>,
    #[serde(default)]
    pin: Option<Hashed>,
    /// Wrong PINs since the last right one.
    #[serde(default)]
    wrong: u32,
    #[serde(default)]
    locked_until_ms: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct Hashed {
    salt: String,
    hash: Vec<u8>,
    rounds: NonZeroU32,
}

impl Hashed {
    fn new(pin: &SkillPin) -> io::Result<Self> {
        let salt = new_token().map_err(io::Error::other)?;
        let mut hash = vec![0; digest::SHA256_OUTPUT_LEN];
        let with = pbkdf2::PBKDF2_HMAC_SHA256;
        pbkdf2::derive(with, ROUNDS, salt.as_bytes(), pin.0.as_bytes(), &mut hash);
        Ok(Self {
            salt,
            hash,
            rounds: ROUNDS,
        })
    }

    fn is(&self, pin: &SkillPin) -> bool {
        let with = pbkdf2::PBKDF2_HMAC_SHA256;
        pbkdf2::verify(
            with,
            self.rounds,
            self.salt.as_bytes(),
            pin.0.as_bytes(),
            &self.hash,
        )
        .is_ok()
    }
}

/// Puts the skill on the lock's list, once its files are found to be the ones with its fingerprint.
pub type Approve = fn(script: &Path, skill: &Skill) -> Result<(), Denied>;

pub struct Keeper {
    /// Where only it can read and write.
    private: PathBuf,
    script: PathBuf,
    approve: Approve,
}

impl Keeper {
    pub fn new(private: PathBuf, script: PathBuf, approve: Approve) -> Self {
        Self {
            private,
            script,
            approve,
        }
    }

    /// Forgets the PIN and the choice. The next one is taken only with the key that has this hash.
    pub fn begin(private: &Path, key_hash: &str) -> io::Result<()> {
        let kept = Kept {
            key: Some(key_hash.to_owned()),
            ..Kept::default()
        };
        save(private, &kept)
    }

    /// Takes one at a time: a second try beside this one would not be counted.
    pub fn answer(&mut self, ask: Ask, now_ms: i64) -> Said {
        let done = match ask {
            Ask::State => match self.kept() {
                Ok(kept) => {
                    return Said::State {
                        proof: kept.proof,
                        locked_until_ms: kept.locked_until_ms.filter(|until| *until > now_ms),
                    };
                }
                Err(denied) => Err(denied),
            },
            Ask::Choose {
                proof,
                pin,
                current,
                key,
            } => self.choose(proof, pin, current, key, now_ms),
            Ask::Approve { skill, pin } => self.approve(&skill, pin, now_ms),
        };
        done.map_or_else(Said::Denied, |()| Said::Done)
    }

    fn choose(
        &self,
        proof: SkillProof,
        pin: Option<SkillPin>,
        current: Option<SkillPin>,
        key: Option<String>,
        now_ms: i64,
    ) -> Result<(), Denied> {
        let pin = match proof {
            SkillProof::Pin => Some(pin.ok_or(Denied::PinMissing)?),
            SkillProof::Button => None,
        };
        if pin.as_ref().is_some_and(|pin| !is_fit(pin)) {
            return Err(Denied::PinUnfit);
        }
        let mut kept = self.kept()?;
        if kept.proof.is_some() {
            self.prove(&mut kept, current, now_ms)?;
        } else {
            let hash = key.map(|key| hash_of(&key));
            if hash.is_none() || hash != kept.key {
                return Err(Denied::NotSetUp);
            }
        }
        let pin = pin.as_ref().map(Hashed::new).transpose()?;
        let kept = Kept {
            proof: Some(proof),
            pin,
            ..Kept::default()
        };
        Ok(save(&self.private, &kept)?)
    }

    fn approve(&self, skill: &Skill, pin: Option<SkillPin>, now_ms: i64) -> Result<(), Denied> {
        self.prove(&mut self.kept()?, pin, now_ms)?;
        (self.approve)(&self.script, skill)
    }

    /// Whether whoever asks gave what the owner chose to be asked for.
    fn prove(&self, kept: &mut Kept, pin: Option<SkillPin>, now_ms: i64) -> Result<(), Denied> {
        match kept.proof {
            None => return Err(Denied::NotSetUp),
            Some(SkillProof::Button) => return Ok(()),
            Some(SkillProof::Pin) => {}
        }
        if let Some(until) = kept.locked_until_ms.filter(|until| *until > now_ms) {
            return Err(Denied::Locked {
                for_ms: until - now_ms,
            });
        }
        let pin = pin.ok_or(Denied::PinMissing)?;
        // Counted before it is looked at, so that no try goes uncounted when this is cut off.
        kept.wrong += 1;
        let wait = (kept.wrong as usize)
            .checked_sub(FREE_TRIES as usize)
            .map(|late| WAITS_MS[late.min(WAITS_MS.len() - 1)]);
        kept.locked_until_ms = wait.map(|ms| now_ms + ms);
        save(&self.private, kept)?;
        // Never a text of any length for the hash to work through.
        if is_fit(&pin) && kept.pin.as_ref().is_some_and(|real| real.is(&pin)) {
            (kept.wrong, kept.locked_until_ms) = (0, None);
            save(&self.private, kept)?;
            return Ok(());
        }
        Err(match wait {
            Some(for_ms) => Denied::Locked { for_ms },
            None => Denied::PinWrong {
                tries_left: FREE_TRIES - kept.wrong,
            },
        })
    }

    fn kept(&self) -> Result<Kept, Denied> {
        match fs::read(self.private.join(KEPT)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|err| io::Error::from(err).into()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Kept::default()),
            Err(err) => Err(err.into()),
        }
    }
}

/// In one step, so that a cut off one leaves the file as it was.
fn save(private: &Path, kept: &Kept) -> io::Result<()> {
    let new = private.join("kept.new");
    fs::write(&new, serde_json::to_vec(kept)?)?;
    fs::rename(new, private.join(KEPT))
}

pub(super) fn is_fit(pin: &SkillPin) -> bool {
    PIN_LENGTH.contains(&pin.0.chars().count())
}

pub(super) fn hash_of(key: &str) -> String {
    hex(digest::digest(&digest::SHA256, key.as_bytes()).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "the key";
    const NOW: i64 = 1_000_000;

    fn pin(text: &str) -> Option<SkillPin> {
        Some(SkillPin(text.into()))
    }

    fn choose(proof: SkillProof, new: &str, current: &str, key: Option<&str>) -> Ask {
        Ask::Choose {
            proof,
            pin: pin(new).filter(|_| proof == SkillProof::Pin),
            current: pin(current).filter(|pin| !pin.0.is_empty()),
            key: key.map(str::to_owned),
        }
    }

    fn approve(pin: Option<SkillPin>) -> Ask {
        let skill = Skill {
            name: "pdf-tables".into(),
            folder: "files".into(),
            fingerprint: "ab".into(),
            own: false,
        };
        Ask::Approve { skill, pin }
    }

    fn keeper(private: &Path) -> Keeper {
        Keeper::new(private.into(), "pin.ps1".into(), |_, _| Ok(()))
    }

    fn set_up(private: &Path, proof: SkillProof) -> Keeper {
        Keeper::begin(private, &hash_of(KEY)).unwrap();
        let mut keeper = keeper(private);
        let first = choose(proof, "moon-comet", "", Some(KEY));
        assert_eq!(keeper.answer(first, NOW), Said::Done);
        keeper
    }

    #[test]
    fn the_first_choice_needs_the_key_of_the_setup() {
        let dir = tempfile::tempdir().unwrap();
        let mut keeper = keeper(dir.path());
        let not_set_up = Said::Denied(Denied::NotSetUp);
        let button = |key| choose(SkillProof::Button, "", "", key);
        assert_eq!(keeper.answer(button(None), NOW), not_set_up);
        assert_eq!(keeper.answer(approve(None), NOW), not_set_up);

        Keeper::begin(dir.path(), &hash_of(KEY)).unwrap();
        let hash = hash_of(KEY);
        for key in [None, Some("another"), Some(hash.as_str())] {
            assert_eq!(keeper.answer(button(key), NOW), not_set_up);
        }
        assert_eq!(keeper.answer(approve(None), NOW), not_set_up);
        assert_eq!(keeper.answer(button(Some(KEY)), NOW), Said::Done);
        assert_eq!(keeper.answer(approve(None), NOW), Said::Done);
    }

    #[test]
    fn nothing_changes_without_the_pin() {
        let dir = tempfile::tempdir().unwrap();
        let mut keeper = set_up(dir.path(), SkillProof::Pin);
        let missing = Said::Denied(Denied::PinMissing);
        assert_eq!(keeper.answer(approve(None), NOW), missing);
        // The key was for the first choice alone.
        let button = choose(SkillProof::Button, "", "", Some(KEY));
        assert_eq!(keeper.answer(button, NOW), missing);
        let wrong = choose(SkillProof::Pin, "another-pin", "not-the-pin", None);
        let left = Said::Denied(Denied::PinWrong { tries_left: 2 });
        assert_eq!(keeper.answer(wrong, NOW), left);
        assert_eq!(keeper.answer(approve(pin("moon-comet")), NOW), Said::Done);

        let right = choose(SkillProof::Pin, "another-pin", "moon-comet", None);
        assert_eq!(keeper.answer(right, NOW), Said::Done);
        assert_eq!(keeper.answer(approve(pin("moon-comet")), NOW), left);
        assert_eq!(keeper.answer(approve(pin("another-pin")), NOW), Said::Done);
        let kept = fs::read_to_string(dir.path().join(KEPT)).unwrap();
        assert!(!kept.contains("another-pin"));
    }

    #[test]
    fn wrong_pins_lock_it_for_longer_and_longer_also_over_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        drop(set_up(dir.path(), SkillProof::Pin));
        let wrong = |now| keeper(dir.path()).answer(approve(pin("not-the-pin")), now);
        let right = |now| keeper(dir.path()).answer(approve(pin("moon-comet")), now);
        let locked = |for_ms| Said::Denied(Denied::Locked { for_ms });
        for tries_left in [2, 1] {
            assert_eq!(wrong(NOW), Said::Denied(Denied::PinWrong { tries_left }));
        }
        let mut now = NOW;
        for wait in [WAITS_MS[0], WAITS_MS[1], WAITS_MS[2], WAITS_MS[2]] {
            assert_eq!(wrong(now), locked(wait));
            assert_eq!(right(now + wait - 1), locked(1));
            let state = keeper(dir.path()).answer(Ask::State, now);
            let locked_until_ms = Some(now + wait);
            let proof = Some(SkillProof::Pin);
            assert_eq!(
                state,
                Said::State {
                    proof,
                    locked_until_ms
                }
            );
            now += wait;
        }
        assert_eq!(right(now), Said::Done);
        assert_eq!(wrong(now), Said::Denied(Denied::PinWrong { tries_left: 2 }));
    }

    #[test]
    fn a_file_that_cannot_be_read_approves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut keeper = set_up(dir.path(), SkillProof::Button);
        fs::write(dir.path().join(KEPT), "{").unwrap();
        let said = keeper.answer(approve(None), NOW);
        assert!(
            matches!(said, Said::Denied(Denied::Failed { .. })),
            "{said:?}"
        );
    }
}
