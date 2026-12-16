use super::*;
use crate::bidi::{layout_paragraph, Slot};

const ALEF: char = 'א';
const BET: char = 'ב';
const GIMEL: char = 'ג';

fn layout_of(text: &str, cols: usize) -> RowBidi {
    let mut slots: Vec<Slot> = text.chars().map(Slot::Narrow).collect();
    slots.resize(cols, Slot::Narrow(' '));
    layout_paragraph(std::slice::from_ref(&slots), 0..1, false)
        .and_then(|mut rows| rows.remove(0))
        .expect("has RTL")
}

const PLAIN: Color = Color::WHITE;
const TINT: Color = Color::BLACK;

fn entries(text: &str, tint: impl Fn(usize) -> bool) -> Vec<Entry<'_>> {
    text.chars()
        .enumerate()
        .map(|(i, c)| (i as u16, c, "", if tint(i) { TINT } else { PLAIN }, false))
        .collect()
}

#[test]
fn a_run_of_one_colour_is_one_piece() {
    let text = format!("{ALEF}{BET} {GIMEL}");
    assert_eq!(pieces(&entries(&text, |_| false)), vec![0..4]);
}

#[test]
fn a_colour_change_cuts_the_run_and_each_piece_is_side_by_side_on_screen() {
    // BET tinted (a highlight rule, a search match): its own piece.
    let text = format!("{ALEF}{BET}{GIMEL} ");
    let layout = layout_of(&text, 8);
    let island = layout.islands()[0].clone();
    let cells = entries(&text, |i| i == 1);
    let cells = &cells[usize::from(island.start)..usize::from(island.end)];
    let got = pieces(cells);
    assert_eq!(got, vec![0..1, 1..2, 2..cells.len()]);
    for piece in got {
        let (lo, hi) = visual_extent(&layout, &cells[piece.clone()]);
        assert_eq!(usize::from(hi - lo), piece.len(), "piece {piece:?} is contiguous");
    }
}

#[test]
fn a_number_between_right_to_left_words_ends_the_run() {
    // ALEF, blank, "12", blank, BET: the number is drawn cell by cell, so
    // the shaper is never handed a string whose order it could decide
    // differently from the layout.
    let text = format!("{ALEF} 12 {BET}");
    let layout = layout_of(&text, 8);
    assert_eq!(layout.islands(), &[0..1, 5..6]);
    for island in layout.islands() {
        let cells = entries(&text, |_| false);
        let cells = &cells[usize::from(island.start)..usize::from(island.end)];
        let (lo, hi) = visual_extent(&layout, cells);
        assert_eq!(usize::from(hi - lo), cells.len(), "island {island:?} is contiguous");
    }
}
