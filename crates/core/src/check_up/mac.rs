//! The Mac that the simulators run on. No Feresa runs there, so it is asked over SSH.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::CheckLine;
use tokio::time::timeout;

use super::{ENOUGH_FREE, GB, TOO_LONG, fine, problem, unknown, with};
use crate::Core;

/// What the owner's SSH settings call it.
const HOST: &str = "mac";
/// With the time a Mac takes to wake up.
const LIMIT: Duration = Duration::from_secs(60);
const TRIES: u32 = 3;
const SCRIPT: &str = include_str!("mac.sh");

pub(super) async fn is_known(core: &Core) -> bool {
    let hosts = core.ssh.hosts().await;
    hosts.is_ok_and(|all| all.iter().any(|it| it == HOST))
}

/// `None` when it does not answer: it is asleep, off or on another network.
pub(super) async fn check(core: &Arc<Core>) -> Option<Vec<CheckLine>> {
    let asking = async {
        let mut tries = 1;
        loop {
            let said = core.ssh.run(HOST, SCRIPT).await;
            match &said {
                Ok(it) if it.status.code() == Some(255) && tries < TRIES && wakes(&it.stderr) => {
                    tries += 1;
                }
                _ => return said,
            }
        }
    };
    let said = match timeout(LIMIT, asking).await {
        Ok(Ok(said)) => said,
        Ok(Err(err)) => {
            tracing::warn!("cannot start ssh for the Mac: {err}");
            return Some(vec![unknown("The Mac", "This PC could not start ssh.")]);
        }
        Err(_) => return Some(vec![unknown("The Mac", TOO_LONG)]),
    };
    if said.status.success() {
        return Some(read(&String::from_utf8_lossy(&said.stdout)));
    }
    let why = String::from_utf8_lossy(&said.stderr).to_lowercase();
    if why.contains("permission denied") || why.contains("host key") {
        let shut = problem(
            "Sign-in",
            "The Mac did not let this PC in",
            "Put this PC's SSH key on it, and try it with",
        );
        return Some(vec![with(shut, "ssh mac")]);
    }
    if said.status.code() == Some(255) {
        return None;
    }
    tracing::warn!("the checks on the Mac failed: {why}");
    Some(vec![unknown("The Mac", super::NO_ANSWER)])
}

/// A Mac asleep wakes from being asked, and answers the next time.
fn wakes(said: &[u8]) -> bool {
    let said = String::from_utf8_lossy(said).to_lowercase();
    ["timed out", "reset", "closed"]
        .iter()
        .any(|it| said.contains(it))
}

/// The lines of what `mac.sh` says, each a name and its value.
fn read(said: &str) -> Vec<CheckLine> {
    let said: HashMap<&str, &str> = said
        .lines()
        .filter_map(|line| line.trim().split_once('='))
        .collect();
    let of = |name: &str| said.get(name).copied().filter(|it| !it.is_empty());
    let mut lines = Vec::new();

    lines.push(match (of("xcode"), of("set_up")) {
        (None, _) => problem(
            "Xcode",
            "Xcode is missing",
            "Install it from the App Store.",
        ),
        (Some(_), Some("no")) => with(
            problem(
                "Xcode",
                "Xcode is not set up",
                "Finish that on the Mac with",
            ),
            "sudo xcodebuild -runFirstLaunch",
        ),
        (Some(version), Some(_)) => fine("Xcode", version),
        (Some(_), None) => unknown("Xcode", "It did not say whether it is set up."),
    });
    lines.push(match (of("git"), of("xcode"), of("set_up")) {
        (Some(version), ..) => fine("Git", version),
        // Apple's git refuses to run until Xcode's licence is accepted.
        (None, Some(_), Some("no")) => unknown("Git", "It does not run until Xcode is set up."),
        (None, ..) => with(
            problem(
                "Git",
                "Git is missing",
                "It comes with Apple's command line tools. Get them with",
            ),
            "xcode-select --install",
        ),
    });
    lines.push(match of("runner") {
        Some("yes") => fine("Builds", "Set up"),
        Some(_) => problem(
            "Builds",
            "It is not set up for builds",
            "Feresa's simulator needs the file ~/.mac-dev/bin/mac-run there.",
        ),
        None => unknown("Builds", super::NO_ANSWER),
    });
    let free = of("free").and_then(|it| it.parse::<u64>().ok());
    lines.push(match free.map(|kb| kb * 1024) {
        Some(free) if free < ENOUGH_FREE => problem(
            "Disk",
            format!("Only {} GB free", free / GB),
            "Free up some space. Builds and simulators take a lot of it.",
        ),
        Some(free) => fine("Disk", format!("{} GB free", free / GB)),
        None => unknown("Disk", super::NO_ANSWER),
    });
    lines.push(match (of("power"), of("sleep"), of("runner")) {
        (Some("battery"), _, _) => problem(
            "Sleep",
            "It runs on battery",
            "Plug it in. Below 30 % it takes no builds.",
        ),
        (_, Some("0"), _) => fine("Sleep", "Never while plugged in"),
        // `mac-run` keeps it awake for as long as a command runs.
        (_, Some(_), Some("yes")) => fine("Sleep", "Kept awake while it works"),
        (_, Some(minutes), _) => problem(
            "Sleep",
            format!("It goes to sleep after {minutes} minutes"),
            "Turn that off in System Settings, under Energy.",
        ),
        (_, None, _) => unknown("Sleep", "It did not say when it goes to sleep."),
    });
    lines
}

#[cfg(test)]
mod tests {
    use feresa_protocol::CheckUpState::{self, Fine, Problem, Unknown};

    use super::*;

    fn states(said: &str) -> Vec<(String, CheckUpState)> {
        let lines = read(said).into_iter();
        lines.map(|it| (it.says, it.state)).collect()
    }

    #[test]
    fn a_mac_that_is_ready_has_no_problem() {
        let ready =
            "runner=yes\nxcode=26.2\nset_up=yes\ngit=2.50.1\nfree=203693856\nsleep=1\npower=ac\n";
        let lines = states(ready);
        assert!(lines.iter().all(|(_, state)| *state == Fine), "{lines:?}");
        assert_eq!(lines[3].0, "194 GB free");
    }

    #[test]
    fn what_is_wrong_with_a_mac_is_told_and_what_it_leaves_out_is_unknown() {
        let new = "runner=no\nxcode=\nset_up=no\ngit=\nfree=1048576\nsleep=10\npower=ac\n";
        let lines = states(new);
        assert!(
            lines.iter().all(|(_, state)| *state == Problem),
            "{lines:?}"
        );
        assert_eq!(lines[4].0, "It goes to sleep after 10 minutes");
        let waits = ("Git could not be checked".into(), Unknown);
        assert!(states("xcode=27.2\nset_up=no\ngit=\n").contains(&waits));
        assert!(states("power=battery\n").contains(&("It runs on battery".into(), Problem)));
        assert_eq!(
            states("")
                .iter()
                .filter(|(_, state)| *state == Unknown)
                .count(),
            3
        );
    }
}
