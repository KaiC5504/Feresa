//! What a phone is told so that its copy of a terminal is as it is now.

use feresa_phone_protocol::{Command, Event, TermLine, TerminalPage};

/// Brings `told`, which is what the phone has, up to `now`.
pub(super) fn since(
    told: &mut Option<TerminalPage>,
    now: TerminalPage,
    thread_id: &str,
) -> Vec<Event> {
    let Some(told) = told
        .as_mut()
        .filter(|told| told.terminal_id == now.terminal_id)
    else {
        *told = Some(now.clone());
        return vec![Event::Terminal {
            thread_id: thread_id.to_owned(),
            page: now,
        }];
    };
    let mut events = Vec::new();
    if let Some((number, from, lines)) = more_lines(told, &now) {
        let took = told.take_lines(number, from, lines.clone());
        debug_assert!(took, "lines were told that do not fit");
        events.push(Event::CommandLines {
            terminal_id: now.terminal_id.clone(),
            number,
            from,
            lines,
        });
    }
    let folder = (told.folder != now.folder)
        .then(|| now.folder.clone())
        .flatten();
    let other = other_commands(told, &now);
    if folder.is_some() || other.is_some() {
        // Without other commands, none come after the last one.
        let last = now.commands.last().map(|command| command.number);
        let (after, commands) = other.unwrap_or((last, Vec::new()));
        told.take_commands(after, commands.clone());
        if folder.is_some() {
            told.folder.clone_from(&folder);
        }
        events.push(Event::Commands {
            terminal_id: now.terminal_id.clone(),
            after,
            commands,
            folder,
        });
    }
    if told.screen != now.screen {
        told.screen.clone_from(&now.screen);
        events.push(Event::TerminalScreen {
            terminal_id: now.terminal_id,
            screen: now.screen,
        });
    }
    events
}

/// The lines that differ of the command that runs, when they and nothing else of it do.
fn more_lines(told: &TerminalPage, now: &TerminalPage) -> Option<(u64, u32, Vec<TermLine>)> {
    let (had, has) = (told.commands.last()?, now.commands.last()?);
    if had == has || !is_same_but_lines(had, has) {
        return None;
    }
    let lines_of = |command: &Command, at: u32| -> Option<TermLine> {
        let at = at.checked_sub(command.cut)?;
        command.lines.get(at as usize).cloned()
    };
    let end = has.cut + has.lines.len() as u32;
    let from = (has.cut..end)
        .find(|&at| lines_of(had, at) != lines_of(has, at))
        .unwrap_or(end);
    let lines = has.lines[(from - has.cut) as usize..].to_vec();
    let mut after = TerminalPage {
        commands: vec![had.clone()],
        ..TerminalPage::default()
    };
    let fits = after.take_lines(has.number, from, lines.clone()) && after.commands[0] == *has;
    fits.then_some((has.number, from, lines))
}

fn is_same_but_lines(had: &Command, has: &Command) -> bool {
    (had.number, &had.text, had.started_ms) == (has.number, &has.text, has.started_ms)
        && (had.ended_ms, had.exit_code, &had.page) == (has.ended_ms, has.exit_code, &has.page)
}

/// The commands from the first that differs on, and the one before them.
fn other_commands(told: &TerminalPage, now: &TerminalPage) -> Option<(Option<u64>, Vec<Command>)> {
    // The phone may keep some that are too old for a whole page.
    let first = now.commands.first().map_or(0, |command| command.number);
    let too_old = |command: &&Command| !now.commands.is_empty() && command.number < first;
    let had: Vec<&Command> = told.commands.iter().skip_while(too_old).collect();
    let same = had
        .iter()
        .zip(&now.commands)
        .take_while(|(had, has)| *had == has)
        .count();
    if same == had.len() && same == now.commands.len() {
        return None;
    }
    let after = same.checked_sub(1).map(|at| now.commands[at].number);
    Some((after, now.commands[same..].to_vec()))
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::{MOST_LINES, TermRun, TerminalScreen};

    use super::*;

    fn lines(of: std::ops::Range<usize>) -> Vec<TermLine> {
        let line = |at: usize| TermLine {
            runs: vec![TermRun {
                text: at.to_string(),
                ..TermRun::default()
            }],
        };
        of.map(line).collect()
    }

    fn command(number: u64, cut: usize, end: usize) -> Command {
        Command {
            number,
            cut: cut as u32,
            lines: lines(cut..end),
            ..Command::default()
        }
    }

    fn page(commands: Vec<Command>) -> TerminalPage {
        TerminalPage {
            terminal_id: "t".into(),
            commands,
            ..TerminalPage::default()
        }
    }

    /// The phone's own way with the events.
    fn apply(phone: &mut TerminalPage, events: &[Event]) {
        for event in events.iter().cloned() {
            match event {
                Event::Terminal { page, .. } => *phone = page,
                Event::Commands {
                    after,
                    commands,
                    folder,
                    ..
                } => {
                    phone.take_commands(after, commands);
                    phone.folder = folder.or(phone.folder.take());
                }
                Event::CommandLines {
                    number,
                    from,
                    lines,
                    ..
                } => assert!(phone.take_lines(number, from, lines)),
                Event::TerminalScreen { screen, .. } => phone.screen = screen,
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn the_phone_ends_up_with_what_there_is() {
        let mut ended = command(2, 0, 3);
        ended.ended_ms = Some(9);
        let mut moved = page(vec![ended.clone()]);
        moved.folder = Some("there".into());
        let mut full = page(vec![ended.clone()]);
        full.folder = Some("there".into());
        full.screen = Some(TerminalScreen::default());
        let mut back = full.clone();
        back.screen = None;
        let steps = [
            (page(vec![command(1, 0, 2)]), "Terminal"),
            (page(vec![command(1, 0, 2)]), ""),
            (page(vec![command(1, 0, 5)]), "CommandLines"),
            (page(vec![command(1, 0, 4)]), "CommandLines"),
            (page(vec![command(1, 40, 40 + MOST_LINES)]), "Commands"),
            (page(vec![command(1, 90, 90 + MOST_LINES)]), "CommandLines"),
            (page(vec![command(1, 0, 1), command(2, 0, 1)]), "Commands"),
            (
                page(vec![command(1, 0, 1), command(2, 0, 2)]),
                "CommandLines",
            ),
            (page(vec![command(1, 0, 1), ended.clone()]), "Commands"),
            (page(vec![ended]), ""),
            (moved, "Commands"),
            (full, "TerminalScreen"),
            (back, "TerminalScreen"),
            (page(vec![]), "Commands"),
        ];
        let (mut told, mut phone) = (None, TerminalPage::default());
        for (at, (now, kinds)) in steps.into_iter().enumerate() {
            let events = since(&mut told, now.clone(), "chat");
            let kind = |event: &Event| {
                let said = format!("{event:?}");
                said.split(' ').next().unwrap().to_owned()
            };
            let got: Vec<String> = events.iter().map(kind).collect();
            assert_eq!(got.join(" "), kinds, "step {at}");
            apply(&mut phone, &events);
            assert_eq!(told.as_ref(), Some(&phone), "step {at}");
            let kept = phone.commands.len() - now.commands.len();
            assert_eq!(phone.commands[kept..], now.commands, "step {at}");
            assert_eq!(phone.screen, now.screen, "step {at}");
        }
    }
}
