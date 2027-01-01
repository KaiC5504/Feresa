use feresa_phone_protocol::{Group, HomeSession};

/// Tells the newer of two copies of a session; `None` from a Feresa that does not say. Handing it
/// over raises the number on the device it leaves, which then counts as it did before: the one it
/// went to may not have said yet that it runs there.
pub fn epoch(session: &HomeSession) -> Option<u64> {
    let left = u64::from(session.moved_to.is_some());
    session.epoch.map(|epoch| epoch.saturating_sub(left))
}

/// Groups in their order; in the first the one that has waited longest leads, in the others
/// the newest.
pub fn sort(sessions: &mut [HomeSession]) {
    sessions.sort_by_cached_key(|session| {
        let time = match session.group {
            Group::NeedsYou => session
                .waiting()
                .map(|ask| ask.at_ms)
                .min()
                .unwrap_or(session.at_ms),
            _ => session.at_ms.saturating_neg(),
        };
        (session.group, time, session.session_id.clone())
    });
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::{Ask, AskKind, AskState, Mark};

    use super::*;

    fn session(id: &str, group: Group, at_ms: i64, asks: &[(i64, AskState)]) -> HomeSession {
        let asks = asks
            .iter()
            .map(|(at_ms, state)| Ask {
                session_id: id.into(),
                thread_id: "t".into(),
                item_id: "i".into(),
                session_title: String::new(),
                project: String::new(),
                at_ms: *at_ms,
                state: *state,
                kind: AskKind::Unknown,
            })
            .collect();
        HomeSession {
            session_id: id.into(),
            thread_id: "t".into(),
            title: String::new(),
            project: String::new(),
            group,
            mark: Mark::Idle,
            line: None,
            asks,
            at_ms,
            ..HomeSession::default()
        }
    }

    #[test]
    fn the_longest_wait_leads_and_the_rest_are_newest_first() {
        use AskState::{Allowed, Pending};
        let mut home = [
            session("quiet", Group::Quiet, 99, &[]),
            session("old work", Group::Working, 1, &[]),
            session("waits since 5", Group::NeedsYou, 90, &[(5, Pending)]),
            session("new work", Group::Working, 2, &[]),
            session(
                "waits since 3",
                Group::NeedsYou,
                95,
                &[(1, Allowed), (3, Pending)],
            ),
            session("unread", Group::Unread, 50, &[]),
        ];
        sort(&mut home);
        let order: Vec<&str> = home.iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(
            order,
            [
                "waits since 3",
                "waits since 5",
                "new work",
                "old work",
                "unread",
                "quiet"
            ]
        );
    }
}
