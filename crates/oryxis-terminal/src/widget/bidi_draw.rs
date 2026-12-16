//! Drawing a right-to-left run of the grid (see `crate::bidi`).
//!
//! A glyph per cell cannot draw Arabic: each letter would be shaped
//! alone, in its isolated form, and a joined script falls apart (issue
//! #305). So the cells of one RTL run (`RowBidi::islands`) are handed to
//! the shaper as ONE string, in logical order, and the shaper joins the
//! letters, mirrors the brackets and reorders the run itself. The shaped
//! run is then stretched horizontally to the exact width of the cells it
//! stands for, so the grid around it keeps its columns: the shaped
//! natural width over the cells' width is the horizontal scale. A scaled
//! glyph cannot come from the renderer's glyph atlas, so the run is drawn
//! from the glyph OUTLINES, scaled while the path is built and filled
//! once per piece. The outlines come from a swash cache that lives as
//! long as the render thread (`OUTLINES`): `Text::draw_with`, the
//! canvas's own outline path, builds a fresh cache on every call, which
//! MEASURED about 1 ms of a line's 3 ms. The rest is tessellating the
//! outlines (1.5 ms per 138-column line, twice with the stroke widening),
//! so each visible row's runs are their OWN cached layer (`RtlLayer`),
//! keyed by what they draw: the grid pass only PLANS the pieces
//! (`plan_island` into `RowRtl`), and a row is tessellated again only
//! when its pieces change. A cursor blink, a selection drag or typing on
//! another line no longer redraws a screen of Arabic (MEASURED 120 ms
//! per grid rebuild for a full screen before the split). The layer sits
//! over the grid, so a right-to-left glyph draws above the block caret
//! and the scrollbar.
//!
//! Colours: a run holding several (a highlighted number, a search match)
//! is drawn in pieces of one colour each (`pieces`), so every cell keeps
//! its colour exactly; the letters on the two sides of a colour change
//! are shaped apart, joined in form by a ZERO WIDTH JOINER each.

use super::*;
use crate::bidi::{island_text, RowBidi};
use iced::advanced::graphics::text::cosmic_text;
use std::ops::Range;

/// One drawn cell of an island, captured by the cell pass.
pub(super) struct IslandCell {
    pub(super) col: u16,
    pub(super) glyph: char,
    /// Byte range of its combining marks in the frame's marks buffer.
    pub(super) marks: (u32, u32),
    pub(super) fg: Color,
    pub(super) wide: bool,
}

/// What the grid pass plans every run of one frame with.
pub(super) struct IslandStyle<'m> {
    /// The frame's combining-marks buffer (`IslandCell::marks`).
    pub(super) marks: &'m str,
    pub(super) cell_w: f32,
    /// Left edge of visual column 0.
    pub(super) pad_x: f32,
    /// Colour of a blank inside the run that no cell coloured.
    pub(super) default_fg: Color,
}

/// The face every run is drawn with.
#[derive(Clone, Copy)]
pub(super) struct RunFont {
    pub(super) font: Font,
    pub(super) font_size: f32,
    /// The grid's stroke widening (`TerminalView::with_text_dilation`).
    pub(super) dilation: f32,
}

/// One string of a right-to-left run, planned by the grid pass: drawn
/// with its left edge at `x0` and its top at `y`, stretched to `target`
/// pixels.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PieceSpec {
    text: String,
    x0: f32,
    y: f32,
    target: f32,
    fg: Color,
}

/// The planned pieces of one visible row.
#[derive(Debug, Default)]
pub(super) struct RowRtl {
    pub(super) row: u16,
    pub(super) pieces: Vec<PieceSpec>,
}

/// The cached drawing of one row's pieces, and the digest of what it drew.
#[derive(Default)]
pub(super) struct RtlLayer {
    row: u16,
    key: u64,
    cache: iced::widget::canvas::Cache,
}

/// Digest of everything a row's layer draws.
fn layer_key(pieces: &[PieceSpec], font: RunFont) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    font.font.hash(&mut h);
    font.font_size.to_bits().hash(&mut h);
    font.dilation.to_bits().hash(&mut h);
    for p in pieces {
        p.text.hash(&mut h);
        for v in [p.x0, p.y, p.target, p.fg.r, p.fg.g, p.fg.b, p.fg.a] {
            v.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

/// The layers of the planned rows, each tessellated again only when its
/// row's pieces changed; layers of rows that no longer hold right-to-left
/// text are dropped.
pub(super) fn draw_layers(
    renderer: &Renderer,
    size: Size,
    rows: &[RowRtl],
    layers: &mut Vec<RtlLayer>,
    font: RunFont,
) -> Vec<Geometry> {
    layers.retain(|l| rows.iter().any(|r| r.row == l.row));
    rows.iter()
        .map(|row| {
            let key = layer_key(&row.pieces, font);
            let index = match layers.iter().position(|l| l.row == row.row) {
                Some(i) => i,
                None => {
                    layers.push(RtlLayer { row: row.row, key, ..Default::default() });
                    layers.len() - 1
                }
            };
            let layer = &mut layers[index];
            if layer.key != key {
                layer.key = key;
                layer.cache.clear();
            }
            layer.cache.draw(renderer, size, |frame| {
                for piece in &row.pieces {
                    draw_stretched(frame, piece, font);
                }
            })
        })
        .collect()
}

/// Glyph outlines kept across frames, on the render thread. Capped by a
/// count of glyphs asked for (a glyph is one font, glyph id, size and
/// subpixel position): a run of new sizes or fonts starts it over.
struct OutlineCache {
    swash: cosmic_text::SwashCache,
    entries: usize,
}

/// Distinct glyphs kept before the cache starts over (CHOSEN: four
/// subpixel positions of a few hundred glyphs at a few sizes).
const OUTLINE_CACHE_GLYPHS: usize = 4096;

thread_local! {
    static OUTLINES: std::cell::RefCell<OutlineCache> = std::cell::RefCell::new(OutlineCache {
        swash: cosmic_text::SwashCache::new(),
        entries: 0,
    });
}

/// `text` shaped as the terminal's text is (`fill_text`'s settings: top
/// aligned, the default line height), on one line.
fn shape(text: &str, style: RunFont) -> iced::advanced::graphics::text::Paragraph {
    use iced::advanced::text::Paragraph as _;
    iced::advanced::graphics::text::Paragraph::with_text(iced::advanced::text::Text {
        content: text,
        bounds: Size::new(f32::INFINITY, f32::INFINITY),
        size: Pixels(style.font_size),
        line_height: iced::advanced::text::LineHeight::default(),
        font: style.font,
        align_x: iced::advanced::text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: iced::advanced::text::Shaping::Advanced,
        wrapping: iced::advanced::text::Wrapping::None,
        ellipsis: iced::advanced::text::Ellipsis::default(),
        hint_factor: None,
    })
}

/// Draw a planned piece: its text stretched horizontally to its cells.
/// A glyph without an outline (a colour emoji) is drawn from the atlas at
/// its stretched place, unscaled.
fn draw_stretched(frame: &mut Frame, piece: &PieceSpec, style: RunFont) {
    use iced::advanced::text::Paragraph as _;
    let PieceSpec { text, x0, y, target, fg } = piece;
    let (x0, y, target, fg) = (*x0, *y, *target, *fg);
    let paragraph = shape(text, style);
    let natural = paragraph.min_width();
    // An empty measurement (nothing found to draw) keeps the natural size.
    let scale_x = if natural > 0.5 { target / natural } else { 1.0 };
    let mut unoutlined: Vec<(f32, std::ops::Range<usize>)> = Vec::new();
    let path = OUTLINES.with_borrow_mut(|cache| {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        iced::widget::canvas::Path::new(|builder| {
            for run in paragraph.buffer().layout_runs() {
                for glyph in run.glyphs {
                    let physical = glyph.physical((0.0, 0.0), 1.0);
                    let gx = glyph.x + glyph.x_offset;
                    let gy = y + glyph.y_offset + run.line_y;
                    let point = |px: f32, py: f32| Point::new(x0 + (gx + px) * scale_x, gy - py);
                    cache.entries += usize::from(!cache.swash.outline_command_cache.contains_key(&physical.cache_key));
                    let Some(commands) = cache.swash.get_outline_commands(fonts.raw(), physical.cache_key)
                    else {
                        unoutlined.push((x0 + gx * scale_x, glyph.start..glyph.end));
                        continue;
                    };
                    for command in commands {
                        match *command {
                            cosmic_text::Command::MoveTo(p) => builder.move_to(point(p.x, p.y)),
                            cosmic_text::Command::LineTo(p) => builder.line_to(point(p.x, p.y)),
                            cosmic_text::Command::CurveTo(a, b, to) => builder.bezier_curve_to(
                                point(a.x, a.y),
                                point(b.x, b.y),
                                point(to.x, to.y),
                            ),
                            cosmic_text::Command::QuadTo(c, to) => {
                                builder.quadratic_curve_to(point(c.x, c.y), point(to.x, to.y));
                            }
                            cosmic_text::Command::Close => builder.close(),
                        }
                    }
                }
            }
        })
    });
    OUTLINES.with_borrow_mut(|cache| {
        if cache.entries > OUTLINE_CACHE_GLYPHS {
            cache.swash = cosmic_text::SwashCache::new();
            cache.entries = 0;
        }
    });
    frame.fill(&path, fg);
    if style.dilation > 0.0 {
        // The grid's stroke widening (`with_text_dilation`), as every
        // other glyph gets it.
        frame.with_save(|f| {
            f.translate(iced::Vector::new(style.dilation, 0.0));
            f.fill(&path, fg);
        });
    }
    for (x, range) in unoutlined {
        if let Some(cluster) = text.get(range) {
            frame.fill_text(CanvasText {
                content: cluster.to_string(),
                position: Point::new(x, y),
                color: fg,
                size: Pixels(style.font_size),
                font: style.font,
                align_x: alignment::Horizontal::Left.into(),
                align_y: alignment::Vertical::Top,
                ..Default::default()
            });
        }
    }
}

/// Plan the run `island` of a row whose layout is `layout`, its top at
/// `y`, into `out`. `cells` are the island's drawn cells in logical
/// order (blanks the cell pass skipped are absent).
pub(super) fn plan_island(
    layout: &RowBidi,
    island: &Range<u16>,
    cells: &[IslandCell],
    y: f32,
    style: &IslandStyle<'_>,
    out: &mut Vec<PieceSpec>,
) {
    // Every column of the run, in logical order, with what it shows and
    // its colour; a column the cell pass skipped is a blank, coloured
    // like the cell before it so it does not cut a piece in two. A wide
    // glyph's spacer column is no character of its own.
    let mut entries: Vec<Entry<'_>> = Vec::with_capacity(island.len());
    let mut next = cells.iter().peekable();
    let mut last_fg = style.default_fg;
    let mut skip_spacer = false;
    for col in island.clone() {
        if skip_spacer {
            skip_spacer = false;
            continue;
        }
        match next.peek() {
            Some(cell) if cell.col == col => {
                let mark_str = &style.marks[cell.marks.0 as usize..cell.marks.1 as usize];
                entries.push((col, cell.glyph, mark_str, cell.fg, cell.wide));
                last_fg = cell.fg;
                skip_spacer = cell.wide;
                next.next();
            }
            _ => entries.push((col, ' ', "", last_fg, false)),
        }
    }
    if entries.iter().all(|&(_, c, m, _, _)| (c == ' ' || c == '\0') && m.is_empty()) {
        return;
    }

    let inked = |i: usize| entries.get(i).is_some_and(|&(_, c, _, _, _)| c != ' ' && c != '\0');
    for piece in pieces(layout, &entries) {
        // A cut between two letters keeps their joining forms: a ZERO
        // WIDTH JOINER stands in for the letter across the cut on each
        // side, so the shaper picks the medial / final / initial form the
        // whole word would have had.
        let join_before = piece.start > 0 && inked(piece.start - 1) && inked(piece.start);
        let join_after = inked(piece.end - 1) && inked(piece.end);
        let cells = &entries[piece];
        if cells.iter().all(|&(_, c, m, _, _)| (c == ' ' || c == '\0') && m.is_empty()) {
            continue;
        }
        let (lo, hi) = visual_extent(layout, cells);
        let mut text = island_text(cells.iter().map(|&(_, c, m, _, _)| (c, m)));
        if join_before {
            // After the leading RIGHT-TO-LEFT MARK.
            text.insert(RLM_LEN, ZWJ);
        }
        if join_after {
            text.push(ZWJ);
        }
        out.push(PieceSpec {
            text,
            x0: style.pad_x + f32::from(lo) * style.cell_w,
            y,
            target: f32::from(hi - lo) * style.cell_w,
            fg: cells[0].3,
        });
    }
}

const ZWJ: char = '\u{200D}';
/// Byte length of the RIGHT-TO-LEFT MARK `island_text` opens with.
const RLM_LEN: usize = '\u{200F}'.len_utf8();

/// One cell of a run: column, glyph, marks, colour, double width.
type Entry<'m> = (u16, char, &'m str, Color, bool);

/// The visual columns `[lo, hi)` the cells cover.
fn visual_extent(layout: &RowBidi, cells: &[Entry<'_>]) -> (u16, u16) {
    let mut lo = u16::MAX;
    let mut hi = 0;
    for &(col, _, _, _, wide) in cells {
        let v = layout.visual_col(col);
        let w = if wide { 2 } else { 1 };
        lo = lo.min(v);
        hi = hi.max(v + w);
    }
    (lo, hi)
}

/// The pieces of a run drawn as one shaped string each, as index ranges
/// into `cells` (logical order). A piece is a stretch of one colour, so
/// a highlight keeps its own colour; the letters on both sides of a
/// colour change are shaped apart (a ZERO WIDTH JOINER on each side of
/// the cut keeps their joining forms). Shaping the whole run once per
/// colour, each pass clipped to its cells, was the first design; MEASURED
/// in the harness, nothing drawn inside `Frame::with_clip` on the grid's
/// frame reached the screen, a plain rectangle under a 5000 px clip
/// included, whatever the coordinates. A stretch whose cells are not
/// side by side on screen (a colour change in the middle of a nested
/// number) is cut again where they part.
fn pieces(layout: &RowBidi, cells: &[Entry<'_>]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut start = 0;
    while start < cells.len() {
        let fg = cells[start].3;
        let mut end = start + 1;
        while end < cells.len() && cells[end].3 == fg {
            end += 1;
        }
        let (lo, hi) = visual_extent(layout, &cells[start..end]);
        let width: u16 = cells[start..end].iter().map(|c| if c.4 { 2 } else { 1 }).sum();
        if hi - lo == width {
            // Side by side on screen: the shaper reorders inside it the
            // way the layout did.
            out.push(start..end);
        } else {
            // Cut where the next cell does not touch the piece so far.
            let mut piece = start;
            let (mut plo, mut phi) = visual_extent(layout, &cells[start..start + 1]);
            for i in start + 1..end {
                let (clo, chi) = visual_extent(layout, &cells[i..i + 1]);
                if chi == plo || clo == phi {
                    plo = plo.min(clo);
                    phi = phi.max(chi);
                } else {
                    out.push(piece..i);
                    piece = i;
                    (plo, phi) = (clo, chi);
                }
            }
            out.push(piece..end);
        }
        start = end;
    }
    out
}

#[cfg(test)]
#[path = "bidi_draw_tests.rs"]
mod tests;
