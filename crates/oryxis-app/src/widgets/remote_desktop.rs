//! The remote desktop in a pane: the session's tiled framebuffer drawn as
//! images, scaled to fit with its aspect kept (bars, never a stretch).
//!
//! Phase 0 of EMBEDDED_RDP_PLAN.md picked this over a shader: it works on
//! both renderers (a custom shader primitive draws nothing on vello_cpu,
//! which serves machines without a GPU and the harness), and 256 px tiles
//! rebuilt only where the server drew keep the software renderer's damage
//! to what changed. A tile's image is loaded when it is rebuilt (wgpu
//! uploads a handle it has never seen in the background and would draw
//! nothing for it that frame) and its allocation is held until the tile
//! changes again.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use iced::advanced::image::Renderer as _;
use iced::advanced::widget::{Tree, Widget};
use iced::advanced::{layout, mouse, renderer, Layout, Renderer as _};
use iced::{Color, Element, Length, Rectangle, Size, Theme};

use oryxis_rdp::RdpSurface;

/// The images of one surface's tiles, kept between frames.
#[derive(Default)]
pub(crate) struct TileCache(RefCell<Tiles>);

#[derive(Default)]
struct Tiles {
    size: (u16, u16),
    tiles: Vec<Option<Tile>>,
}

struct Tile {
    generation: u64,
    handle: iced::advanced::image::Handle,
    _allocation: Option<iced::advanced::image::Allocation>,
}

/// Where a tile at `(x, y)`, `w` x `h` desktop pixels, lands on screen.
/// Both edges are rounded to whole pixels from the tile's own desktop
/// coordinates, so neighbouring tiles share an edge exactly: left
/// fractional, each tile's filtered edge leaves a visible seam.
pub(crate) fn tile_on_screen(area: Rectangle, scale: f32, x: u16, y: u16, w: u16, h: u16) -> Rectangle {
    let left = (area.x + f32::from(x) * scale).round();
    let top = (area.y + f32::from(y) * scale).round();
    let right = (area.x + f32::from(x + w) * scale).round();
    let bottom = (area.y + f32::from(y + h) * scale).round();
    Rectangle { x: left, y: top, width: right - left, height: bottom - top }
}

/// Where a `width` x `height` desktop lands inside `bounds`: as large as
/// fits with its aspect kept, centred.
pub(crate) fn fit(bounds: Rectangle, width: u16, height: u16) -> (Rectangle, f32) {
    if width == 0 || height == 0 || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return (Rectangle { width: 0.0, height: 0.0, ..bounds }, 0.0);
    }
    let scale = (bounds.width / f32::from(width)).min(bounds.height / f32::from(height));
    let (w, h) = (f32::from(width) * scale, f32::from(height) * scale);
    let area = Rectangle {
        x: bounds.x + (bounds.width - w) / 2.0,
        y: bounds.y + (bounds.height - h) / 2.0,
        width: w,
        height: h,
    };
    (area, scale)
}

struct RemoteDesktopView<'a> {
    surface: &'a Arc<Mutex<RdpSurface>>,
    tiles: &'a TileCache,
    wake: &'a AtomicBool,
}

impl iced::advanced::widget::Meta for RemoteDesktopView<'_> {}

impl<Message> Widget<Message, Theme, iced::Renderer> for RemoteDesktopView<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &iced::Renderer, limits: &layout::Limits) {
        tree.size = layout::atomic(limits, Length::Fill, Length::Fill);
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        renderer.fill_quad(renderer::Quad { bounds, ..Default::default() }, Color::BLACK);
        let Ok(surface) = self.surface.lock() else {
            return;
        };
        // This frame reads the surface: the next change wakes the app again.
        self.wake.store(false, Ordering::Release);
        let (width, height) = (surface.width(), surface.height());
        let (area, scale) = fit(bounds, width, height);
        if scale <= 0.0 {
            return;
        }
        let mut cache = self.tiles.0.borrow_mut();
        let count = usize::from(surface.tiles_x()) * usize::from(surface.tiles_y());
        if cache.size != (width, height) || cache.tiles.len() != count {
            cache.size = (width, height);
            cache.tiles = (0..count).map(|_| None).collect();
        }
        for ty in 0..surface.tiles_y() {
            for tx in 0..surface.tiles_x() {
                let slot = usize::from(ty) * usize::from(surface.tiles_x()) + usize::from(tx);
                let generation = surface.tile_generation(tx, ty);
                let (x, y, w, h) = surface.tile_rect(tx, ty);
                let stale = cache.tiles[slot].as_ref().is_none_or(|t| t.generation != generation);
                if stale {
                    let handle =
                        iced::advanced::image::Handle::from_rgba(u32::from(w), u32::from(h), surface.tile_rgba(tx, ty));
                    let allocation = renderer.load_image(&handle).ok();
                    cache.tiles[slot] = Some(Tile { generation, handle, _allocation: allocation });
                }
                let Some(tile) = &cache.tiles[slot] else {
                    continue;
                };
                let tile_bounds = tile_on_screen(area, scale, x, y, w, h);
                renderer.draw_image(
                    iced::advanced::image::Image::new(tile.handle.clone()),
                    tile_bounds,
                    bounds,
                );
            }
        }
    }
}

/// The remote desktop of a pane.
pub(crate) fn remote_desktop_view<'a, Message: 'a>(
    surface: &'a Arc<Mutex<RdpSurface>>,
    tiles: &'a TileCache,
    wake: &'a AtomicBool,
) -> Element<'a, Message> {
    use iced::Widget as _;
    RemoteDesktopView { surface, tiles, wake }.boxed()
}

#[cfg(test)]
mod tests {
    use super::fit;
    use iced::Rectangle;

    #[test]
    fn neighbouring_tiles_share_their_edges_exactly() {
        let area = Rectangle { x: 144.3, y: 42.0, width: 911.0, height: 683.0 };
        let scale = 911.0 / 640.0;
        let left = super::tile_on_screen(area, scale, 0, 0, 256, 256);
        let right = super::tile_on_screen(area, scale, 256, 0, 256, 256);
        let below = super::tile_on_screen(area, scale, 0, 256, 256, 224);
        assert_eq!(left.x + left.width, right.x);
        assert_eq!(left.y + left.height, below.y);
        assert_eq!(left.x.fract(), 0.0);
    }

    #[test]
    fn a_desktop_fits_with_its_aspect_and_bars() {
        // Wider pane: bars left and right.
        let (area, scale) = fit(Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 480.0 }, 640, 480);
        assert_eq!(scale, 1.0);
        assert_eq!((area.x, area.width, area.height), (180.0, 640.0, 480.0));
        // Taller pane: bars above and below, scaled down.
        let (area, scale) = fit(Rectangle { x: 10.0, y: 0.0, width: 320.0, height: 1000.0 }, 640, 480);
        assert_eq!(scale, 0.5);
        assert_eq!((area.x, area.y, area.height), (10.0, 380.0, 240.0));
        // Nothing to draw into.
        assert_eq!(fit(Rectangle::default(), 640, 480).1, 0.0);
    }
}
