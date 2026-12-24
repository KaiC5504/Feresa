use std::time::Duration;

/// How long phones are kept waiting; tests cannot wait as long.
#[derive(Debug, Clone, Copy)]
pub struct PhoneWaits {
    /// The first Home, for chats that are slow to say what waits in them.
    pub first_home: Duration,
    /// An answer, for the agent to take it.
    pub answer: Duration,
    /// The first try again of a push that did not go; each one after waits twice as long.
    pub push_again: Duration,
    /// Between two looks at a pull request whose checks run.
    pub checks: Duration,
    /// The core's stop, for a session being made to be there. As long as the window's requests get.
    pub making: Duration,
}

impl Default for PhoneWaits {
    fn default() -> PhoneWaits {
        PhoneWaits {
            first_home: Duration::from_secs(3),
            answer: Duration::from_secs(10),
            push_again: Duration::from_secs(5),
            checks: Duration::from_secs(60),
            making: Duration::from_secs(5),
        }
    }
}
