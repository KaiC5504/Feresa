//! Rows of an emulated screen as lines of styled text.

use alacritty_terminal::grid::Row;
use alacritty_terminal::index::Column;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use feresa_phone_protocol::{TermLine, TermRun};

/// `--page` and `--text` of the window's `tokens.css`, which its terminals are drawn in.
const PAGE: u32 = 0x19_1919;
const TEXT: u32 = 0xee_eeee;
/// The colours of xterm.js, which the window leaves as they are.
const ANSI: [u32; 16] = [
    0x2e_3436, 0xcc_0000, 0x4e_9a06, 0xc4_a000, 0x34_65a4, 0x75_507b, 0x06_989a, 0xd3_d7cf,
    0x55_5753, 0xef_2929, 0x8a_e234, 0xfc_e94f, 0x72_9fcf, 0xad_7fa8, 0x34_e2e2, 0xee_eeec,
];
/// The most characters of one line that are kept.
pub(super) const MOST_CHARS: usize = 4_000;
/// The most a line may weigh with its looks.
const LINE_WEIGHT: usize = 64 << 10;
const CUT: &str = "\u{2026}";

/// What a line takes of a frame, or a little more.
pub(super) fn weight(line: &TermLine) -> usize {
    let escaped = |text: &str| text.bytes().filter(|b| matches!(b, b'"' | b'\\')).count();
    let run = |run: &TermRun| 130 + run.text.len() + escaped(&run.text);
    12 + line.runs.iter().map(run).sum::<usize>()
}

pub(super) fn text(line: &TermLine) -> String {
    line.runs.iter().map(|run| run.text.as_str()).collect()
}

/// The line without its looks.
pub(super) fn plain(line: &TermLine) -> TermLine {
    let run = TermRun {
        text: text(line),
        ..TermRun::default()
    };
    TermLine { runs: vec![run] }
}

/// Whether nothing is seen in the row from column `skip` on.
pub(super) fn is_blank(row: &Row<Cell>, columns: usize, skip: usize) -> bool {
    (skip..columns).all(|at| is_empty(&row[Column(at)]))
}

pub(super) fn wraps(row: &Row<Cell>, columns: usize) -> bool {
    row[Column(columns - 1)].flags.contains(Flags::WRAPLINE)
}

/// The rows of one line, from column `skip` of the first on, without the blanks at its end.
pub(super) fn line<'a>(
    rows: impl IntoIterator<Item = &'a Row<Cell>>,
    columns: usize,
    skip: usize,
) -> TermLine {
    let mut line = TermLine::default();
    let mut chars = 0;
    // Blanks count only once something follows them.
    let mut blanks = 0;
    let cells = rows
        .into_iter()
        .flat_map(|row| (0..columns).map(|at| &row[Column(at)]))
        .skip(skip);
    let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
    for cell in cells {
        if cell.flags.intersects(spacer) {
            continue;
        }
        if is_empty(cell) {
            blanks += 1;
            continue;
        }
        if chars + blanks >= MOST_CHARS {
            add(&mut line, TermRun::default(), CUT);
            break;
        }
        add(&mut line, TermRun::default(), &" ".repeat(blanks));
        let hidden = cell.flags.contains(Flags::HIDDEN);
        let mut text = String::from(if hidden || cell.c < ' ' { ' ' } else { cell.c });
        text.extend(cell.zerowidth().filter(|_| !hidden).into_iter().flatten());
        add(&mut line, look(cell), &text);
        chars += blanks + 1;
        blanks = 0;
    }
    if weight(&line) > LINE_WEIGHT {
        return plain(&line);
    }
    line
}

fn add(line: &mut TermLine, look: TermRun, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = line.runs.last_mut() {
        let same = (last.color, last.behind) == (look.color, look.behind)
            && (last.bold, last.dim) == (look.bold, look.dim)
            && (last.italic, last.underline) == (look.italic, look.underline);
        if same {
            last.text.push_str(text);
            return;
        }
    }
    line.runs.push(TermRun {
        text: text.to_owned(),
        ..look
    });
}

fn is_empty(cell: &Cell) -> bool {
    let shows = Flags::INVERSE | Flags::ALL_UNDERLINES;
    matches!(cell.c, ' ' | '\t' | '\0')
        && cell.bg == Color::Named(NamedColor::Background)
        && !cell.flags.intersects(shows)
        && cell.zerowidth().is_none()
}

fn look(cell: &Cell) -> TermRun {
    let bold = cell.flags.contains(Flags::BOLD);
    let mut color = paint(cell.fg, bold);
    let mut behind = paint(cell.bg, false);
    if cell.flags.contains(Flags::INVERSE) {
        (color, behind) = (Some(behind.unwrap_or(PAGE)), Some(color.unwrap_or(TEXT)));
    }
    TermRun {
        text: String::new(),
        color,
        behind,
        bold,
        dim: cell.flags.contains(Flags::DIM),
        italic: cell.flags.contains(Flags::ITALIC),
        underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
    }
}

/// `None` is the terminal's own colour. Bold text is drawn in the bright ones, as xterm.js does.
fn paint(color: Color, bold: bool) -> Option<u32> {
    let indexed = |at: usize| match at {
        0..8 if bold => ANSI[at + 8],
        0..16 => ANSI[at],
        16..232 => {
            let part = |of: usize| if of == 0 { 0 } else { 55 + 40 * of as u32 };
            let at = at - 16;
            part(at / 36) << 16 | part(at / 6 % 6) << 8 | part(at % 6)
        }
        _ => (8 + 10 * (at as u32 - 232)) * 0x01_0101,
    };
    match color {
        Color::Spec(Rgb { r, g, b }) => Some(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)),
        Color::Indexed(at) => Some(indexed(at.into())),
        Color::Named(named) => match named as usize {
            at @ 0..16 => Some(indexed(at)),
            _ => None,
        },
    }
}
