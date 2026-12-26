//! UI helper widgets: layout. Split out of widgets/mod.rs.

use iced::Widget as _;
use super::*;
/// Build a `Row` from elements written in left-to-right *reading order*,
/// reversing them when the active layout direction is RTL. Use anywhere the
/// physical placement of children should mirror with the layout setting
/// e.g. sidebar vs. content, leading/trailing icon pairs.
///
/// The `iced::widget::row!` macro takes positional children and can't be
/// reversed after construction, so callers that need direction-awareness
/// should switch to this helper instead.
pub fn dir_row<'a, M: 'a>(items: Vec<Element<'a, M>>) -> Row<iced::Element<'a, M>> {
    if crate::i18n::is_rtl_layout() {
        Row::with_children(items.into_iter().rev().collect::<Vec<_>>())
    } else {
        Row::with_children(items)
    }
}

/// Horizontal alignment for content that should hug the *leading* edge
/// `Left` under LTR, `Right` under RTL. Use on `Column::align_x`,
/// `Container::align_x`, or `text(...).align_x(...)` inside `Length::Fill`
/// regions where children would otherwise glue to the physical left edge.
pub fn dir_align_x() -> iced::alignment::Horizontal {
    if crate::i18n::is_rtl_layout() {
        iced::alignment::Horizontal::Right
    } else {
        iced::alignment::Horizontal::Left
    }
}

/// The x a popover anchored under `bounds` hangs from: the control's
/// LEADING edge (its left under LTR, its right under RTL). The overlay
/// renderer reads an anchor's `x` as the menu's leading edge and, under
/// RTL, ends the menu there, so handing it the control's left edge
/// under RTL drew the menu beside the control instead of under it.
pub fn leading_edge_x(bounds: iced::Rectangle) -> f32 {
    if crate::i18n::is_rtl_layout() {
        bounds.x + bounds.width
    } else {
        bounds.x
    }
}

/// Split the 1000-unit progress track into (filled, remaining) weights,
/// clamping anything out of range (NaN included, which compares false and
/// falls through `clamp` to the low end). A zero on either side means
/// "omit that segment", never "render it weightless": see
/// [`progress_track`] for why the difference matters.
fn track_portions(ratio: f32) -> (u16, u16) {
    let filled = (ratio.clamp(0.0, 1.0) * 1000.0) as u16;
    (filled, 1000u16.saturating_sub(filled))
}

/// A horizontal progress track: a filled leading segment over a muted
/// track, sized by `ratio` (0.0..=1.0) and rounded to a pill.
///
/// Use this rather than hand-rolling a two-`FillPortion` row. A zero
/// portion is NOT a zero-width child in iced: `Limits::resolve_width`
/// matches `Length::FillPortion(_)` with a wildcard (zero included) and
/// answers with the MAXIMUM width, while the flex pass reads a zero fill
/// factor as a static child and hands it the whole remaining space as its
/// limit. A `FillPortion(0)` segment therefore spans the entire track
/// instead of vanishing, which inverts both ends of every bar built that
/// way: empty reads as full, and full reads as empty (issue #107, where
/// 358 KB of a 4.4 GB transfer showed as complete). This helper omits a
/// weightless segment instead of rendering it.
///
/// The fill grows from the *leading* edge, so it mirrors under RTL.
pub fn progress_track<'a, M: 'a>(
    ratio: f32,
    height: f32,
    fill: Color,
    track: Color,
) -> Element<'a, M> {
    let radius = Radius::from(height / 2.0);
    let (filled, remaining) = track_portions(ratio);
    let mut segments: Vec<Element<'a, M>> = Vec::with_capacity(2);
    if filled > 0 {
        segments.push(
            container(Space::new())
                .width(Length::FillPortion(filled))
                .height(Length::Fixed(height))
                .style(move |_| container::Style {
                    background: Some(Background::Color(fill)),
                    border: Border { radius, ..Default::default() },
                    ..Default::default()
                })
                .boxed(),
        );
    }
    if remaining > 0 {
        segments.push(
            container(Space::new())
                .width(Length::FillPortion(remaining))
                .height(Length::Fixed(height))
                .boxed(),
        );
    }
    container(dir_row(segments).width(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .style(move |_| container::Style {
            background: Some(Background::Color(track)),
            border: Border { radius, ..Default::default() },
            ..Default::default()
        })
        .boxed()
}

/// Pick a column count for a card grid given the available content width.
/// Floor-divides slack by `min_card_width + h_gap`, clamped to `>= 1`.
/// Callers compute `available_width` from `window_size` minus the visible
/// chrome (left sidebar, optional right panel, padding).
pub fn card_grid_columns(available_width: f32, min_card_width: f32, h_gap: f32) -> usize {
    if available_width <= 0.0 || min_card_width <= 0.0 {
        return 1;
    }
    let n = ((available_width + h_gap) / (min_card_width + h_gap)).floor() as usize;
    n.max(1)
}

/// Distribute pre-built cards into rows of `cols` cards each. Cards must be
/// built with `Length::Fill` width so the row evenly divides the slack;
/// partial last rows are padded with invisible fillers so the trailing
/// card keeps the same per-card width as the full rows above.
///
/// Honours the active layout direction via `dir_row`, under RTL each
/// row's children are reversed, but the row order (top-to-bottom) stays
/// the same.
pub fn distribute_card_grid<'a, M: 'a>(
    cards: Vec<Element<'a, M>>,
    cols: usize,
    h_gap: f32,
    v_gap: f32,
) -> Element<'a, M> {
    use iced::widget::column;

    if cards.is_empty() {
        return Space::new().boxed();
    }
    let cols = cols.max(1);
    let mut grid_rows: Vec<Element<'a, M>> = Vec::new();
    let mut row_buf: Vec<Element<'a, M>> = Vec::with_capacity(cols);
    let total = cards.len();

    for (i, card) in cards.into_iter().enumerate() {
        row_buf.push(card);
        if row_buf.len() == cols {
            grid_rows.push(dir_row(std::mem::take(&mut row_buf)).spacing(h_gap).boxed());
            if i + 1 < total {
                grid_rows.push(Space::new().height(v_gap).boxed());
            }
        }
    }
    if !row_buf.is_empty() {
        while row_buf.len() < cols {
            row_buf.push(Space::new().width(Length::Fill).boxed());
        }
        grid_rows.push(dir_row(row_buf).spacing(h_gap).boxed());
    }
    column(grid_rows).width(Length::Fill).boxed()
}

/// Rows per block of [`windowed_rows`]: the unit that is built or left as
/// an empty space of the same height.
const WINDOW_BLOCK: usize = 16;

/// The blocks of a list of `total` rows, `pitch` px each (gap included),
/// that a viewport `height` px tall can reach from `scroll`, half a
/// viewport of margin on both sides. A scroll past the end reads as the
/// end, which is what the scrollable shows when its content shrinks.
fn window_blocks(total: usize, pitch: f32, scroll: f32, height: f32) -> std::ops::Range<usize> {
    let scroll = scroll.min(total as f32 * pitch - height).max(0.0);
    let block = WINDOW_BLOCK as f32 * pitch;
    let first = ((scroll - height / 2.0).max(0.0) / block) as usize;
    let last = ((scroll + height * 1.5) / block) as usize;
    first..(last + 1).min(total.div_ceil(WINDOW_BLOCK))
}

/// Where a list stands inside its scrollable, for [`windowed_rows`].
#[derive(Debug, Clone, Copy)]
pub struct ListWindow {
    /// The offset the scrollable last reported, less whatever stands above
    /// the list in it.
    pub scroll: f32,
    /// Any upper bound of the viewport's height: the window's will do.
    pub height: f32,
}

/// The rows of a long list inside a scrollable, only the ones near the
/// viewport built: a view, a layout and a draw of every row of a 20,000
/// file folder took 300 ms per mouse move. The rest are spaces of the same
/// height, so the scrollbar and every offset stay as with all rows there.
///
/// The list is cut in blocks of [`WINDOW_BLOCK`] rows and yields one
/// element per block whatever the scroll, so a row keeps its place in the
/// widget tree, and with it its state, while its block is built. `keep` is
/// a row that must stay built off screen too (one holding a text input).
///
/// Every row is `row_h` px tall with `gap` px between two of them; the
/// blocks go in a column with that same `gap` as its spacing.
pub fn windowed_rows<'a, M: 'a>(
    total: usize,
    row_h: f32,
    gap: f32,
    window: ListWindow,
    keep: Option<usize>,
    mut row: impl FnMut(usize) -> Element<'a, M>,
) -> Vec<Element<'a, M>> {
    let pitch = row_h + gap;
    let built = window_blocks(total, pitch, window.scroll, window.height);
    let keep = keep.map(|k| k / WINDOW_BLOCK);
    (0..total.div_ceil(WINDOW_BLOCK))
        .map(|block| {
            let start = block * WINDOW_BLOCK;
            let end = (start + WINDOW_BLOCK).min(total);
            if built.contains(&block) || keep == Some(block) {
                iced::widget::Column::with_children((start..end).map(&mut row).collect::<Vec<_>>())
                    .spacing(gap)
                    .boxed()
            } else {
                Space::new().height((end - start) as f32 * pitch - gap).boxed()
            }
        })
        .collect()
}

/// [`distribute_card_grid`] for a long grid inside a scrollable: `card(i)`
/// is asked only for the cards near the viewport ([`windowed_rows`]).
/// Every card is `card_h` px tall.
pub fn windowed_card_grid<'a, M: 'a>(
    total: usize,
    cols: usize,
    card_h: f32,
    gap: f32,
    window: ListWindow,
    mut card: impl FnMut(usize) -> Element<'a, M>,
) -> Element<'a, M> {
    let cols = cols.max(1);
    let rows = windowed_rows(total.div_ceil(cols), card_h, gap, window, None, |row| {
        let cells = (row * cols..(row + 1) * cols)
            .map(|i| {
                if i < total {
                    card(i)
                } else {
                    Space::new().width(Length::Fill).boxed()
                }
            })
            .collect();
        dir_row(cells).spacing(gap).height(card_h).boxed()
    });
    iced::widget::Column::with_children(rows).spacing(gap).width(Length::Fill).boxed()
}

#[cfg(test)]
mod tests {
    use super::{track_portions, window_blocks, WINDOW_BLOCK};
    use iced::advanced::layout::Limits;
    use iced::{Length, Size};

    /// The iced behavior `progress_track` is designed around: a zero fill
    /// portion is NOT a zero-width child. `resolve_width` matches
    /// `FillPortion(_)` with a wildcard, zero included, and answers with the
    /// maximum width. Rendering a weightless segment therefore paints it
    /// across the entire track, which is what made a 358 KB / 4.4 GB
    /// transfer read as complete (issue #107). If this ever changes
    /// upstream, omitting the weightless side becomes optional rather than
    /// load-bearing.
    #[test]
    fn zero_fill_portion_resolves_to_the_full_width_in_iced() {
        let limits = Limits::new(Size::ZERO, Size::new(1000.0, 4.0));
        assert_eq!(
            limits.resolve_width(Length::FillPortion(0), 0.0),
            1000.0,
            "a zero portion takes the whole track, so it must never be rendered"
        );
    }

    /// A transfer that has barely started weighs the filled side at zero,
    /// which the helper turns into an omitted segment rather than a full bar.
    #[test]
    fn a_barely_started_ratio_has_no_filled_segment() {
        // The reported case: 358.5 KB of 4.4 GB.
        let (filled, remaining) = track_portions(358_500.0 / 4_724_464_025.0);
        assert_eq!(filled, 0, "under 0.1% nothing may be drawn as filled");
        assert_eq!(remaining, 1000);
    }

    /// The symmetric end: at 100% the remainder weighs zero, so it is the
    /// remainder that must be omitted. Rendering it would hand the track to
    /// a transparent segment and read as an empty bar at completion.
    #[test]
    fn a_finished_ratio_has_no_remaining_segment() {
        assert_eq!(track_portions(1.0), (1000, 0));
    }

    /// Ordinary progress keeps both sides, and they always divide the same
    /// 1000-unit track, so the ratio drawn is the ratio computed.
    #[test]
    fn mid_range_splits_the_track_proportionally() {
        for (ratio, want_filled) in [(0.25_f32, 250u16), (0.5, 500), (0.999, 999)] {
            let (filled, remaining) = track_portions(ratio);
            assert_eq!(filled, want_filled, "ratio {ratio}");
            assert_eq!(filled + remaining, 1000, "ratio {ratio}");
        }
    }

    /// Out-of-range input cannot misdraw the bar: a negative, >1 or NaN
    /// ratio is clamped before it reaches the track.
    #[test]
    fn out_of_range_ratios_are_clamped() {
        assert_eq!(track_portions(-1.0), (0, 1000));
        assert_eq!(track_portions(5.0), (1000, 0));
        assert_eq!(track_portions(f32::NAN), (0, 1000), "NaN must not fill the bar");
    }

    /// Every row the viewport shows sits in a built block, at any scroll
    /// and list length, and a long list builds only a few of them.
    #[test]
    fn a_windowed_list_builds_what_the_viewport_shows() {
        let (pitch, height) = (28.0, 900.0);
        for total in [0_usize, 1, 15, 16, 17, 40, 1_000, 20_000] {
            let end = (total as f32 * pitch - height).max(0.0);
            for step in 0..=50 {
                let scroll = end * step as f32 / 50.0;
                let blocks = window_blocks(total, pitch, scroll, height);
                let first = (scroll / pitch) as usize;
                let last = (((scroll + height) / pitch).ceil() as usize).min(total);
                for row in first..last {
                    assert!(blocks.contains(&(row / WINDOW_BLOCK)), "{total} {scroll} {row}");
                }
                assert!(blocks.len() <= 6, "{total} {scroll}: {blocks:?}");
            }
        }
        // The offset outlives a list that shrank under it.
        assert!(window_blocks(100, pitch, 500_000.0, height).contains(&(99 / WINDOW_BLOCK)));
    }
}
