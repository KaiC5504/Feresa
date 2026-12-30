use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{Event, MAX_FRAME, PcFrame, TermRun, encode};

use super::super::hook::MARK_END;
use super::super::{Scrollback, following};
use super::*;

/// PowerShell 7 with its hook in a console of 60 by 20, as the console sent it.
const POWERSHELL: &str = include_str!("powershell.vt");

/// Output that no reading survives.
pub(super) const BREAKS: &str = "\u{f0000}";

fn recorded_nonce() -> &'static str {
    let first = POWERSHELL.split(MARK).nth(1).unwrap();
    first.split(';').nth(1).unwrap()
}

fn starts(ms: i64, text: &str) -> String {
    format!("{MARK}C;word;{ms};{}{MARK_END}", BASE64.encode(text))
}

fn reads(ms: i64) -> String {
    format!("{MARK}B;word;{ms};{}{MARK_END}", BASE64.encode("D:\\it"))
}

fn ends(ms: i64, code: i32) -> String {
    hook::ended("word", code, ms)
}

fn reading() -> Reading {
    Reading::new("word".into(), (40, 10))
}

fn page(reading: &mut Reading) -> TerminalPage {
    reading.page("t", true)
}

fn said(command: &Command) -> Vec<String> {
    command.lines.iter().map(cells::text).collect()
}

fn of(output: &str) -> Vec<String> {
    let mut reading = reading();
    reading.take(&(starts(1, "it") + output));
    said(&page(&mut reading).commands[0])
}

#[test]
fn a_recorded_shell_reads_as_its_commands() {
    let mut whole = Reading::new(recorded_nonce().into(), (60, 20));
    whole.take(POWERSHELL);
    let page = page(&mut whole);
    assert_eq!(page.screen, None);
    assert!(page.folder.unwrap().starts_with("C:\\Users\\"));

    let numbers: Vec<String> = (1..=30).map(|n| n.to_string()).collect();
    let numbers: Vec<&str> = numbers.iter().map(String::as_str).collect();
    let (red, yellow) = ("x".repeat(200), "y".repeat(60));
    let wanted: [(&str, i32, &[&str]); 14] = [
        ("echo one; cmd /c exit 3", 3, &["one"]),
        ("Get-Item nothere", 1, &["Get-Item: "]),
        ("cmd /c 'exit 3'; Get-Item nothere", 1, &["Get-Item: "]),
        ("cmd /c exit 3", 3, &[]),
        (
            "1..3 | % { Write-Host -NoNewline \"`rstep $_\"; Start-Sleep -m 50 }; ''",
            0,
            &["step 3"],
        ),
        (
            "Write-Host -ForegroundColor Red ('x' * 200); 'y' * 60; 'é中😀'",
            0,
            &[&red, &yellow, "é中😀"],
        ),
        ("if (1) {\n'a'\n}", 0, &["a"]),
        ("1..30", 0, &numbers),
        (
            "'open http://localhost:5173/ now'; Write-Host -NoNewline 'no end'",
            0,
            &["open http://localhost:5173/ now", "no end"],
        ),
        ("cls", 0, &[]),
        ("function prompt { \"new $? $LASTEXITCODE> \" }", 0, &[]),
        ("cmd /c exit 5", 5, &[]),
        ("'last' ; $?", 0, &["last", "True"]),
        ("exit 4", 4, &[]),
    ];
    assert_eq!(page.commands.len(), wanted.len());
    let mut before = 0;
    for (command, (text, code, lines)) in page.commands.iter().zip(wanted) {
        assert_eq!(command.text.replace('\r', ""), text);
        assert_eq!(command.exit_code, Some(code), "{text}");
        assert!(command.ended_ms.unwrap() >= command.started_ms, "{text}");
        assert!(command.number > before, "{text}");
        before = command.number;
        let said = said(command);
        if text.contains("nothere") {
            assert!(said[0].starts_with(lines[0]), "{said:?}");
            assert!(said[0].ends_with("nothere' because it does not exist."));
        } else {
            assert_eq!(said, lines, "{text}");
        }
    }
    assert_eq!(page.commands[5].lines[0].runs[0].color, Some(0xef_2929));
    let served = page.commands[8].page.as_deref();
    assert_eq!(served, Some("http://localhost:5173/"));

    let mut bits = Reading::new(recorded_nonce().into(), (60, 20));
    for c in POWERSHELL.chars() {
        bits.take(c.encode_utf8(&mut [0; 4]));
    }
    assert_eq!(bits.page("t", true).commands, page.commands);
}

#[test]
fn a_command_that_runs_shows_as_it_grows() {
    let mut reading = reading();
    assert_eq!(page(&mut reading).screen, None, "an empty screen shows");
    reading.take("Loading the profile\r\n");
    assert!(page(&mut reading).screen.is_some());
    reading.take(&(reads(5) + "PS> build\r\n" + &starts(10, "build") + "10 %"));
    let now = page(&mut reading);
    assert_eq!((now.screen, now.folder.as_deref()), (None, Some("D:\\it")));
    assert_eq!(said(&now.commands[0]), ["10 %"]);
    assert_eq!(
        (now.commands[0].number, now.commands[0].ended_ms),
        (10, None)
    );
    reading.take("\r100 %\r\n\r\n");
    assert_eq!(said(&page(&mut reading).commands[0]), ["100 %"]);
    // Neither a mark without the word nor a mark of another shell ends it.
    reading.take("\x1b]133;D;0\x07\x1b]133;D;0;other;11;\x07done");
    reading.take(&format!("\r\n{MARK}A;word;12;{MARK_END}PS> "));
    let now = page(&mut reading);
    assert_eq!(said(&now.commands[0]), ["100 %", "", "done"]);
    assert_eq!(now.commands[0].ended_ms, None);
    reading.take(&(ends(20, 0) + &reads(21)));
    let now = page(&mut reading);
    assert_eq!(said(&now.commands[0]), ["100 %", "", "done"]);
    assert_eq!(
        (now.commands[0].ended_ms, now.commands[0].exit_code),
        (Some(12), Some(0))
    );
}

#[test]
fn a_program_that_fills_the_screen_shows_as_the_screen() {
    let mut reading = reading();
    reading.take(&(starts(1, "vim") + "before\r\n"));
    reading.take("\x1b[?1049h\x1b[2J\x1b[2;3H\x1b[7mhi\x1b[m");
    let now = page(&mut reading);
    let screen = now.screen.unwrap();
    assert_eq!((screen.cols, screen.rows, screen.lines.len()), (40, 10, 10));
    assert_eq!(screen.cursor, Some(Cursor { col: 4, row: 1 }));
    let hi = TermRun {
        text: "hi".into(),
        color: Some(0x19_1919),
        behind: Some(0xee_eeee),
        ..TermRun::default()
    };
    assert_eq!(screen.lines[1].runs[1], hi);
    reading.take("\x1b[?25l");
    assert_eq!(page(&mut reading).screen.unwrap().cursor, None);
    reading.take("\x1b[?25h\x1b[?1049lafter");
    let now = page(&mut reading);
    assert_eq!(now.screen, None);
    assert_eq!(said(&now.commands[0]), ["before", "after"]);

    let mut host = Reading::new("word".into(), (40, 10));
    host.take("me@host:~$ ls");
    assert!(host.page("t", false).screen.is_some());
}

#[test]
fn a_wiped_screen_starts_the_output_over() {
    assert_eq!(of("one\r\ntwo\r\n\x1b[H\x1b[2J\x1b[3Jnew"), ["new"]);
    assert_eq!(of("one\r\ntwo\r\n\x1b[H\x1b[Jnew"), ["new"]);
    assert_eq!(of("one\r\ntwo\r\n\x1bcnew"), ["new"]);
    assert_eq!(of("one\r\ntwo\r\n\x1b[Jnew"), ["one", "two", "new"]);
}

#[test]
fn a_command_that_draws_from_the_top_shows_what_is_there() {
    let mut reading = reading();
    reading.take(&("PS>\r\nPS> it\r\n".to_owned() + &starts(1, "it") + "one\r\n"));
    reading.take("\x1b[H\x1b[K");
    assert_eq!(said(&page(&mut reading).commands[0]), ["", "PS> it", "one"]);
    reading.take("new\r\n\x1b[K\r\n\x1b[K");
    assert_eq!(said(&page(&mut reading).commands[0]), ["new"]);
}

#[test]
fn output_starts_below_a_command_whose_line_end_comes_late() {
    let mut reading = reading();
    reading.take(&("PS> it".to_owned() + &starts(1, "it")));
    assert_eq!(page(&mut reading).commands[0].lines, []);
    reading.take("\r\n");
    assert_eq!(page(&mut reading).commands[0].lines, []);
    reading.take("one\r\n");
    assert_eq!(said(&page(&mut reading).commands[0]), ["one"]);
}

#[test]
fn another_size_leaves_what_was_said_as_it_was() {
    let long = "w".repeat(90);
    let mut reading = reading();
    reading.take(&(starts(1, "old") + &long + "\r\nend\r\n" + &ends(2, 0) + "PS> it\r\n"));
    reading.take(&(starts(3, "it") + "a\r\n" + &long + "\r\nb\r\n"));
    let before = page(&mut reading).commands;
    assert_eq!(said(&before[1]), ["a", &long, "b"]);
    for size in [(20, 10), (100, 30), (60, 4), (40, 10)] {
        reading.take(&hook::size("word", size));
        assert_eq!(page(&mut reading).commands, before, "{size:?}");
    }
    reading.take(&hook::size("word", (100, 10)));
    reading.take("c\r\n\x1b[?1049hfull");
    reading.take(&hook::size("word", (50, 5)));
    assert_eq!(page(&mut reading).screen.unwrap().cols, 50);
    reading.take("\x1b[?1049lafter\r\n");
    let said = said(&page(&mut reading).commands[1]);
    assert_eq!(said.last().unwrap(), "after");
}

#[test]
fn marks_of_others_hold_nothing_back() {
    // Another shell's marks, such as fish's, end in `ESC \\`, or are cut short by what comes next.
    let foreign =
        "one\r\n\x1b]133;C\x1b\\two\r\n\x1b]133;D;0;other\x1b\\three\x1b]133;A\x1b[31m!\r\n";
    let wanted = ["one", "two", "three!"];
    assert_eq!(of(foreign), wanted);
    let mut bits = reading();
    bits.take(&starts(1, "it"));
    for c in foreign.chars() {
        bits.take(c.encode_utf8(&mut [0; 4]));
    }
    let now = page(&mut bits);
    assert_eq!(said(&now.commands[0]), wanted);
    assert_eq!(now.commands[0].lines[2].runs[1].color, Some(0xcc_0000));
    assert_eq!(now.commands[0].ended_ms, None);
}

#[test]
fn a_size_can_come_right_after_a_program_that_filled_the_screen() {
    let mut reading = reading();
    reading.take(&(starts(1, "vim") + "before\r\n\x1b[?1049h"));
    reading.take(&hook::size("word", (50, 5)));
    reading.take("\x1b[?1049l");
    reading.take(&hook::size("word", (30, 8)));
    reading.take("after\r\n");
    let said = said(&page(&mut reading).commands[0]);
    assert_eq!(said.last().unwrap(), "after");
}

#[test]
fn a_terminal_goes_on_after_output_that_cannot_be_read() {
    let mut scrollback = Scrollback::of("word".into());
    scrollback.push(&(starts(1, "old") + "fine\r\n" + &ends(2, 0) + &starts(3, "runs")));
    let read = |kept, output: &Scrollback| {
        let more = |at| output.after(at).map(str::to_owned);
        let whole = || (output.text(), output.end);
        following::read(kept, more, whole, "word", page, (40, 10))
    };
    let (reading, at, now) = read(None, &scrollback);
    assert_eq!(now.commands.len(), 2);
    scrollback.push(BREAKS);
    let (reading, at, now) = read(Some((reading, at)), &scrollback);
    assert_eq!(now.commands[0].text, "runs", "what runs is forgotten");
    scrollback.push(&("more\r\n".to_owned() + &ends(4, 1) + &reads(5)));
    let (_, _, now) = read(Some((reading, at)), &scrollback);
    let last = now.commands.last().unwrap();
    assert_eq!((said(last), last.exit_code), (vec!["more".into()], Some(1)));
}

/// Whatever comes, nothing may go wrong: `FERESA_READING_SEEDS` says how many to try.
#[test]
fn any_output_can_be_read() {
    let seeds = std::env::var("FERESA_READING_SEEDS").ok();
    let seeds = seeds.map_or(300, |seeds| seeds.parse().unwrap());
    for seed in 0..seeds {
        let mut state = (seed as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut next = |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        };
        let mut steps = Vec::new();
        for _ in 0..40 {
            let (a, b) = (next(130), next(40));
            steps.push(match next(20) {
                0 => "x".repeat(a as usize),
                1 => "中😀".repeat(b as usize),
                2 => "line\r\n".repeat(a as usize),
                3 => "\r\n".repeat(b as usize),
                4 => format!("\x1b[{b};{a}H"),
                5 => format!("\x1b[{b}A\x1b[K"),
                6 => "\x1b[?1049h".into(),
                7 => "\x1b[?1049l".into(),
                8 | 9 => hook::size("word", (a as u16, b as u16)),
                10 => "\x1b[H\x1b[2J\x1b[3J".into(),
                11 => ["\x1bc", "\x1b[J", "\x1b[2J", "\x1b[3J"][b as usize % 4].into(),
                12 | 13 => starts(a as i64, "it"),
                14 => format!("{MARK}A;word;{a};{MARK_END}PS> "),
                15 => ends(a as i64, b as i32),
                16 => reads(a as i64),
                17 => format!("\x1b[{b};{a}r\x1b[{b}S\x1b[{b}T\x1b[{b}L"),
                18 => ["\x1b[?2026h", "\x1b[?2026l", "\x1b]133;C\x1b\\", "\x1b"][b as usize % 4]
                    .into(),
                _ => format!("\t\x1b[7m{a}\x1b[m\x08"),
            });
        }
        let reads_after: Vec<bool> = steps.iter().map(|_| next(3) == 0).collect();
        let read = std::panic::catch_unwind(|| {
            let mut reading = reading();
            for (step, reads) in steps.iter().zip(&reads_after) {
                reading.take(step);
                if *reads {
                    page(&mut reading);
                }
            }
            page(&mut reading);
        });
        assert!(read.is_ok(), "seed {seed}: {steps:?} {reads_after:?}");
    }
}

#[test]
fn a_flood_keeps_its_last_lines_and_counts_the_rest() {
    let mut reading = reading();
    reading.take(&starts(1, "flood"));
    let line = |n: usize| format!("{n} {}", "w".repeat(60));
    for n in 0..20_000 {
        reading.take(&format!("{}\r\n", line(n)));
    }
    let command = page(&mut reading).commands.remove(0);
    assert_eq!(command.lines.len(), MOST_LINES);
    assert_eq!(command.cut as usize, 20_000 - MOST_LINES);
    let said = said(&command);
    assert_eq!((&said[0], &said[499]), (&line(19_500), &line(19_999)));
}

#[test]
fn a_whole_page_fits_a_frame() {
    let mut reading = Reading::new("word".into(), (200, 50));
    for n in 0..MOST_COMMANDS as i64 + 5 {
        let mut output = starts(n, &"\"".repeat(MOST_COMMAND));
        for at in 0..4_000 {
            output.push_str(&format!("\x1b[38;5;{}m\"\\", at % 256));
        }
        reading.take(&(output + "\r\n" + &"中".repeat(9_000) + "\r\n" + &ends(n, 0)));
    }
    let page = page(&mut reading);
    assert!(page.commands.len() > 1);
    let newest = page.commands.last().unwrap();
    assert_eq!(newest.number as usize, MOST_COMMANDS + 5);
    assert_eq!(
        cells::text(&newest.lines[1]).chars().count(),
        cells::MOST_CHARS + 1
    );
    let body = Event::Terminal {
        thread_id: "chat".into(),
        page,
    };
    let frame = encode(&PcFrame::Event { body }).unwrap();
    assert!(frame.len() < MAX_FRAME / 2, "{} bytes", frame.len());
}

#[test]
fn colours_are_those_of_the_window() {
    let mut reading = reading();
    let output = "\x1b[31ma\x1b[1mb\x1b[0;38;5;208mc\x1b[38;5;240md\x1b[48;2;1;2;3me\x1b[0;2;3;4mf";
    reading.take(&(starts(1, "it") + output));
    let runs = &page(&mut reading).commands[0].lines[0].runs;
    let colours: Vec<_> = runs.iter().map(|run| run.color).collect();
    let wanted = [0xcc_0000, 0xef_2929, 0xff_8700, 0x58_5858, 0x58_5858].map(Some);
    assert_eq!(colours[..5], wanted);
    assert_eq!((runs[1].bold, runs[4].behind), (true, Some(0x01_0203)));
    let last = &runs[5];
    assert_eq!((last.dim, last.italic, last.underline), (true, true, true));
}

#[test]
fn only_pages_of_this_pc_are_found() {
    for (text, page) in [
        (
            "  Local: http://localhost:5173/",
            Some("http://localhost:5173/"),
        ),
        ("on http://0.0.0.0:8000.", Some("http://localhost:8000")),
        ("(http://[::]:8000/) ...", Some("http://localhost:8000/")),
        (
            "http://a.com https://127.0.0.1/x?y=1",
            Some("https://127.0.0.1/x?y=1"),
        ),
        ("http://[::1]:3000", Some("http://[::1]:3000")),
        ("http://localhost.example.com", None),
        ("http://example.com/http://", None),
        ("localhost:3000", None),
    ] {
        assert_eq!(page_in(text).as_deref(), page, "{text}");
    }
    let mut reading = reading();
    reading.take(&(starts(1, "serve") + "http://localhost:51"));
    assert_eq!(page(&mut reading).commands[0].page, None);
    reading.take("73/\r\n");
    let served = page(&mut reading).commands.remove(0).page;
    assert_eq!(served.as_deref(), Some("http://localhost:5173/"));
}

#[test]
fn a_command_is_known_after_its_start_left_the_scrollback() {
    let mut scrollback = Scrollback::of("word".into());
    let size = hook::size("word", (120, 10));
    scrollback.push(&(reads(1) + &starts(2, "flood") + &size));
    let line = format!("{}\r\n", "z".repeat(98));
    for _ in 0..25_000 {
        scrollback.push(&line);
    }
    // Marks of others and those cut short end nothing.
    scrollback.push("\x1b]133;D;0\x1b\\\x1b]133;C\x1b\\\x1b]133;D;0;other;3;\x07");
    for _ in 0..25_000 {
        scrollback.push(&line);
    }
    let at = scrollback.end;
    let mut first = reading();
    first.take(&scrollback.text());
    let running = page(&mut first).commands.remove(0);
    assert_eq!((running.text.as_str(), running.ended_ms), ("flood", None));
    assert_eq!(first.term.columns(), 120);

    scrollback.push("the last");
    assert_eq!(scrollback.after(at), Some("the last"));
    assert_eq!(scrollback.after(0), None);

    scrollback.push(&(ends(3, 0) + &reads(4)));
    for _ in 0..25_000 {
        scrollback.push(&line);
    }
    let mut second = reading();
    second.take(&scrollback.text());
    assert_eq!(page(&mut second).commands, []);
}
