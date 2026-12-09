//! The remote desktop as the pane draws it: an RGBA framebuffer cut into
//! tiles, each with a generation that moves when the server repaints any
//! of its pixels.
//!
//! Measured in phase 0 of EMBEDDED_RDP_PLAN.md: a whole-frame image per
//! update costs the software renderer ~11 ms for any change, because a new
//! image handle makes the compositor redraw the whole frame; 256 px tiles
//! re-uploaded only where the server drew cost ~2 ms. The widget keeps one
//! image per tile and rebuilds only the tiles whose generation moved.

use std::sync::Arc;

/// Tile edge, in pixels.
pub const TILE: u16 = 256;

/// What the server says the pointer looks like and where it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PointerShape {
    /// The system's default arrow.
    #[default]
    Default,
    /// No pointer at all.
    Hidden,
    /// A bitmap the server sent.
    Bitmap(Arc<RemotePointer>),
}

/// A pointer bitmap: premultiplied RGBA, with its hotspot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePointer {
    pub width: u16,
    pub height: u16,
    pub hotspot_x: u16,
    pub hotspot_y: u16,
    pub rgba: Vec<u8>,
}

/// The shared framebuffer. One writer (the session task), one reader
/// (the widget), behind a mutex held only to copy pixels.
#[derive(Debug, Clone)]
pub struct RdpSurface {
    width: u16,
    height: u16,
    rgba: Vec<u8>,
    tile_generation: Vec<u64>,
    generation: u64,
    pointer: PointerShape,
    pointer_position: Option<(u16, u16)>,
}

impl RdpSurface {
    /// A black, opaque surface.
    pub fn new(width: u16, height: u16) -> Self {
        let mut surface = Self {
            width: 0,
            height: 0,
            rgba: Vec::new(),
            tile_generation: Vec::new(),
            generation: 0,
            pointer: PointerShape::Default,
            pointer_position: None,
        };
        surface.resize(width, height);
        surface
    }

    /// Start over at another size (the server's answer to the requested
    /// size, or a reactivation), every tile new.
    pub fn resize(&mut self, width: u16, height: u16) {
        self.width = width;
        self.height = height;
        self.rgba = opaque_black(usize::from(width) * usize::from(height));
        self.generation += 1;
        let tiles = usize::from(tiles_along(width)) * usize::from(tiles_along(height));
        self.tile_generation = vec![self.generation; tiles];
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    /// Moves whenever any pixel, the size or the pointer changes.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn tiles_x(&self) -> u16 {
        tiles_along(self.width)
    }

    pub fn tiles_y(&self) -> u16 {
        tiles_along(self.height)
    }

    /// `(x, y, width, height)` of a tile, in pixels.
    pub fn tile_rect(&self, tx: u16, ty: u16) -> (u16, u16, u16, u16) {
        let x = tx * TILE;
        let y = ty * TILE;
        (x, y, TILE.min(self.width - x), TILE.min(self.height - y))
    }

    /// The generation of the last change to a tile's pixels.
    pub fn tile_generation(&self, tx: u16, ty: u16) -> u64 {
        self.tile_generation[usize::from(ty) * usize::from(self.tiles_x()) + usize::from(tx)]
    }

    /// A tile's pixels, RGBA, row after row.
    pub fn tile_rgba(&self, tx: u16, ty: u16) -> Vec<u8> {
        let (x, y, w, h) = self.tile_rect(tx, ty);
        let stride = usize::from(self.width) * 4;
        let mut out = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
        for row in usize::from(y)..usize::from(y + h) {
            let start = row * stride + usize::from(x) * 4;
            out.extend_from_slice(&self.rgba[start..start + usize::from(w) * 4]);
        }
        out
    }

    /// One pixel, RGBA; outside the desktop (a size not taken yet), all
    /// zero.
    pub fn pixel(&self, x: u16, y: u16) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let at = (usize::from(y) * usize::from(self.width) + usize::from(x)) * 4;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2], self.rgba[at + 3]]
    }

    pub fn pointer(&self) -> &PointerShape {
        &self.pointer
    }

    pub fn pointer_position(&self) -> Option<(u16, u16)> {
        self.pointer_position
    }

    /// Copy what the decoder drew inside `rect` (inclusive edges, as the
    /// protocol reports them). The alpha is forced opaque: a desktop has
    /// no transparency, and the decoders leave that byte undefined, which
    /// an RGBA image would otherwise honour.
    pub(crate) fn copy_region(&mut self, image: &[u8], image_width: u16, rect: Region) {
        let Some(rect) = rect.clamped(self.width, self.height) else {
            return;
        };
        let src_stride = usize::from(image_width) * 4;
        let dst_stride = usize::from(self.width) * 4;
        for row in rect.top..=rect.bottom {
            let src = usize::from(row) * src_stride + usize::from(rect.left) * 4;
            let dst = usize::from(row) * dst_stride + usize::from(rect.left) * 4;
            let len = (usize::from(rect.right - rect.left) + 1) * 4;
            let Some(from) = image.get(src..src + len) else {
                return;
            };
            let to = &mut self.rgba[dst..dst + len];
            to.copy_from_slice(from);
            for alpha in to.iter_mut().skip(3).step_by(4) {
                *alpha = 0xff;
            }
        }
        self.generation += 1;
        let generation = self.generation;
        let tiles_x = usize::from(self.tiles_x());
        for ty in rect.top / TILE..=rect.bottom / TILE {
            for tx in rect.left / TILE..=rect.right / TILE {
                self.tile_generation[usize::from(ty) * tiles_x + usize::from(tx)] = generation;
            }
        }
    }

    pub(crate) fn set_pointer(&mut self, shape: PointerShape) {
        self.pointer = shape;
        self.generation += 1;
    }

    pub(crate) fn set_pointer_position(&mut self, x: u16, y: u16) {
        self.pointer_position = Some((x, y));
        self.generation += 1;
    }
}

/// An inclusive rectangle, as the protocol reports damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Region {
    pub left: u16,
    pub top: u16,
    pub right: u16,
    pub bottom: u16,
}

impl Region {
    /// The part of the rectangle inside a `width` x `height` surface.
    fn clamped(self, width: u16, height: u16) -> Option<Self> {
        if width == 0 || height == 0 || self.left > self.right || self.top > self.bottom {
            return None;
        }
        if self.left >= width || self.top >= height {
            return None;
        }
        Some(Self {
            left: self.left,
            top: self.top,
            right: self.right.min(width - 1),
            bottom: self.bottom.min(height - 1),
        })
    }
}

fn tiles_along(pixels: u16) -> u16 {
    pixels.div_ceil(TILE)
}

fn opaque_black(pixels: usize) -> Vec<u8> {
    let mut rgba = vec![0u8; pixels * 4];
    for alpha in rgba.iter_mut().skip(3).step_by(4) {
        *alpha = 0xff;
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u16, height: u16, rgba: [u8; 4]) -> Vec<u8> {
        rgba.repeat(usize::from(width) * usize::from(height))
    }

    #[test]
    fn a_new_surface_is_opaque_black_in_whole_tiles() {
        let surface = RdpSurface::new(600, 300);
        assert_eq!((surface.tiles_x(), surface.tiles_y()), (3, 2));
        assert_eq!(surface.tile_rect(2, 1), (512, 256, 88, 44));
        assert_eq!(surface.pixel(599, 299), [0, 0, 0, 255]);
        assert_eq!(surface.tile_rgba(2, 1).len(), 88 * 44 * 4);
    }

    #[test]
    fn a_repaint_moves_only_the_tiles_it_touches_and_is_opaque() {
        let mut surface = RdpSurface::new(600, 300);
        let before: Vec<u64> = (0..3).map(|tx| surface.tile_generation(tx, 0)).collect();
        // The decoder leaves alpha at 0; the surface must not keep it.
        let frame = image(600, 300, [10, 20, 30, 0]);
        surface.copy_region(&frame, 600, Region { left: 250, top: 10, right: 260, bottom: 20 });
        assert_eq!(surface.pixel(255, 15), [10, 20, 30, 255]);
        assert_eq!(surface.pixel(249, 15), [0, 0, 0, 255]);
        assert_ne!(surface.tile_generation(0, 0), before[0]);
        assert_ne!(surface.tile_generation(1, 0), before[1]);
        assert_eq!(surface.tile_generation(2, 0), before[2]);
        assert_eq!(surface.tile_generation(0, 1), before[0], "a row below was not touched");
    }

    #[test]
    fn damage_outside_the_surface_is_clipped_never_a_panic() {
        let mut surface = RdpSurface::new(100, 100);
        let frame = image(100, 100, [1, 2, 3, 4]);
        let generation = surface.generation();
        surface.copy_region(&frame, 100, Region { left: 90, top: 90, right: 500, bottom: 500 });
        assert_eq!(surface.pixel(99, 99), [1, 2, 3, 255]);
        surface.copy_region(&frame, 100, Region { left: 200, top: 0, right: 300, bottom: 10 });
        surface.copy_region(&frame, 100, Region { left: 10, top: 0, right: 5, bottom: 10 });
        assert_eq!(surface.generation(), generation + 1, "nothing to copy moved the generation");
    }

    #[test]
    fn a_resize_starts_over() {
        let mut surface = RdpSurface::new(100, 100);
        let generation = surface.generation();
        surface.resize(300, 200);
        assert_eq!((surface.width(), surface.height()), (300, 200));
        assert!(surface.generation() > generation);
        assert_eq!(surface.tile_generation(1, 0), surface.generation());
    }
}
