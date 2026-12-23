//! A session's programs in words for Claude. What Feresa does not know is always said.

use feresa_protocol::{Program, ProgramEnd, ProgramInside, ProgramKind, ProgramStopped, Programs};

const UNSEEN: &str = "Not followed, so not listed: programs that left this session's group, such as services and apps opened through Windows, and what the owner's terminals run.";
/// The most programs inside one command that are named.
const INSIDE: usize = 12;

pub(super) fn listed(now: &Programs, at_ms: i64) -> String {
    let (ended, running): (Vec<_>, Vec<_>) = now.programs.iter().partition(|it| it.ended.is_some());
    let mut lines = Vec::new();
    if !now.unsure.is_empty() {
        lines.push("Feresa cannot tell everything, so what is missing here may still run:".into());
        lines.extend(now.unsure.iter().map(|why| format!("- {why}")));
    }
    if !running.is_empty() {
        lines.push("Running:".into());
        for it in running {
            lines.push(format!("- {}", program(it, at_ms)));
            lines.extend(inside(it));
        }
    } else if now.unsure.is_empty() {
        lines.push("Nothing this session's commands started is running.".into());
    }
    if !ended.is_empty() {
        lines.push("Ended:".into());
        lines.extend(ended.iter().map(|it| format!("- {}", program(it, at_ms))));
    }
    lines.push(UNSEEN.into());
    lines.join("\n")
}

fn program(it: &Program, at_ms: i64) -> String {
    let mut line = format!("{}: {}", it.id.0, it.name);
    if let Some(command) = &it.command {
        line += &format!(" (`{command}`)");
    }
    if let Some(device) = &it.device {
        line += &format!(", on {device}");
    }
    if it.kind == ProgramKind::Background {
        line += &match &it.from {
            Some(from) => format!(", left in the background by \"{from}\""),
            None => ", in the background; Feresa did not see which command started it".into(),
        };
    }
    match it.ended {
        Some(ProgramEnd { at_ms: end, code }) => {
            line += &match code {
                Some(code) => format!(", exit code {code}"),
                None => ", exit code not known".into(),
            };
            let (ran, ago) = (time(end - it.started_ms), time(at_ms - end));
            line += &format!(", ran {ran}, ended {ago} ago");
        }
        None => {
            line += &format!(", for {}", time(at_ms - it.started_ms));
            line += &uses(it.cpu, it.ram);
        }
    }
    line
}

fn inside(it: &Program) -> Vec<String> {
    let itself = |inside: &ProgramInside| Some(inside.pid) == it.pid;
    if it.inside.iter().all(itself) {
        return Vec::new();
    }
    let named = it.inside.iter().take(INSIDE);
    let mut lines: Vec<_> = named
        .map(|it| format!("  - {}: {}{}", it.id.0, it.name, uses(it.cpu, it.ram)))
        .collect();
    if let Some(more) = it.inside.len().checked_sub(INSIDE + 1) {
        lines.push(format!("  - and {} more", more + 1));
    }
    lines
}

fn uses(cpu: Option<f32>, ram: u64) -> String {
    let cpu = cpu.map(|cpu| format!(", CPU {cpu}%")).unwrap_or_default();
    format!("{cpu}, RAM {} MB", ram >> 20)
}

fn time(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

/// An error unless Feresa saw all of it end.
pub(super) fn stopped(went: &ProgramStopped) -> Result<String, String> {
    let name = &went.name;
    if went.left.is_empty() {
        return Ok(match went.ended {
            0 => format!("{name} had ended already. Nothing of it runs."),
            1 => format!("{name} has ended. Feresa saw it end."),
            n => format!("{name} has ended. Feresa saw all {n} of its programs end."),
        });
    }
    let left = went.left.iter().map(|it| {
        let id = it.pid.map(|pid| format!(" ({pid})")).unwrap_or_default();
        format!("- {}{id}: {}", it.name, it.why)
    });
    Err(format!(
        "{name} is not known to have ended. Left:\n{}\nDo not say it was stopped.",
        left.collect::<Vec<_>>().join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use feresa_protocol::{ProgramId, ProgramLeft};

    use super::*;

    fn server() -> Program {
        let inside = |pid: u32, name: &str| ProgramInside {
            id: ProgramId(pid.to_string()),
            pid,
            name: name.into(),
            cpu: Some(1.5),
            ram: 20 << 20,
        };
        Program {
            id: ProgramId("10".into()),
            pid: Some(10),
            device: None,
            kind: ProgramKind::Command,
            name: "Start the server".into(),
            command: Some("npm run dev".into()),
            title: Some("Start the server".into()),
            from: None,
            item_id: None,
            started_ms: 0,
            ended: None,
            cpu: Some(3.0),
            ram: 40 << 20,
            inside: vec![inside(10, "npm run dev"), inside(11, "node vite")],
        }
    }

    #[test]
    fn the_list_says_what_runs_what_ended_and_what_it_cannot_see() {
        let ended = Program {
            id: ProgramId("9".into()),
            kind: ProgramKind::Background,
            command: None,
            from: Some("Try it".into()),
            ended: Some(ProgramEnd {
                at_ms: 61_000,
                code: Some(3),
            }),
            ..server()
        };
        let mut now = Programs {
            programs: vec![ended, server()],
            unsure: vec![],
        };
        assert_eq!(
            listed(&now, 65_000),
            format!(
                "Running:\n\
                 - 10: Start the server (`npm run dev`), for 1 min 5 s, CPU 3%, RAM 40 MB\n  \
                   - 10: npm run dev, CPU 1.5%, RAM 20 MB\n  \
                   - 11: node vite, CPU 1.5%, RAM 20 MB\n\
                 Ended:\n\
                 - 9: Start the server, left in the background by \"Try it\", exit code 3, ran 1 min 1 s, ended 4 s ago\n\
                 {UNSEEN}"
            )
        );
        now = Programs::default();
        assert!(listed(&now, 0).starts_with("Nothing this session's commands started is running."));
        now.unsure.push("Why.".into());
        let text = listed(&now, 0);
        assert!(text.starts_with("Feresa cannot tell everything"), "{text}");
        assert!(!text.contains("Nothing"), "{text}");
    }

    #[test]
    fn only_a_stop_with_nothing_left_is_told_as_one() {
        let mut went = ProgramStopped {
            name: "x".into(),
            ended: 2,
            left: vec![],
        };
        assert!(stopped(&went).unwrap().contains("saw all 2"));
        went.left.push(ProgramLeft {
            name: "y".into(),
            pid: Some(7),
            why: "Refused.".into(),
        });
        let text = stopped(&went).unwrap_err();
        assert!(text.contains("- y (7): Refused."), "{text}");
    }
}
