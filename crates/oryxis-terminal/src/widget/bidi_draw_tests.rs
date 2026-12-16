use super::*;
use crate::bidi::{layout_paragraph, Slot};

const ALEF: char = 'א';
const BET: char = 'ב';

fn layout_of(text: &str, cols: usize) -> RowBidi {
    let mut slots: Vec<Slot> = text.chars().map(Slot::Narrow).collect();
    slots.resize(cols, Slot::Narrow(' '));
    layout_paragraph(std::slice::from_ref(&slots), 0..1)
        .and_then(|mut rows| rows.remove(0))
        .expect("has RTL")
}

const PLAIN: Color = Color::WHITE;
const TINT: Color = Color::BLACK;

#[test]
fn a_run_of_one_colour_is_one_piece_however_its_directions_nest() {
    // ALEF, space, "12", space, BET: the number nests at level 2, and the
    // shaper reorders inside the one string the way the layout did.
    let text = format!("{ALEF} 12 {BET}");
    let layout = layout_of(&text, 8);
    let cells: Vec<Entry<'_>> =
        text.chars().enumerate().map(|(i, c)| (i as u16, c, "", PLAIN, false)).collect();
    assert_eq!(pieces(&layout, &cells), vec![0..cells.len()]);
}

#[test]
fn a_colour_change_cuts_the_run_and_each_piece_is_side_by_side_on_screen() {
    // The number tinted (a highlight rule, a search match): its own piece.
    let text = format!("{ALEF} 12 {BET}");
    let layout = layout_of(&text, 8);
    let cells: Vec<Entry<'_>> = text
        .chars()
        .enumerate()
        .map(|(i, c)| (i as u16, c, "", if c.is_ascii_digit() { TINT } else { PLAIN }, false))
        .collect();
    let got = pieces(&layout, &cells);
    assert_eq!(got, vec![0..2, 2..4, 4..6]);
    for piece in got {
        let (lo, hi) = visual_extent(&layout, &cells[piece.clone()]);
        assert_eq!(usize::from(hi - lo), piece.len(), "piece {piece:?} is contiguous");
    }
}

#[test]
fn a_one_colour_stretch_whose_cells_part_on_screen_is_cut_where_they_part() {
    // Drawn as BET, blank, "12", blank, ALEF. A tint over ALEF, the blank
    // and "1" is one logical stretch but lands in two places (ALEF and its
    // blank on the right, "1" in the middle), and the plain "2", blank,
    // BET stretch the same way: each is cut where its cells part.
    let text = format!("{ALEF} 12 {BET}");
    let layout = layout_of(&text, 8);
    let cells: Vec<Entry<'_>> = text
        .chars()
        .enumerate()
        .map(|(i, c)| (i as u16, c, "", if i < 3 { TINT } else { PLAIN }, false))
        .collect();
    let got = pieces(&layout, &cells);
    assert_eq!(got, vec![0..2, 2..3, 3..4, 4..6]);
    for piece in got {
        let (lo, hi) = visual_extent(&layout, &cells[piece.clone()]);
        assert_eq!(usize::from(hi - lo), piece.len(), "piece {piece:?} is contiguous");
    }
}
