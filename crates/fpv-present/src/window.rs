//! The window: a Wayland surface with an OpenGL ES context drawn into it.
//!
//! Wayland in one paragraph: the compositor (KWin, Mutter, ...) owns the
//! screen. We connect over a socket, ask for a *surface*, give it the
//! *toplevel* role (a normal window), and then hand over finished pictures.
//! The compositor sends events back (resize, close, key presses), which we
//! collect in `State` and hand to the caller as `Event`s.
#![allow(unsafe_code)] // EGL setup passes raw pointers between C libraries.

use crate::gl::Renderer;
use crate::{err, Error, Picture, Rect};
use khronos_egl as egl;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_compositor::WlCompositor, wl_keyboard, wl_pointer, wl_registry, wl_seat,
    wl_surface::WlSurface,
};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_egl::WlEglSurface;
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
    zxdg_toplevel_decoration_v1::{Mode, ZxdgToplevelDecorationV1},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

/// Something the user or the compositor did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// Window close button, or the compositor asked us to go away.
    Close,
    /// A key went down. The number is the Linux key code (position on the
    /// keyboard, independent of layout): see `keys`.
    Key(u32),
    /// The mouse moved over the window; position in window pixels from
    /// the top-left corner.
    PointerMove { x: f32, y: f32 },
    /// The left mouse button went down at this position.
    Click { x: f32, y: f32 },
}

/// Linux key codes we care about (from `linux/input-event-codes.h`).
pub mod keys {
    pub const ESC: u32 = 1;
    pub const NUM_9: u32 = 10;
    pub const NUM_0: u32 = 11;
    pub const Q: u32 = 16;
    pub const O: u32 = 24;
    pub const P: u32 = 25;
    pub const F: u32 = 33;
    pub const N: u32 = 49;
    pub const M: u32 = 50;
    pub const SPACE: u32 = 57;
    pub const UP: u32 = 103;
    pub const PAGE_UP: u32 = 104;
    pub const LEFT: u32 = 105;
    pub const RIGHT: u32 = 106;
    pub const DOWN: u32 = 108;
    pub const PAGE_DOWN: u32 = 109;
}

type Egl = egl::DynamicInstance<egl::EGL1_4>;

/// What the compositor has told us so far.
#[derive(Default)]
struct State {
    configured: bool,
    /// A size the compositor asked for and we have not applied yet.
    new_size: Option<(i32, i32)>,
    events: Vec<Event>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    pointer_at: (f32, f32),
    /// Serial of the latest "pointer entered our window" event; the
    /// compositor wants it back when we change the cursor.
    enter_serial: Option<u32>,
    cursor_shapes: Option<WpCursorShapeManagerV1>,
    cursor_device: Option<WpCursorShapeDeviceV1>,
    cursor_hidden: bool,
}

pub struct Window {
    // Field order is drop order: GPU objects go before the Wayland objects
    // they are built on.
    renderer: Renderer,
    egl: Egl,
    egl_display: egl::Display,
    egl_surface: egl::Surface,
    egl_context: egl::Context,
    egl_window: WlEglSurface,
    toplevel: xdg_toplevel::XdgToplevel,
    _xdg_surface: xdg_surface::XdgSurface,
    _surface: WlSurface,
    queue: EventQueue<State>,
    state: State,
    size: (i32, i32),
    fullscreen: bool,
}

impl Window {
    /// Open a window sized for a video of `video` pixels (shrunk if large;
    /// the compositor may override the size anyway).
    pub fn open(title: &str, video: (u32, u32)) -> Result<Self, Error> {
        let conn = Connection::connect_to_env().map_err(err("no Wayland compositor"))?;
        let (globals, mut queue) =
            registry_queue_init::<State>(&conn).map_err(err("Wayland registry"))?;
        let qh = queue.handle();

        let compositor: WlCompositor =
            globals.bind(&qh, 1..=4, ()).map_err(err("wl_compositor"))?;
        let wm_base: xdg_wm_base::XdgWmBase =
            globals.bind(&qh, 1..=1, ()).map_err(err("xdg_wm_base"))?;
        // Keyboard is optional: a window without keys still plays.
        let _seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 1..=5, ()).ok();

        let surface = compositor.create_surface(&qh, ());
        let xdg_surface = wm_base.get_xdg_surface(&surface, &qh, ());
        let toplevel = xdg_surface.get_toplevel(&qh, ());
        toplevel.set_title(title.to_string());
        toplevel.set_app_id("fpv".to_string());
        // Ask the compositor to draw the title bar, so we need no UI toolkit.
        if let Ok(manager) = globals.bind::<ZxdgDecorationManagerV1, _, _>(&qh, 1..=1, ()) {
            manager
                .get_toplevel_decoration(&toplevel, &qh, ())
                .set_mode(Mode::ServerSide);
        }
        // An empty commit says "role is set up, tell me what size you want".
        surface.commit();

        let mut state = State {
            // Optional protocol that lets us ask for "the normal arrow"
            // instead of shipping cursor images.
            cursor_shapes: globals.bind(&qh, 1..=1, ()).ok(),
            ..State::default()
        };
        while !state.configured {
            queue
                .blocking_dispatch(&mut state)
                .map_err(err("Wayland"))?;
        }
        let size = state.new_size.take().unwrap_or_else(|| initial_size(video));

        // --- EGL: connects a Wayland surface to the GPU driver.
        // SAFETY: loads the system's libEGL; nothing else is assumed.
        let egl = unsafe { Egl::load_required() }.map_err(err("cannot load libEGL"))?;
        // SAFETY: the pointer is the live wl_display of `conn`, which the
        // event queue keeps alive for as long as this Window exists.
        let egl_display = unsafe { egl.get_display(conn.backend().display_ptr().cast()) }
            .ok_or(Error("no EGL display".into()))?;
        egl.initialize(egl_display).map_err(err("EGL init"))?;
        egl.bind_api(egl::OPENGL_ES_API).map_err(err("EGL API"))?;
        const OPENGL_ES3_BIT: egl::Int = 0x40;
        #[rustfmt::skip]
        let config_attribs = [
            egl::SURFACE_TYPE, egl::WINDOW_BIT,
            egl::RENDERABLE_TYPE, OPENGL_ES3_BIT,
            egl::RED_SIZE, 8, egl::GREEN_SIZE, 8, egl::BLUE_SIZE, 8,
            egl::NONE,
        ];
        let config = egl
            .choose_first_config(egl_display, &config_attribs)
            .map_err(err("EGL config"))?
            .ok_or(Error("GPU driver offers no OpenGL ES 3 config".into()))?;
        let egl_context = egl
            .create_context(
                egl_display,
                config,
                None,
                &[egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE],
            )
            .map_err(err("EGL context"))?;
        let egl_window =
            WlEglSurface::new(surface.id(), size.0, size.1).map_err(err("wl_egl_window"))?;
        // SAFETY: `egl_window` is a valid native window for this display and
        // is stored in the struct after the EGL surface, so it outlives it.
        let egl_surface =
            unsafe { egl.create_window_surface(egl_display, config, egl_window.ptr() as _, None) }
                .map_err(err("EGL surface"))?;
        egl.make_current(
            egl_display,
            Some(egl_surface),
            Some(egl_surface),
            Some(egl_context),
        )
        .map_err(err("EGL make current"))?;
        // Interval 0: presenting never blocks waiting for the screen. We do
        // our own timing; the compositor shows the newest picture each refresh.
        egl.swap_interval(egl_display, 0)
            .map_err(err("EGL swap interval"))?;

        // SAFETY: the context made current above stays current on this
        // thread for the life of the Window, as Renderer requires.
        let renderer = unsafe {
            let gl = glow::Context::from_loader_function(|name| {
                egl.get_proc_address(name)
                    .map_or(std::ptr::null(), |f| f as *const _)
            });
            Renderer::new(gl)?
        };

        let mut window = Self {
            renderer,
            egl,
            egl_display,
            egl_surface,
            egl_context,
            egl_window,
            toplevel,
            _xdg_surface: xdg_surface,
            _surface: surface,
            queue,
            state,
            size,
            fullscreen: false,
        };
        // A window appears on screen only once it has content: draw black.
        window.redraw()?;
        Ok(window)
    }

    /// Handle whatever the compositor has sent, without waiting. Call often
    /// (at least every few milliseconds) to stay responsive.
    pub fn pump(&mut self) -> Result<Vec<Event>, Error> {
        self.queue.flush().map_err(err("Wayland flush"))?;
        if let Some(guard) = self.queue.prepare_read() {
            // Non-blocking: "nothing to read" is not an error for us.
            if let Err(wayland_client::backend::WaylandError::Io(e)) = guard.read() {
                if e.kind() != std::io::ErrorKind::WouldBlock {
                    return Err(Error(format!("Wayland connection lost: {e}")));
                }
            }
        }
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(err("Wayland dispatch"))?;
        if let Some(size) = self.state.new_size.take() {
            if size != self.size {
                self.size = size;
                self.egl_window.resize(size.0, size.1, 0, 0);
                self.redraw()?;
            }
        }
        Ok(std::mem::take(&mut self.state.events))
    }

    /// Upload a picture and put it on screen.
    pub fn show(&mut self, picture: &Picture) -> Result<(), Error> {
        for p in &picture.planes {
            if p.stride < p.width as usize || p.data.len() < p.stride * p.height as usize {
                return Err(Error("picture plane smaller than its stated size".into()));
            }
        }
        self.renderer.upload(picture);
        self.redraw()
    }

    /// Draw the current picture again (after a resize, for example).
    pub fn redraw(&mut self) -> Result<(), Error> {
        self.renderer.draw(self.size);
        self.egl
            .swap_buffers(self.egl_display, self.egl_surface)
            .map_err(err("present"))
    }

    /// What the window currently shows: `(width, height, RGB bytes)`, rows
    /// top to bottom. A developer tool for checking colours and geometry.
    pub fn screenshot(&mut self) -> (u32, u32, Vec<u8>) {
        self.renderer.draw(self.size);
        let rgba = self.renderer.read_pixels(self.size);
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for row in rgba.chunks_exact(w * 4).rev() {
            for px in row.chunks_exact(4) {
                rgb.extend_from_slice(&px[..3]);
            }
        }
        (w as u32, h as u32, rgb)
    }

    /// Change the text in the title bar (our stand-in for an on-screen display).
    pub fn set_title(&mut self, title: &str) {
        self.toplevel.set_title(title.to_string());
    }

    /// Replace the rectangles drawn over the video (the on-screen
    /// controls). Takes effect at the next `show` or `redraw`.
    pub fn set_overlay(&mut self, rects: &[Rect]) {
        self.renderer.set_overlay(rects);
    }

    /// Window size in pixels.
    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    /// Show or hide the mouse cursor while it is over the window. Hiding
    /// needs the compositor's cursor-shape support to bring it back, so
    /// without that the cursor simply stays visible.
    pub fn set_cursor_visible(&mut self, visible: bool) {
        if self.state.cursor_device.is_some() {
            self.state.cursor_hidden = !visible;
            self.state.apply_cursor();
        }
    }

    pub fn toggle_fullscreen(&mut self) {
        self.fullscreen = !self.fullscreen;
        if self.fullscreen {
            self.toplevel.set_fullscreen(None);
        } else {
            self.toplevel.unset_fullscreen();
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // Release GPU objects explicitly, before the Wayland surface they
        // draw into goes away; otherwise the driver keeps them, and opening
        // the next window in the same process (next file) can fail.
        let _ = self.egl.make_current(self.egl_display, None, None, None);
        let _ = self.egl.destroy_surface(self.egl_display, self.egl_surface);
        let _ = self.egl.destroy_context(self.egl_display, self.egl_context);
        // The driver remembers displays by the address of the Wayland
        // connection. A later connection can get the same address, and
        // would then be handed this stale display unless we shut it down.
        let _ = self.egl.terminate(self.egl_display);
    }
}

/// Start at the video's size, halved until it fits a small laptop screen.
fn initial_size(video: (u32, u32)) -> (i32, i32) {
    let (mut w, mut h) = (video.0.max(16) as i32, video.1.max(16) as i32);
    while w > 1280 || h > 720 {
        w /= 2;
        h /= 2;
    }
    (w, h)
}

impl State {
    fn apply_cursor(&self) {
        let (Some(pointer), Some(device), Some(serial)) =
            (&self.pointer, &self.cursor_device, self.enter_serial)
        else {
            return;
        };
        if self.cursor_hidden {
            // A cursor with no image is an invisible cursor.
            pointer.set_cursor(serial, None, 0, 0);
        } else {
            device.set_shape(serial, Shape::Default);
        }
    }
}

// ---- Wayland event handlers: copy what the compositor says into `State`.

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(
        _: &mut Self,
        wm_base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The compositor checks we are alive; not answering gets the window
        // marked "not responding".
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(
        state: &mut Self,
        xdg_surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            state.configured = true;
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            // 0x0 means "you choose"; anything else is the size to use.
            xdg_toplevel::Event::Configure { width, height, .. } if width > 0 && height > 0 => {
                state.new_size = Some((width, height));
            }
            xdg_toplevel::Event::Close => state.events.push(Event::Close),
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        // A "seat" is one user's set of input devices. Ask for its keyboard
        // once it says it has one.
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                let pointer = seat.get_pointer(qh, ());
                state.cursor_device = state
                    .cursor_shapes
                    .as_ref()
                    .map(|shapes| shapes.get_pointer(&pointer, qh, ()));
                state.pointer = Some(pointer);
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key {
            key,
            state: WEnum::Value(wl_keyboard::KeyState::Pressed),
            ..
        } = event
        {
            state.events.push(Event::Key(key));
        }
    }
}

/// Linux button code of the left mouse button.
const BUTTON_LEFT: u32 = 0x110;

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface_x,
                surface_y,
                ..
            } => {
                state.enter_serial = Some(serial);
                state.pointer_at = (surface_x as f32, surface_y as f32);
                // Each time the pointer comes in we must say which cursor to show.
                state.apply_cursor();
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.pointer_at = (surface_x as f32, surface_y as f32);
                let (x, y) = state.pointer_at;
                // Many motions can arrive between two pumps; keep the last.
                if let Some(Event::PointerMove { .. }) = state.events.last() {
                    state.events.pop();
                }
                state.events.push(Event::PointerMove { x, y });
            }
            wl_pointer::Event::Button {
                button: BUTTON_LEFT,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => {
                let (x, y) = state.pointer_at;
                state.events.push(Event::Click { x, y });
            }
            _ => {}
        }
    }
}

// Objects whose events we do not need.
delegate_noop!(State: WlCompositor);
delegate_noop!(State: ignore WlSurface);
delegate_noop!(State: ZxdgDecorationManagerV1);
delegate_noop!(State: ignore ZxdgToplevelDecorationV1);
delegate_noop!(State: WpCursorShapeManagerV1);
delegate_noop!(State: WpCursorShapeDeviceV1);
