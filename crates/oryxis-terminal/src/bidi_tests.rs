use super::*;

/// One row of narrow slots from a string, padded with blanks to `cols`.
fn row(text: &str, cols: usize) -> Vec<Slot> {
    let mut v: Vec<Slot> = text.chars().map(Slot::Narrow).collect();
    v.resize(cols, Slot::Narrow(' '));
    v
}

/// The row as it reads on screen, left to right.
fn drawn(slots: &[Slot], layout: &RowBidi) -> String {
    let mut out = vec![' '; slots.len()];
    for (col, slot) in slots.iter().enumerate() {
        if let Slot::Narrow(c) | Slot::Wide(c) = slot {
            out[layout.visual_col(col as u16) as usize] = *c;
        }
    }
    out.into_iter().collect::<String>().trim_end().to_string()
}

fn one(text: &str, cols: usize) -> (Vec<Slot>, Option<RowBidi>) {
    let r = row(text, cols);
    let laid = layout_paragraph(std::slice::from_ref(&r), 0..1, false);
    (r, laid.and_then(|mut v| v.remove(0)))
}

// Hebrew letters: strong RTL, and no shaping to confuse a reader.
const ALEF: char = 'א';
const BET: char = 'ב';
const GIMEL: char = 'ג';

#[test]
fn a_row_with_no_right_to_left_text_is_drawn_as_stored() {
    assert!(layout_paragraph(&[row("ls -la /tmp 123", 20)], 0..1, false).is_none());
    assert!(!may_be_rtl('a'));
    assert!(!may_be_rtl('é'));
    assert!(may_be_rtl(ALEF));
    assert!(may_be_rtl('ب'));
    // Arabic-Indic digits are AN: they reorder around RTL text.
    assert!(may_be_rtl('١'));
}

#[test]
fn a_right_to_left_run_is_reversed_in_place_inside_an_ltr_paragraph() {
    let text = format!("abc {ALEF}{BET}{GIMEL} xyz");
    let (slots, layout) = one(&text, 16);
    let layout = layout.expect("has RTL");
    assert_eq!(drawn(&slots, &layout), format!("abc {GIMEL}{BET}{ALEF} xyz"));
    assert_eq!(layout.islands(), std::slice::from_ref(&(4..7)));
    assert!(layout.is_rtl(4) && !layout.is_rtl(0) && !layout.is_rtl(8));
    // The maps are each other's inverse.
    for col in 0..16 {
        assert_eq!(layout.logical_col(layout.visual_col(col)), col);
    }
}

#[test]
fn a_number_after_right_to_left_text_joins_its_run() {
    // UAX #9: European digits after a right-to-left letter are drawn as
    // part of that run (rules W7, N1 and I2), still read left to right.
    let text = format!("abc {ALEF}{BET} 123");
    let (slots, layout) = one(&text, 16);
    let layout = layout.expect("has RTL");
    assert_eq!(drawn(&slots, &layout), format!("abc 123 {BET}{ALEF}"));
    // The letters are the island; the blank before the number is left
    // out, and the number (level 2) is drawn cell by cell.
    assert_eq!(layout.islands(), std::slice::from_ref(&(4..6)));
}

#[test]
fn numbers_inside_right_to_left_text_keep_their_own_order() {
    // RTL, number, RTL: the number stays "12" and the whole run flips.
    let text = format!("{ALEF} 12 {BET}");
    let (slots, layout) = one(&text, 10);
    let layout = layout.expect("has RTL");
    assert_eq!(drawn(&slots, &layout), format!("{BET} 12 {ALEF}"));
    // The number ends the island: two runs of the one RTL level, each
    // from its first glyph to its last.
    assert_eq!(layout.islands(), &[0..1, 5..6]);
}

#[test]
fn trailing_blanks_stay_at_the_paragraph_end() {
    // Rule L1: the blanks after the text are at the paragraph level, so
    // the RTL word is not pushed to the right margin.
    let text = format!("{ALEF}{BET}");
    let (slots, layout) = one(&text, 8);
    let layout = layout.expect("has RTL");
    assert_eq!(drawn(&slots, &layout), format!("{BET}{ALEF}"));
    assert_eq!(layout.visual_col(5), 5);
}

#[test]
fn a_wide_glyph_moves_with_its_spacer() {
    // A fullwidth "!" is neutral and double width: between two RTL
    // letters it takes their direction, so the three trade places.
    let mut slots = row(&format!("{ALEF}"), 6);
    slots[1] = Slot::Wide('！');
    slots[2] = Slot::Spacer;
    slots[3] = Slot::Narrow(BET);
    let layout = layout_paragraph(std::slice::from_ref(&slots), 0..1, false)
        .and_then(|mut v| v.remove(0))
        .expect("has RTL");
    // Visual order: BET, the wide glyph (two columns, glyph first), ALEF.
    assert_eq!(layout.visual_col(3), 0);
    assert_eq!(layout.visual_col(1), 1);
    assert_eq!(layout.visual_col(2), 2);
    assert_eq!(layout.visual_col(0), 3);
    assert_eq!(layout.logical_col(1), 1);
    assert_eq!(layout.logical_col(2), 2);
}

#[test]
fn a_wrapped_paragraph_is_laid_out_as_one_text() {
    // "abc" then an RTL word wrapped across the margin: the second row's
    // half of the word is still reordered, as part of the same run.
    let first = row(&format!("abc {ALEF}{BET}"), 6);
    let second = row(&format!("{GIMEL}{ALEF} x"), 6);
    let laid = layout_paragraph(&[first.clone(), second.clone()], 0..2, false).expect("has RTL");
    let l0 = laid[0].as_ref().expect("row 0 reordered");
    let l1 = laid[1].as_ref().expect("row 1 reordered");
    assert_eq!(drawn(&first, l0), format!("abc {BET}{ALEF}"));
    assert_eq!(drawn(&second, l1), format!("{ALEF}{GIMEL} x"));
}

#[test]
fn only_the_asked_rows_are_answered() {
    let first = row("plain", 6);
    let second = row(&format!("{ALEF}{BET}"), 6);
    let laid = layout_paragraph(&[first, second], 1..2, false).expect("has RTL");
    assert_eq!(laid.len(), 1);
    assert!(laid[0].is_some());
}

#[test]
fn a_logical_span_across_a_direction_change_lands_in_pieces() {
    let text = format!("ab{ALEF}{BET}cd");
    let (_, layout) = one(&text, 8);
    let layout = layout.expect("has RTL");
    // Logical 1..=2 = "b" + ALEF: "b" at 1, ALEF drawn at 3.
    assert_eq!(layout.visual_spans(1, 2), vec![(1, 1), (3, 3)]);
}

#[test]
fn the_island_text_is_logical_rtl_marked_and_free_of_formatting_characters() {
    let marks = "\u{064E}\u{200E}";
    let text = island_text([('ب', marks), ('\0', ""), ('ت', "")].into_iter());
    assert_eq!(text, "\u{200F}ب\u{064E} ت");
}

#[test]
fn the_tab_marker_is_a_segment_separator() {
    // A TAB between two RTL words keeps them in their own columns: rule
    // L1 puts the separator back at the paragraph level, so the words do
    // not trade places across it.
    let text = format!("{ALEF}\t{BET}");
    let (slots, layout) = one(&text, 6);
    let layout = layout.expect("has RTL");
    assert_eq!(layout.visual_col(0), 0);
    assert_eq!(layout.visual_col(2), 2);
    assert_eq!(drawn(&slots, &layout).replace('\t', " "), format!("{ALEF} {BET}"));
}

#[test]
fn a_paragraph_that_starts_right_to_left_is_drawn_from_the_right_edge() {
    // Detected direction (rules P2 / P3): the first strong letter is
    // RTL, so the paragraph is; its blanks are at its logical end, which
    // rule L1 puts at the paragraph level, on the LEFT.
    let r = row(&format!("{ALEF}{BET} abc"), 10);
    let layout = layout_paragraph(std::slice::from_ref(&r), 0..1, true)
        .and_then(|mut v| v.remove(0))
        .expect("has RTL");
    assert_eq!(layout.visual_col(0), 9);
    assert_eq!(layout.visual_col(1), 8);
    // The blank between the word and "abc" sits at 7, "abc" reads left
    // to right just before it.
    assert_eq!((layout.visual_col(3), layout.visual_col(4), layout.visual_col(5)), (4, 5, 6));
    assert_eq!(layout.visual_col(9), 0);
    // ALEF and BET are the island (not the blanks around them, which
    // would be stretched over); "abc" is drawn cell by cell.
    assert_eq!(layout.islands(), std::slice::from_ref(&(0..2)));
    for col in 0..10 {
        assert_eq!(layout.logical_col(layout.visual_col(col)), col);
    }
}

#[test]
fn a_paragraph_that_starts_left_to_right_is_the_same_with_detection() {
    let r = row(&format!("ls {ALEF}{BET} x"), 10);
    let fixed = layout_paragraph(std::slice::from_ref(&r), 0..1, false);
    let detected = layout_paragraph(std::slice::from_ref(&r), 0..1, true);
    assert_eq!(fixed, detected);
    // No strong letter at all: left to right, nothing to lay out.
    assert!(layout_paragraph(&[row("12 34", 8)], 0..1, true).is_none());
}

#[test]
fn a_wrapped_right_to_left_paragraph_fills_each_row_from_the_right() {
    let first = row(&format!("{ALEF}{BET}{GIMEL}"), 3);
    let second = row(&format!("{BET}{ALEF}"), 3);
    let laid = layout_paragraph(&[first, second], 0..2, true).expect("has RTL");
    let l0 = laid[0].as_ref().expect("row 0");
    let l1 = laid[1].as_ref().expect("row 1");
    assert_eq!((l0.visual_col(0), l0.visual_col(1), l0.visual_col(2)), (2, 1, 0));
    assert_eq!((l1.visual_col(0), l1.visual_col(1), l1.visual_col(2)), (2, 1, 0));
}

#[test]
fn the_alternate_screen_never_detects_the_direction() {
    assert!(BidiMode::Auto.detects_direction(false));
    assert!(!BidiMode::Auto.detects_direction(true));
    assert!(!BidiMode::Ltr.detects_direction(false));
    assert!(!BidiMode::Off.is_on() && BidiMode::Ltr.is_on() && BidiMode::Auto.is_on());
}

// --- Against a real emulator: the grid walk (`screen_layout`,
// `line_layout`) reads paragraphs, wide glyphs and the viewport from the
// grid the bytes produced.

use crate::backend::TerminalBackend;
use alacritty_terminal::grid::Scroll;

/// The visible row `row` as drawn, left to right, from the grid.
fn drawn_row(backend: &TerminalBackend, screen: &ScreenBidi, row: usize, offset: i32) -> String {
    let grid = backend.term.grid();
    let line = Line(row as i32 - offset);
    let cols = grid.columns();
    let mut out = vec![' '; cols];
    for c in 0..cols {
        let cell = &grid[line][Column(c)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let ch = if cell.c == '\0' { ' ' } else { cell.c };
        out[screen.visual_col(c as u16, row as u16) as usize] = ch;
    }
    out.into_iter().collect::<String>().trim_end().to_string()
}

#[test]
fn a_soft_wrapped_paragraph_is_laid_out_across_its_rows() {
    // 10 columns: "ab " then a 10-letter RTL word wraps onto row 1.
    let mut backend = TerminalBackend::new(10, 4);
    let word: String = [ALEF, BET, GIMEL, ALEF, BET, GIMEL, ALEF, BET, GIMEL, ALEF].iter().collect();
    backend.process(format!("ab {word}").as_bytes());
    let screen = screen_layout(backend.term.grid(), 0, 4, false);
    // Row 0 holds "ab " and the word's first 7 letters, reversed in place;
    // row 1 the last 3, reversed on their own (rule L2 is per line).
    assert_eq!(drawn_row(&backend, &screen, 0, 0), format!("ab {}", word.chars().take(7).collect::<String>().chars().rev().collect::<String>()));
    assert_eq!(drawn_row(&backend, &screen, 1, 0), word.chars().skip(7).collect::<String>().chars().rev().collect::<String>());
    // The line read on its own agrees with the screen.
    let one = line_layout(backend.term.grid(), Line(1), false).expect("row 1 reordered");
    assert_eq!(Some(&one), screen.row(1));
}

#[test]
fn a_screen_with_no_right_to_left_text_lays_out_nothing() {
    let mut backend = TerminalBackend::new(20, 3);
    backend.process(b"plain ascii\r\nsecond line");
    let screen = screen_layout(backend.term.grid(), 0, 3, false);
    assert!(screen.is_identity());
    assert!(line_layout(backend.term.grid(), Line(0), false).is_none());
}

#[test]
fn a_scrolled_viewport_lays_out_the_rows_it_shows() {
    let mut backend = TerminalBackend::new(12, 3);
    backend.process(format!("x {ALEF}{BET}\r\n1\r\n2\r\n3\r\n4").as_bytes());
    // The RTL line has scrolled into the history; show it again.
    backend.term.scroll_display(Scroll::Top);
    let offset = backend.term.grid().display_offset() as i32;
    assert!(offset > 0);
    let screen = screen_layout(backend.term.grid(), offset, 3, false);
    assert_eq!(drawn_row(&backend, &screen, 0, offset), format!("x {BET}{ALEF}"));
    assert!(screen.row(1).is_none());
}

#[test]
fn a_wide_glyph_moves_with_its_spacer_on_the_grid() {
    let mut backend = TerminalBackend::new(10, 2);
    backend.process(format!("{ALEF}！{BET}").as_bytes());
    let screen = screen_layout(backend.term.grid(), 0, 2, false);
    let row = screen.row(0).expect("reordered");
    // Stored: ALEF, the wide "!" and its spacer, BET. Drawn: BET, the
    // wide glyph (glyph column first), ALEF.
    assert_eq!(row.visual_col(3), 0);
    assert_eq!(row.visual_col(1), 1);
    assert_eq!(row.visual_col(2), 2);
    assert_eq!(row.visual_col(0), 3);
}

#[test]
fn a_paragraph_past_the_row_cap_is_drawn_as_stored() {
    // One RTL letter at the start of a paragraph longer than the cap: the
    // rows are left in stored order rather than laid out at a cost the
    // writer decides.
    let cols = 4;
    let rows = MAX_PARAGRAPH_ROWS + 2;
    let mut backend = TerminalBackend::new(cols as u16, 3);
    let mut text = format!("{ALEF}{BET}");
    text.push_str(&"x".repeat(cols * rows));
    backend.process(text.as_bytes());
    backend.term.scroll_display(Scroll::Top);
    let offset = backend.term.grid().display_offset() as i32;
    // The RTL letters are still in the history, at the top of the view.
    assert_eq!(backend.term.grid()[Line(-offset)][Column(0)].c, ALEF);
    let screen = screen_layout(backend.term.grid(), offset, 3, false);
    assert!(screen.is_identity());
    // A short paragraph with the same start is laid out.
    let mut short = TerminalBackend::new(cols as u16, 3);
    short.process(format!("{ALEF}{BET}xx").as_bytes());
    assert!(!screen_layout(short.term.grid(), 0, 3, false).is_identity());
}

#[test]
fn a_detected_right_to_left_line_on_the_grid_ends_at_the_right_edge() {
    let mut backend = TerminalBackend::new(10, 3);
    backend.process(format!("{ALEF}{BET}\r\nls x").as_bytes());
    let screen = screen_layout(backend.term.grid(), 0, 3, true);
    let row = screen.row(0).expect("reordered");
    assert_eq!((row.visual_col(0), row.visual_col(1)), (9, 8));
    assert!(screen.row(1).is_none());
    assert_eq!(line_layout(backend.term.grid(), Line(0), true).as_ref(), screen.row(0));
    // Without detection the same line stays at the left edge.
    let fixed = screen_layout(backend.term.grid(), 0, 3, false);
    assert_eq!(fixed.visual_col(0, 0), 1);
}
