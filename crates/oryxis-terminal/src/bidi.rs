//! Bidirectional text on the grid: implicit mode, level 1, of the
//! terminal-wg BiDi recommendation (<https://terminal-wg.pages.freedesktop.org/bidi/>).
//!
//! BiDi is DISPLAY-ONLY. The grid, the cursor, the selection, copy,
//! search and every detector stay in logical order (the order the bytes
//! arrived in); this module only answers where each logical cell is
//! DRAWN, and which cell a pixel on screen belongs to.
//!
//! What the recommendation asks of implicit mode, and what is done here:
//! - a paragraph is the run of rows joined by soft wraps (`WRAPLINE` on a
//!   row's last cell), laid out by the Unicode Bidirectional Algorithm
//!   (UAX #9) as one text, then split back into its rows;
//! - the paragraph direction is LTR (the recommendation's default: lists
//!   such as `ls` keep their alignment), or, under [`BidiMode::Auto`],
//!   decided per paragraph by its first strong letter (UAX #9 rules P2 and
//!   P3) on the primary screen; the alternate screen is always LTR, since
//!   a full-screen program places every cell itself and a mirrored row
//!   would scatter its columns. A right-to-left paragraph is drawn from
//!   the right edge: its blanks are at its logical end, which rule L1
//!   puts at the paragraph level, on the left;
//! - a paragraph longer than [`MAX_PARAGRAPH_ROWS`] is drawn as it is
//!   stored (the recommendation's guard against a cost an attacker
//!   controls);
//! - glyph mirroring and Arabic shaping happen where a run of RTL text is
//!   drawn: each [`RowBidi::islands`] range (cut where its colour changes)
//!   is handed to the shaper as one string (see `widget/bidi_draw.rs`),
//!   which joins the letters and mirrors brackets the way UAX #9 rule L4
//!   asks. An island is a run of ONE right-to-left level, so its cells
//!   are drawn in exactly reversed order, which is what the shaper's own
//!   right-to-left paragraph gives back; numbers and left-to-right words
//!   between them are drawn cell by cell where the layout puts them.
//!
//! Not done, recorded in `ROADMAP_NOTES.md`: the escape sequences
//! (BDSM `CSI 8 h/l`, SCP `CSI n SP k`, DECSET 2500 / 2501), which need a
//! per-paragraph mode stored with the grid in the alacritty fork.

use std::ops::Range;

use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use unicode_bidi::{BidiClass, Level, ParagraphBidiInfo};

/// Whether right-to-left text is laid out, and in which paragraph
/// direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BidiMode {
    /// Every row is drawn in stored order, one glyph per cell.
    Off,
    /// Implicit mode, every paragraph left to right (the recommendation's
    /// default).
    #[default]
    Ltr,
    /// Implicit mode, a paragraph's direction taken from its first strong
    /// letter on the primary screen; left to right on the alternate one.
    Auto,
}

impl BidiMode {
    /// Whether rows are laid out at all.
    pub fn is_on(self) -> bool {
        self != BidiMode::Off
    }

    /// Whether paragraphs take their direction from their text, on a
    /// screen that is (`alt_screen`) or is not the alternate one.
    pub fn detects_direction(self, alt_screen: bool) -> bool {
        self == BidiMode::Auto && !alt_screen
    }
}

/// Paragraphs longer than this many rows are drawn in stored order, per
/// the recommendation's "Scrollback context lines" note: the BiDi
/// algorithm needs the whole paragraph, and a paragraph's length is
/// decided by whoever writes to the terminal.
pub const MAX_PARAGRAPH_ROWS: usize = 500;

/// One cell of a row as the layout sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// A narrow glyph (or a blank).
    Narrow(char),
    /// A double-width glyph; the next slot is its [`Slot::Spacer`].
    Wide(char),
    /// The second half of a wide glyph: it moves with its glyph.
    Spacer,
}

/// Where the cells of one row are drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowBidi {
    /// Logical column -> visual column.
    visual: Vec<u16>,
    /// Visual column -> logical column.
    logical: Vec<u16>,
    /// Logical column -> its resolved level is odd (the glyph reads
    /// right to left).
    rtl: Vec<bool>,
    /// Logical column ranges of one odd (right-to-left) resolved level,
    /// each as long as that level lasts, ascending. Each one is drawn in
    /// reversed order on contiguous cells, as ONE shaped string.
    islands: Vec<Range<u16>>,
}

impl RowBidi {
    /// The visual column of logical column `col` (a column past the row
    /// maps to itself).
    pub fn visual_col(&self, col: u16) -> u16 {
        self.visual.get(col as usize).copied().unwrap_or(col)
    }

    /// The logical column drawn at visual column `col`.
    pub fn logical_col(&self, col: u16) -> u16 {
        self.logical.get(col as usize).copied().unwrap_or(col)
    }

    /// Whether the glyph at logical column `col` reads right to left.
    pub fn is_rtl(&self, col: u16) -> bool {
        self.rtl.get(col as usize).copied().unwrap_or(false)
    }

    /// The RTL runs of this row, as logical column ranges.
    pub fn islands(&self) -> &[Range<u16>] {
        &self.islands
    }

    /// The island holding logical column `col`, as its index.
    pub fn island_of(&self, col: u16) -> Option<usize> {
        // Few islands per row: a scan beats a search's setup.
        self.islands.iter().position(|r| r.contains(&col))
    }

    /// The logical columns `start..=end` as the contiguous VISUAL spans
    /// they cover, `(first, last)` inclusive, left to right. A logical
    /// span that crosses a direction change lands in several pieces.
    pub fn visual_spans(&self, start: u16, end: u16) -> Vec<(u16, u16)> {
        let mut cols: Vec<u16> = (start..=end).map(|c| self.visual_col(c)).collect();
        cols.sort_unstable();
        cols.dedup();
        let mut spans: Vec<(u16, u16)> = Vec::new();
        for v in cols {
            match spans.last_mut() {
                Some((_, last)) if *last + 1 == v => *last = v,
                _ => spans.push((v, v)),
            }
        }
        spans
    }
}

/// The layout of every visible row, indexed by visible row. A row that
/// is drawn as stored has `None`, which is every row on a screen with no
/// right-to-left text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenBidi {
    rows: Vec<Option<RowBidi>>,
}

impl ScreenBidi {
    /// The layout of visible row `row`, when it is not drawn as stored.
    pub fn row(&self, row: u16) -> Option<&RowBidi> {
        self.rows.get(row as usize).and_then(Option::as_ref)
    }

    /// Whether every row is drawn as stored.
    pub fn is_identity(&self) -> bool {
        self.rows.iter().all(Option::is_none)
    }

    /// The visual column of the cell at logical `col` on visible `row`.
    pub fn visual_col(&self, col: u16, row: u16) -> u16 {
        self.row(row).map_or(col, |r| r.visual_col(col))
    }

    /// The logical column drawn at visual `col` on visible `row`.
    pub fn logical_col(&self, col: u16, row: u16) -> u16 {
        self.row(row).map_or(col, |r| r.logical_col(col))
    }
}

/// Whether `c` can make a paragraph need the algorithm at all: a strong
/// right-to-left letter or an Arabic number. Everything below U+0590 is
/// left to right or neutral, so the common case is one comparison.
pub fn may_be_rtl(c: char) -> bool {
    (c as u32) >= 0x0590
        && matches!(unicode_bidi::bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::AN)
}

/// The character the algorithm sees for a stored one. Blank cells are
/// spaces; the TAB marker alacritty parks at the start of a tab span
/// stays a TAB (a segment separator, which is what a tab stop is to the
/// algorithm, rule L1); any other control or paragraph separator is a
/// space, because a row is never more than one paragraph.
fn algorithm_char(c: char) -> char {
    match c {
        '\t' => '\t',
        '\0' => ' ',
        c if c.is_control() => ' ',
        c if unicode_bidi::bidi_class(c) == BidiClass::B => ' ',
        c => c,
    }
}

/// Lay out one paragraph. `rows` are its rows top to bottom, each one
/// slot per column; `wanted` the rows (indices into `rows`) whose layout
/// is asked for; `detect` takes the paragraph direction from its first
/// strong letter instead of left to right. Answers one entry per wanted
/// row, `None` for a row the algorithm leaves as stored. `None` overall
/// when the paragraph has no right-to-left text.
pub fn layout_paragraph(rows: &[Vec<Slot>], wanted: Range<usize>, detect: bool) -> Option<Vec<Option<RowBidi>>> {
    struct Unit {
        col: u16,
        width: u16,
        byte: usize,
    }
    let mut text = String::new();
    let mut units: Vec<Unit> = Vec::new();
    // Unit index range of each row.
    let mut row_units: Vec<Range<usize>> = Vec::with_capacity(rows.len());
    for row in rows {
        let first = units.len();
        for (col, slot) in row.iter().enumerate() {
            let (c, width) = match *slot {
                Slot::Narrow(c) => (c, 1),
                Slot::Wide(c) => (c, 2),
                Slot::Spacer => continue,
            };
            units.push(Unit { col: col as u16, width, byte: text.len() });
            text.push(algorithm_char(c));
        }
        row_units.push(first..units.len());
    }

    // No default level = rules P2 and P3 (first strong letter; none = LTR).
    let info = ParagraphBidiInfo::new(&text, if detect { None } else { Some(Level::ltr()) });
    if !info.has_rtl() {
        return None;
    }

    let mut out = Vec::with_capacity(wanted.len());
    for r in wanted {
        let cols = rows[r].len();
        let span = row_units[r].clone();
        if span.is_empty() {
            out.push(None);
            continue;
        }
        let line_start = units[span.start].byte;
        // The next row's first unit starts where this row ends.
        let line_end = units.get(span.end).map_or(text.len(), |u| u.byte);
        // Per-BYTE levels of the whole paragraph, the line's adjusted by
        // rule L1 (trailing whitespace and segment separators go back to
        // the paragraph level).
        let byte_levels = info.reordered_levels(line_start..line_end);
        let levels: Vec<Level> = units[span.clone()].iter().map(|u| byte_levels[u.byte]).collect();
        if levels.iter().all(|l| l.number() == 0) {
            out.push(None);
            continue;
        }
        let order = ParagraphBidiInfo::reorder_visual(&levels);

        let mut visual: Vec<u16> = (0..cols as u16).collect();
        let mut logical: Vec<u16> = (0..cols as u16).collect();
        let mut rtl = vec![false; cols];
        let mut x: u16 = 0;
        for &li in &order {
            let u = &units[span.start + li];
            for k in 0..u.width {
                let (l, v) = ((u.col + k) as usize, (x + k) as usize);
                if l < cols && v < cols {
                    visual[l] = x + k;
                    logical[v] = u.col + k;
                    rtl[l] = levels[li].is_rtl();
                }
            }
            x += u.width;
        }

        // (columns, level, the inked columns: first glyph to last)
        let mut runs: Vec<(Range<u16>, Level, Option<Range<u16>>)> = Vec::new();
        for (li, u) in units[span.clone()].iter().enumerate() {
            let level = levels[li];
            if !level.is_rtl() {
                continue;
            }
            let end = u.col + u.width;
            let inked = text[u.byte..].chars().next().is_some_and(|c| !c.is_whitespace());
            let ink = inked.then_some(u.col..end);
            match runs.last_mut() {
                // Contiguous in logical order (the previous unit ended
                // exactly here) and at the same level: a number or a
                // left-to-right word in between ends the island.
                Some((prev, at, prev_ink)) if prev.end == u.col && *at == level => {
                    prev.end = end;
                    if let Some(ink) = ink {
                        prev_ink.get_or_insert(ink.clone()).end = ink.end;
                    }
                }
                _ => runs.push((u.col..end, level, ink)),
            }
        }
        // An island runs from its first glyph to its last: blanks at
        // either end (a right-to-left paragraph's trailing ones, the one
        // before a number) are not stretched over, and a run of blanks
        // alone draws nothing. What is left is still one level, so still
        // reversed on contiguous cells.
        let islands = runs.into_iter().filter_map(|(_, _, ink)| ink).collect();
        out.push(Some(RowBidi { visual, logical, rtl, islands }));
    }
    Some(out)
}

/// Whether grid line `line` continues on the next one (soft wrap).
fn wraps(grid: &Grid<Cell>, line: Line) -> bool {
    let cols = grid.columns();
    cols > 0 && grid[line][Column(cols - 1)].flags.contains(Flags::WRAPLINE)
}

fn slots_of(grid: &Grid<Cell>, line: Line) -> Vec<Slot> {
    let row = &grid[line];
    (0..grid.columns())
        .map(|c| {
            let cell = &row[Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                Slot::Spacer
            } else if cell.flags.contains(Flags::WIDE_CHAR) {
                Slot::Wide(cell.c)
            } else if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                // The blank a wide glyph left at the margin when it
                // wrapped to the next row.
                Slot::Narrow(' ')
            } else {
                Slot::Narrow(cell.c)
            }
        })
        .collect()
}

/// The paragraph holding grid line `line`, as its first and last lines:
/// up while the line above wraps into it, down while a line wraps into
/// the next. `None` when it is longer than [`MAX_PARAGRAPH_ROWS`] (drawn
/// as stored).
fn paragraph_bounds(grid: &Grid<Cell>, line: Line) -> Option<(Line, Line)> {
    let topmost = grid.topmost_line();
    let bottommost = grid.bottommost_line();
    let mut start = line;
    while start > topmost && wraps(grid, start - 1) {
        start -= 1;
        if (line.0 - start.0) as usize >= MAX_PARAGRAPH_ROWS {
            return None;
        }
    }
    let mut end = line;
    while end < bottommost && wraps(grid, end) {
        end += 1;
        if (end.0 - start.0) as usize >= MAX_PARAGRAPH_ROWS {
            return None;
        }
    }
    Some((start, end))
}

/// The layouts of lines `wanted` (inclusive, inside the paragraph
/// `start..=end`), `None` overall when the paragraph has no right-to-left
/// text.
fn layout_lines(
    grid: &Grid<Cell>,
    (start, end): (Line, Line),
    (first, last): (Line, Line),
    detect: bool,
) -> Option<Vec<Option<RowBidi>>> {
    let span = (end.0 - start.0) as usize + 1;
    let has_rtl = (0..span).any(|i| {
        let row = &grid[start + i];
        (0..grid.columns()).any(|c| may_be_rtl(row[Column(c)].c))
    });
    if !has_rtl {
        return None;
    }
    let para: Vec<Vec<Slot>> = (0..span).map(|i| slots_of(grid, start + i)).collect();
    let from = (first.0 - start.0) as usize;
    let to = (last.0 - start.0) as usize + 1;
    layout_paragraph(&para, from..to, detect)
}

/// The layout of the screen `grid` shows at `display_offset`, over
/// `screen_lines` visible rows; `detect` as in [`layout_paragraph`]
/// ([`BidiMode::detects_direction`]).
pub fn screen_layout(grid: &Grid<Cell>, display_offset: i32, screen_lines: usize, detect: bool) -> ScreenBidi {
    let topmost = grid.topmost_line();
    let bottommost = grid.bottommost_line();
    let mut rows: Vec<Option<RowBidi>> = vec![None; screen_lines];
    let line_of = |visible: usize| Line(visible as i32 - display_offset);

    let mut visible = 0;
    while visible < screen_lines {
        let first = line_of(visible);
        if first < topmost || first > bottommost {
            visible += 1;
            continue;
        }
        let Some(bounds) = paragraph_bounds(grid, first) else {
            // Too long: drawn as stored. Step over its visible rows.
            let mut l = first;
            while l < bottommost && wraps(grid, l) && visible + 1 < screen_lines {
                l += 1;
                visible += 1;
            }
            visible += 1;
            continue;
        };
        let last_visible = ((bounds.1.0 + display_offset) as usize).min(screen_lines - 1);
        let last = line_of(last_visible);
        if let Some(laid) = layout_lines(grid, bounds, (first, last), detect) {
            for (k, row) in laid.into_iter().enumerate() {
                rows[visible + k] = row;
            }
        }
        visible = last_visible + 1;
    }
    ScreenBidi { rows }
}

/// The layout of grid line `line` alone, computed from the grid as it is
/// now (`None` when the line is drawn as stored); `detect` as in
/// [`screen_layout`].
pub fn line_layout(grid: &Grid<Cell>, line: Line, detect: bool) -> Option<RowBidi> {
    if line < grid.topmost_line() || line > grid.bottommost_line() {
        return None;
    }
    let bounds = paragraph_bounds(grid, line)?;
    layout_lines(grid, bounds, (line, line), detect)?.pop().flatten()
}

/// The text of the cells `cols` of one row as the shaper is handed it, in
/// LOGICAL order: base character, then its combining marks, with the
/// BiDi formatting characters left out (level 1 discards them, and the
/// shaper would otherwise act on them). Opens with RIGHT-TO-LEFT MARK so
/// the shaper's own paragraph is RTL, as the island is.
pub fn island_text<'a>(cells: impl Iterator<Item = (char, &'a str)>) -> String {
    let mut s = String::from('\u{200F}');
    for (c, marks) in cells {
        s.push(if c == '\0' || c == '\t' { ' ' } else { c });
        s.extend(marks.chars().filter(|m| !is_bidi_format(*m)));
    }
    s
}

/// The explicit directional formatting characters (UAX #9 section 2):
/// embeddings, overrides, isolates and the implicit marks.
pub fn is_bidi_format(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
#[path = "bidi_tests.rs"]
mod tests;
