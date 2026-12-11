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
use iced::advanced::widget::{tree, Tree, Widget};
use iced::advanced::{layout, mouse, renderer, Layout, Renderer as _, Shell};
use iced::{Color, Element, Event, Length, Point, Rectangle, Size, Theme};

use oryxis_rdp::{PointerShape, RdpInput, RdpInputSender, RdpMouseButton, RdpSurface, RemotePointer};

/// The images of one surface's tiles, kept between frames.
#[derive(Default)]
pub(crate) struct TileCache(RefCell<Tiles>);

#[derive(Default)]
struct Tiles {
    size: (u16, u16),
    tiles: Vec<Option<Tile>>,
    /// The server's pointer as an image, kept with the `Arc` it was made
    /// from (compared by identity: a new shape is a new `Arc`).
    pointer: Option<PointerImage>,
}

struct PointerImage {
    source: Arc<RemotePointer>,
    handle: iced::advanced::image::Handle,
    _allocation: Option<iced::advanced::image::Allocation>,
}

/// Where the server's pointer is drawn for the local pointer at `at`: its
/// hot spot under `at`, scaled like the picture.
pub(crate) fn pointer_on_screen(scale: f32, at: Point, pointer: &RemotePointer) -> Rectangle {
    Rectangle {
        x: at.x - f32::from(pointer.hotspot_x) * scale,
        y: at.y - f32::from(pointer.hotspot_y) * scale,
        width: f32::from(pointer.width) * scale,
        height: f32::from(pointer.height) * scale,
    }
}

struct Tile {
    generation: u64,
    handle: iced::advanced::image::Handle,
    _allocation: Option<iced::advanced::image::Allocation>,
}

/// Where a tile at `(x, y)`, `w` x `h` desktop pixels, lands on screen.
/// Both edges are rounded to whole PHYSICAL pixels (`density` per logical
/// one, the window's scale factor) from the tile's own desktop
/// coordinates, so neighbouring tiles share an edge exactly: left
/// fractional, each tile's filtered edge leaves a visible seam, and a
/// desktop asked for at the window's density lands one desktop pixel on
/// one screen pixel.
pub(crate) fn tile_on_screen(area: Rectangle, scale: f32, density: f32, x: u16, y: u16, w: u16, h: u16) -> Rectangle {
    let snap = |v: f32| (v * density).round() / density;
    let left = snap(area.x + f32::from(x) * scale);
    let top = snap(area.y + f32::from(y) * scale);
    let right = snap(area.x + f32::from(x + w) * scale);
    let bottom = snap(area.y + f32::from(y + h) * scale);
    Rectangle { x: left, y: top, width: right - left, height: bottom - top }
}

/// The window's scale factor as the protocol says a scale: percent.
pub(crate) fn scale_percent(density: f32) -> u32 {
    if density.is_finite() && density > 0.0 { (density * 100.0).round() as u32 } else { 100 }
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

/// The desktop pixel under a point of the screen: `None` over the bars,
/// unless `clamp` (a drag the desktop is holding), which pins the point to
/// the nearest edge instead.
fn desktop_point(bounds: Rectangle, width: u16, height: u16, at: Point, clamp: bool) -> Option<(u16, u16)> {
    let (area, scale) = fit(bounds, width, height);
    if scale <= 0.0 || width == 0 || height == 0 || (!clamp && !area.contains(at)) {
        return None;
    }
    let x = ((at.x - area.x) / scale).floor().clamp(0.0, f32::from(width - 1)) as u16;
    let y = ((at.y - area.y) / scale).floor().clamp(0.0, f32::from(height - 1)) as u16;
    Some((x, y))
}

/// What the widget remembers between events: the buttons it sent a press
/// for (their release is sent wherever it happens), the last position it
/// sent, and the wheel's pixel remainder.
#[derive(Default)]
struct PointerState {
    pressed: [bool; 5],
    last: Option<(u16, u16)>,
    wheel_pixels: f32,
    /// Whether the last frame drew the server's pointer: leaving the
    /// picture needs one more frame, to take it away.
    pointer_drawn: bool,
    /// The desktop size (and scale, percent) last asked of the session
    /// for this pane's area.
    size_asked: Option<(u16, u16, u32)>,
    /// A new area's size and when it was first seen: asked for once it
    /// has held still for `RESIZE_SETTLE` (a divider dragged across the
    /// pane is not one resize per frame).
    size_seen: Option<((u16, u16, u32), std::time::Instant)>,
    /// The fraction of raw motion not sent yet (a desktop taking
    /// movement gets whole units; some devices report fractions).
    motion: (f32, f32),
}

/// What the desktop does with the pointer.
pub(crate) enum DesktopPointer<Message> {
    /// It takes positions (the usual).
    Positions,
    /// It takes movement: a click publishes `grab` (the app holds the
    /// cursor), and while `held` the device's raw motion goes to it.
    Motion { held: bool, grab: Message },
}

/// How long the pane's area holds still before the desktop is asked to
/// follow it (CHOSEN: a window drag or a divider drag ends well within it,
/// and the server repaints the whole desktop on every resize).
const RESIZE_SETTLE: std::time::Duration = std::time::Duration::from_millis(300);

/// Pixels of a smooth scroll that make one wheel notch (120 units).
const PIXELS_PER_NOTCH: f32 = 40.0;

fn button_of(button: mouse::Button) -> Option<(RdpMouseButton, usize)> {
    Some(match button {
        mouse::Button::Left => (RdpMouseButton::Left, 0),
        mouse::Button::Middle => (RdpMouseButton::Middle, 1),
        mouse::Button::Right => (RdpMouseButton::Right, 2),
        mouse::Button::Back => (RdpMouseButton::Back, 3),
        mouse::Button::Forward => (RdpMouseButton::Forward, 4),
        mouse::Button::Other(_) => return None,
    })
}

struct RemoteDesktopView<'a, Message> {
    surface: &'a Arc<Mutex<RdpSurface>>,
    tiles: &'a TileCache,
    wake: &'a AtomicBool,
    /// Where the mouse goes; `None` until the session is up.
    input: Option<&'a RdpInputSender>,
    /// The window's scale factor: the desktop is asked for in physical
    /// pixels, and drawn one of its pixels on one of the screen's.
    density: f32,
    pointer: DesktopPointer<Message>,
}

impl<Message> iced::advanced::widget::Meta for RemoteDesktopView<'_, Message> {}

/// The wheel's turn as the protocol's units (vertical, horizontal), the
/// pixel remainder of a smooth scroll kept in `pixels`.
fn wheel_units(delta: mouse::ScrollDelta, pixels: &mut f32) -> (f32, f32) {
    let (dx, dy) = match delta {
        mouse::ScrollDelta::Lines { x, y } => (x * 120.0, y * 120.0),
        mouse::ScrollDelta::Pixels { x, y } => {
            *pixels += y;
            let notches = (*pixels / PIXELS_PER_NOTCH).trunc();
            *pixels -= notches * PIXELS_PER_NOTCH;
            (x / PIXELS_PER_NOTCH * 120.0, notches * 120.0)
        }
    };
    // winit's x is the content moving right (it inverts Windows'
    // WM_MOUSEHWHEEL); the protocol's is the wheel tilted right, as
    // WM_MOUSEHWHEEL has it.
    (dy, -dx)
}

fn send_wheel(send: &mut dyn FnMut(RdpInput), (dy, dx): (f32, f32)) {
    if dy != 0.0 {
        send(RdpInput::Wheel { vertical: true, units: dy.clamp(-32_000.0, 32_000.0) as i16 });
    }
    if dx.abs() >= 1.0 {
        send(RdpInput::Wheel { vertical: false, units: dx.clamp(-32_000.0, 32_000.0) as i16 });
    }
}

/// Raw motion as whole units, the fraction carried to the next event.
fn whole_motion(carry: &mut (f32, f32), delta: iced::Vector) -> Option<(i32, i32)> {
    carry.0 += delta.x;
    carry.1 += delta.y;
    let (dx, dy) = (carry.0.trunc(), carry.1.trunc());
    carry.0 -= dx;
    carry.1 -= dy;
    (dx != 0.0 || dy != 0.0).then_some((dx as i32, dy as i32))
}

impl<Message: Clone> Widget<Message, Theme, iced::Renderer> for RemoteDesktopView<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PointerState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(PointerState::default())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        // The desktop follows the pane's area (a split, the window, F11):
        // every event looks, a settled new size is asked for.
        if let Some(input) = self.input {
            let state = tree.state.downcast_mut::<PointerState>();
            let bounds = layout.bounds();
            let (width, height) =
                crate::dispatch_embedded_desktop::request_size(bounds.width * self.density, bounds.height * self.density);
            let want = (width, height, scale_percent(self.density));
            if state.size_asked != Some(want) {
                let now = std::time::Instant::now();
                match state.size_seen {
                    Some((seen, since)) if seen == want => {
                        if now.duration_since(since) >= RESIZE_SETTLE {
                            input.send(RdpInput::Resize { width: want.0, height: want.1, scale_percent: want.2 });
                            state.size_asked = Some(want);
                            state.size_seen = None;
                        } else {
                            shell.request_redraw_at(since + RESIZE_SETTLE);
                        }
                    }
                    _ => {
                        state.size_seen = Some((want, now));
                        shell.request_redraw_at(now + RESIZE_SETTLE);
                    }
                }
            }
        }
        let Event::Mouse(event) = event else {
            return;
        };
        // The server's pointer follows the local one, drawn by this
        // widget: nothing else asks for a frame when only the mouse moved.
        if let mouse::Event::CursorMoved { .. } = event {
            let state = tree.state.downcast_mut::<PointerState>();
            let draws = self.surface.lock().is_ok_and(|surface| {
                matches!(surface.pointer(), PointerShape::Bitmap(_))
                    && cursor
                        .position()
                        .and_then(|at| desktop_point(layout.bounds(), surface.width(), surface.height(), at, false))
                        .is_some()
            });
            if draws || state.pointer_drawn {
                state.pointer_drawn = draws;
                shell.request_redraw();
            }
        }
        let Some(input) = self.input else {
            return;
        };
        // A desktop taking movement: nothing of the cursor's position
        // goes, a click asks for the cursor to be held, and once held the
        // device's motion, buttons and wheel are the desktop's.
        if let DesktopPointer::Motion { held, grab } = &self.pointer {
            let state = tree.state.downcast_mut::<PointerState>();
            let mut send = |event| input.send(event);
            if !*held {
                match event {
                    mouse::Event::ButtonPressed(mouse::Button::Left) if cursor.is_over(layout.bounds()) => {
                        // Not captured: the press also focuses the pane.
                        shell.publish(grab.clone());
                    }
                    // A button pressed while held and let go after the
                    // hold ended (the app sent the desktop a release of
                    // everything already): the release still goes.
                    mouse::Event::ButtonReleased(button) => {
                        if let Some((button, slot)) = button_of(*button)
                            && state.pressed[slot]
                        {
                            state.pressed[slot] = false;
                            send(RdpInput::MouseButton { button, pressed: false });
                        }
                    }
                    _ => {}
                }
                return;
            }
            match event {
                mouse::Event::Motion { delta } => {
                    if let Some((dx, dy)) = whole_motion(&mut state.motion, *delta) {
                        send(RdpInput::MouseMotion { dx, dy });
                    }
                }
                mouse::Event::ButtonPressed(button) => {
                    if let Some((button, slot)) = button_of(*button) {
                        state.pressed[slot] = true;
                        send(RdpInput::MouseButton { button, pressed: true });
                    }
                }
                mouse::Event::ButtonReleased(button) => {
                    if let Some((button, slot)) = button_of(*button)
                        && state.pressed[slot]
                    {
                        state.pressed[slot] = false;
                        send(RdpInput::MouseButton { button, pressed: false });
                    }
                }
                mouse::Event::WheelScrolled { delta } => {
                    send_wheel(&mut send, wheel_units(*delta, &mut state.wheel_pixels));
                    shell.capture_event();
                }
                _ => {}
            }
            return;
        }
        let (width, height) = match self.surface.lock() {
            Ok(surface) => (surface.width(), surface.height()),
            Err(_) => return,
        };
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<PointerState>();
        // While a button the desktop got is down, the pointer is the
        // desktop's wherever it goes: pinned to the edge past it.
        let dragging = state.pressed.iter().any(|&down| down);
        let over = cursor.position().and_then(|at| desktop_point(bounds, width, height, at, dragging));
        let mut send = |event| input.send(event);
        // A press, release or wheel is preceded by the position it
        // happened at, when that moved since the last one sent.
        let move_to = |state: &mut PointerState, send: &mut dyn FnMut(RdpInput)| {
            if let Some((x, y)) = over
                && state.last != Some((x, y))
            {
                state.last = Some((x, y));
                send(RdpInput::MouseMove { x, y });
            }
        };
        match event {
            mouse::Event::CursorMoved { .. } => move_to(state, &mut send),
            mouse::Event::ButtonPressed(button) => {
                // Not captured: the press also focuses the pane.
                if over.is_some()
                    && let Some((button, slot)) = button_of(*button)
                {
                    move_to(state, &mut send);
                    state.pressed[slot] = true;
                    send(RdpInput::MouseButton { button, pressed: true });
                }
            }
            mouse::Event::ButtonReleased(button) => {
                if let Some((button, slot)) = button_of(*button)
                    && state.pressed[slot]
                {
                    move_to(state, &mut send);
                    state.pressed[slot] = false;
                    send(RdpInput::MouseButton { button, pressed: false });
                }
            }
            mouse::Event::WheelScrolled { delta } if over.is_some() => {
                move_to(state, &mut send);
                send_wheel(&mut send, wheel_units(*delta, &mut state.wheel_pixels));
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        // Held for a desktop taking movement: no cursor of this machine.
        if let DesktopPointer::Motion { held: true, .. } = self.pointer {
            return mouse::Interaction::Hidden;
        }
        let Ok(surface) = self.surface.lock() else {
            return mouse::Interaction::None;
        };
        let over = cursor
            .position()
            .and_then(|at| desktop_point(layout.bounds(), surface.width(), surface.height(), at, false));
        // The server draws its own pointer into the desktop (a bitmap it
        // sent) or hides it; the system's would be a second one.
        match (over, surface.pointer()) {
            (Some(_), PointerShape::Bitmap(_) | PointerShape::Hidden) => mouse::Interaction::Hidden,
            _ => mouse::Interaction::None,
        }
    }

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
        cursor: mouse::Cursor,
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
                let tile_bounds = tile_on_screen(area, scale, self.density, x, y, w, h);
                renderer.draw_image(
                    iced::advanced::image::Image::new(tile.handle.clone()),
                    tile_bounds,
                    bounds,
                );
            }
        }
        // The server's pointer, over the picture at the local pointer and
        // clipped to the pane (the system's is hidden there:
        // `mouse_interaction`).
        let PointerShape::Bitmap(pointer) = surface.pointer() else {
            return;
        };
        if pointer.width == 0 || pointer.height == 0 {
            return;
        }
        let Some(at) = cursor.position().filter(|&at| desktop_point(bounds, width, height, at, false).is_some()) else {
            return;
        };
        let fresh = cache.pointer.as_ref().is_none_or(|p| !Arc::ptr_eq(&p.source, pointer));
        if fresh {
            let handle = iced::advanced::image::Handle::from_rgba(
                u32::from(pointer.width),
                u32::from(pointer.height),
                pointer.rgba.clone(),
            );
            let allocation = renderer.load_image(&handle).ok();
            cache.pointer = Some(PointerImage { source: Arc::clone(pointer), handle, _allocation: allocation });
        }
        if let Some(image) = &cache.pointer {
            renderer.draw_image(
                iced::advanced::image::Image::new(image.handle.clone()),
                pointer_on_screen(scale, at, pointer),
                bounds,
            );
        }
    }
}

/// The remote desktop of a pane; its mouse goes to `input` (`None` until
/// the session is up). `density` is the window's scale factor.
pub(crate) fn remote_desktop_view<'a, Message: Clone + 'a>(
    surface: &'a Arc<Mutex<RdpSurface>>,
    tiles: &'a TileCache,
    wake: &'a AtomicBool,
    input: Option<&'a RdpInputSender>,
    density: f32,
    pointer: DesktopPointer<Message>,
) -> Element<'a, Message> {
    use iced::Widget as _;
    RemoteDesktopView { surface, tiles, wake, input, density, pointer }.boxed()
}

#[cfg(test)]
mod tests {
    use super::fit;
    use iced::Rectangle;

    #[test]
    fn raw_motion_goes_in_whole_units_and_keeps_the_fraction() {
        let mut carry = (0.0, 0.0);
        assert_eq!(super::whole_motion(&mut carry, iced::Vector::new(0.6, -0.4)), None);
        assert_eq!(super::whole_motion(&mut carry, iced::Vector::new(0.6, -0.8)), Some((1, -1)));
        assert_eq!(super::whole_motion(&mut carry, iced::Vector::new(3.0, 0.0)), Some((3, 0)));
        assert!((carry.0 - 0.2).abs() < 1e-5 && (carry.1 + 0.2).abs() < 1e-5, "{carry:?}");
    }

    #[test]
    fn a_point_maps_to_its_desktop_pixel_and_the_bars_to_none() {
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1280.0, height: 480.0 };
        // 640x480 at scale 1, centred: x 320..960.
        assert_eq!(super::desktop_point(bounds, 640, 480, iced::Point::new(320.0, 0.0), false), Some((0, 0)));
        assert_eq!(super::desktop_point(bounds, 640, 480, iced::Point::new(959.5, 479.5), false), Some((639, 479)));
        assert_eq!(super::desktop_point(bounds, 640, 480, iced::Point::new(100.0, 10.0), false), None);
        // A drag past the picture is pinned to its edge.
        assert_eq!(super::desktop_point(bounds, 640, 480, iced::Point::new(100.0, 10.0), true), Some((0, 10)));
        assert_eq!(super::desktop_point(bounds, 640, 480, iced::Point::new(1250.0, 900.0), true), Some((639, 479)));
    }

    #[test]
    fn the_servers_pointer_puts_its_hot_spot_under_the_local_one() {
        let pointer = oryxis_rdp::RemotePointer { width: 16, height: 16, hotspot_x: 2, hotspot_y: 3, rgba: Vec::new() };
        let at = super::pointer_on_screen(2.0, iced::Point::new(100.0, 50.0), &pointer);
        assert_eq!(at, Rectangle { x: 96.0, y: 44.0, width: 32.0, height: 32.0 });
    }

    #[test]
    fn neighbouring_tiles_share_their_edges_exactly() {
        let area = Rectangle { x: 144.3, y: 42.0, width: 911.0, height: 683.0 };
        let scale = 911.0 / 640.0;
        let left = super::tile_on_screen(area, scale, 1.0, 0, 0, 256, 256);
        let right = super::tile_on_screen(area, scale, 1.0, 256, 0, 256, 256);
        let below = super::tile_on_screen(area, scale, 1.0, 0, 256, 256, 224);
        assert_eq!(left.x + left.width, right.x);
        assert_eq!(left.y + left.height, below.y);
        assert_eq!(left.x.fract(), 0.0);
    }

    /// At 150 %, a desktop asked for at the window's density lands one of
    /// its pixels on one screen pixel: every edge on a physical pixel.
    #[test]
    fn at_a_density_the_edges_land_on_physical_pixels() {
        let density = 1.5;
        // A 600x400 logical pane asks for 900x600 desktop pixels.
        let (w, h) = crate::dispatch_embedded_desktop::request_size(600.0 * density, 400.0 * density);
        assert_eq!((w, h), (900, 600));
        assert_eq!(super::scale_percent(density), 150);
        let bounds = Rectangle { x: 33.0, y: 41.0, width: 600.0, height: 400.0 };
        let (area, scale) = fit(bounds, w, h);
        let tile = super::tile_on_screen(area, scale, density, 256, 256, 256, 256);
        for edge in [tile.x, tile.y, tile.x + tile.width, tile.y + tile.height] {
            assert!(((edge * density) - (edge * density).round()).abs() < 1e-3, "{edge} is not on a physical pixel");
        }
        // A tile of 256 desktop pixels covers 256 physical ones.
        assert!((tile.width * density - 256.0).abs() < 1e-3, "{}", tile.width * density);
        assert_eq!(super::scale_percent(f32::NAN), 100);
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
