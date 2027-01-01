mod cover;
mod font;
mod ui;

use cover::CoverLoader;
use font::FontSet;
use memmap2::MmapMut;
use std::ffi::CString;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::io::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;
use ui::{HitTarget, UiState};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1,
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use ybcm_core::client;
use ybcm_core::model::{DaemonRequest, StatusSnapshot, Track};
use ybcm_core::paths::AppPaths;

const DEFAULT_W: u32 = 760;
const DEFAULT_H: u32 = 520;
const BTN_LEFT: u32 = 0x110;

struct PolledSnapshot {
    connected: bool,
    status: Option<StatusSnapshot>,
    queue: Vec<Track>,
}

struct ShmCanvas {
    _fd: OwnedFd,
    mmap: MmapMut,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    width: u32,
    height: u32,
}

impl ShmCanvas {
    fn new(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<App>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let stride = width * 4;
        let size = (stride * height) as usize;
        let name = CString::new("ybcm-gui-shm").unwrap();
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            return Err("memfd_create failed".to_string());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        if unsafe { libc::ftruncate(fd.as_raw_fd(), size as libc::off_t) } != 0 {
            return Err("ftruncate failed".to_string());
        }
        let mmap = unsafe { MmapMut::map_mut(&fd).map_err(|e| format!("mmap failed: {e}"))? };
        let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            wl_shm::Format::Xrgb8888,
            qh,
            (),
        );
        Ok(Self {
            _fd: fd,
            mmap,
            pool,
            buffer,
            width,
            height,
        })
    }

    fn blit_from_pixmap(&mut self, pixmap: &Pixmap) {
        let src = pixmap.data();
        let dst = &mut self.mmap[..];
        for (s, d) in src
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst.as_chunks_mut::<4>().0.iter_mut())
        {
            // RGBA -> BGRX (Xrgb8888 little-endian)
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
    }
}

impl Drop for ShmCanvas {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

struct App {
    paths: AppPaths,
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    decoration_mgr: Option<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1>,
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<wl_pointer::WlPointer>,
    surface: Option<wl_surface::WlSurface>,
    xdg_surface: Option<xdg_surface::XdgSurface>,
    toplevel: Option<xdg_toplevel::XdgToplevel>,
    _decoration: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,
    canvas: Option<ShmCanvas>,
    pixmap: Option<Pixmap>,
    width: u32,
    height: u32,
    configured: bool,
    running: bool,
    dirty: bool,
    ui: UiState,
    fonts: FontSet,
    covers: CoverLoader,
    polled: Arc<Mutex<PolledSnapshot>>,
    polled_dirty: Arc<AtomicBool>,
    poll_now: Arc<AtomicBool>,
}

impl App {
    fn new(paths: AppPaths) -> Self {
        let covers = CoverLoader::new(paths.clone());
        Self {
            paths,
            compositor: None,
            shm: None,
            wm_base: None,
            decoration_mgr: None,
            seat: None,
            pointer: None,
            surface: None,
            xdg_surface: None,
            toplevel: None,
            _decoration: None,
            canvas: None,
            pixmap: None,
            width: DEFAULT_W,
            height: DEFAULT_H,
            configured: false,
            running: true,
            dirty: true,
            ui: UiState::new(),
            fonts: FontSet::load(),
            covers,
            polled: Arc::new(Mutex::new(PolledSnapshot {
                connected: false,
                status: None,
                queue: Vec::new(),
            })),
            polled_dirty: Arc::new(AtomicBool::new(true)),
            poll_now: Arc::new(AtomicBool::new(true)),
        }
    }

    fn sync_polled(&mut self) {
        if !self.polled_dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        if let Ok(g) = self.polled.lock() {
            self.ui.daemon_connected = g.connected;
            if let Some(ref st) = g.status {
                if st.revision != self.ui.last_seen_revision && self.ui.last_seen_revision != 0 {
                    self.ui.action_flash = 1.0;
                }
                self.ui.last_seen_revision = st.revision;
                if let Some(ref track) = st.current_track {
                    self.covers.request(&track.id, track.cover_url.as_deref());
                } else {
                    self.covers.request("", None);
                }
            }
            self.ui.status = g.status.clone();
            self.ui.queue = g.queue.clone();
            self.dirty = true;
        }
    }

    fn redraw(&mut self, qh: &QueueHandle<App>) {
        if !self.configured {
            return;
        }
        let Some(ref shm) = self.shm else { return };
        let Some(ref surface) = self.surface else {
            return;
        };

        let w = self.width.max(480);
        let h = self.height.max(360);

        let need_realloc = self
            .canvas
            .as_ref()
            .is_none_or(|c| c.width != w || c.height != h);
        if need_realloc {
            if let Ok(c) = ShmCanvas::new(shm, qh, w, h) {
                self.canvas = Some(c);
            }
            self.pixmap = Pixmap::new(w, h);
        }

        let (Some(canvas), Some(pixmap)) = (self.canvas.as_mut(), self.pixmap.as_mut()) else {
            return;
        };

        let cover_pm = self.covers.current_pixmap();
        ui::render(pixmap, &self.fonts, &mut self.ui, cover_pm.as_ref());
        canvas.blit_from_pixmap(pixmap);
        surface.attach(Some(&canvas.buffer), 0, 0);
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.commit();
        self.dirty = false;
    }

    fn handle_click(&mut self, x: f32, y: f32) {
        let clicked = self
            .ui
            .hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, t)| t.clone());

        let Some(target) = clicked else { return };
        let paths = self.paths.clone();
        let poll_now = Arc::clone(&self.poll_now);

        match target {
            HitTarget::Prev => send_async(paths, DaemonRequest::Prev, true, poll_now),
            HitTarget::Toggle => send_async(paths, DaemonRequest::Toggle, true, poll_now),
            HitTarget::Next => send_async(paths, DaemonRequest::Next, true, poll_now),
            HitTarget::Mode => {
                let next_mode = self
                    .ui
                    .status
                    .as_ref()
                    .map(|s| s.mode.next_cycle())
                    .unwrap_or_default();
                send_async(
                    paths,
                    DaemonRequest::Mode {
                        mode: Some(next_mode),
                    },
                    true,
                    poll_now,
                );
            }
            HitTarget::Radio => {
                let radio_on = self.ui.status.as_ref().is_some_and(|s| s.radio.enabled);
                if radio_on {
                    send_async(paths, DaemonRequest::RadioStop, false, poll_now);
                } else {
                    // Spawn `ybcm radio` CLI so it fetches a fresh random seed pool cleanly
                    thread::spawn(move || {
                        let _ = std::process::Command::new("ybcm").arg("radio").status();
                        poll_now.store(true, Ordering::SeqCst);
                    });
                }
            }
            HitTarget::ClearQueue => send_async(paths, DaemonRequest::QueueClear, true, poll_now),
            HitTarget::SeekBar(r) => {
                let ratio = ((x - r.x) / r.w).clamp(0.0, 1.0) as f64;
                if let Some(dur) = self.ui.status.as_ref().and_then(|s| s.duration_sec)
                    && dur > 0.1
                {
                    send_async(
                        paths,
                        DaemonRequest::Seek {
                            target: dur * ratio,
                            relative: false,
                        },
                        false,
                        poll_now,
                    );
                }
            }
            HitTarget::VolumeBar(r) => {
                let ratio = ((x - r.x) / r.w).clamp(0.0, 1.0);
                let vol = (ratio * 150.0).round() as i32;
                send_async(
                    paths,
                    DaemonRequest::Volume {
                        value: Some(vol),
                        relative: false,
                    },
                    true,
                    poll_now,
                );
            }
            HitTarget::QueueRow(idx) => {
                send_async(
                    paths,
                    DaemonRequest::Play {
                        track: None,
                        index: Some(idx),
                    },
                    true,
                    poll_now,
                );
            }
        }
    }
}

fn send_async(paths: AppPaths, req: DaemonRequest, auto_start: bool, poll_now: Arc<AtomicBool>) {
    thread::spawn(move || {
        let _ = client::send_request(&paths, &req, auto_start);
        poll_now.store(true, Ordering::SeqCst);
    });
}

fn spawn_daemon_poller(
    paths: AppPaths,
    polled: Arc<Mutex<PolledSnapshot>>,
    dirty: Arc<AtomicBool>,
    poll_now: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let mut last_rev = u64::MAX;
        let mut last_pos_bucket: i64 = -1;
        let mut last_connected = false;
        let mut last_state_tag: u8 = 255;
        let mut last_vol: u32 = u32::MAX;
        let mut last_qlen: usize = usize::MAX;

        while !stop.load(Ordering::Relaxed) {
            let res = match client::send_once(&paths, &DaemonRequest::FullState) {
                Ok(r) if r.ok => Ok(r),
                // Fallback for older daemon versions without `full_state`
                _ => client::send_once(&paths, &DaemonRequest::QueueList),
            };

            match res {
                Ok(resp) if resp.ok => {
                    let st = resp.status;
                    let q = resp.queue.unwrap_or_default();
                    let rev = st.as_ref().map(|s| s.revision).unwrap_or(0);
                    let vol = st.as_ref().map(|s| s.volume).unwrap_or(0);
                    let qlen = q.len();
                    let state_tag = st.as_ref().map(|s| s.state as u8).unwrap_or(254);
                    let pos_bucket = st
                        .as_ref()
                        .and_then(|s| s.position_sec)
                        .map(|p| (p * 4.0) as i64)
                        .unwrap_or(-1);

                    if !last_connected
                        || rev != last_rev
                        || pos_bucket != last_pos_bucket
                        || state_tag != last_state_tag
                        || vol != last_vol
                        || qlen != last_qlen
                    {
                        if let Ok(mut g) = polled.lock() {
                            g.connected = true;
                            g.status = st;
                            g.queue = q;
                        }
                        dirty.store(true, Ordering::SeqCst);
                        last_connected = true;
                        last_rev = rev;
                        last_pos_bucket = pos_bucket;
                        last_state_tag = state_tag;
                        last_vol = vol;
                        last_qlen = qlen;
                    }
                }
                _ => {
                    if last_connected {
                        if let Ok(mut g) = polled.lock() {
                            g.connected = false;
                            g.status = None;
                            g.queue.clear();
                        }
                        dirty.store(true, Ordering::SeqCst);
                        last_connected = false;
                    }
                }
            }
            for _ in 0..11 {
                if stop.load(Ordering::Relaxed) || poll_now.swap(false, Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    });
}

fn main() {
    let paths = match AppPaths::resolve() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("ybcm-gui path error: {e}");
            std::process::exit(1);
        }
    };

    let conn = match Connection::connect_to_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ybcm-gui failed to connect to Wayland display: {e}");
            std::process::exit(1);
        }
    };

    let mut event_queue = conn.new_event_queue::<App>();
    let qh = event_queue.handle();
    let display = conn.display();
    display.get_registry(&qh, ());

    let mut app = App::new(paths.clone());
    event_queue.roundtrip(&mut app).expect("wayland roundtrip");

    let compositor = app
        .compositor
        .as_ref()
        .expect("wl_compositor missing")
        .clone();
    let wm_base = app.wm_base.as_ref().expect("xdg_wm_base missing").clone();

    let surface = compositor.create_surface(&qh, ());
    let xdg_surface = wm_base.get_xdg_surface(&surface, &qh, ());
    let toplevel = xdg_surface.get_toplevel(&qh, ());
    toplevel.set_title("YBCM 唱片收音机".to_string());
    toplevel.set_app_id("ybcm-gui".to_string());
    toplevel.set_min_size(560, 420);

    if let Some(ref dm) = app.decoration_mgr {
        let dec = dm.get_toplevel_decoration(&toplevel, &qh, ());
        dec.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
        app._decoration = Some(dec);
    }

    surface.commit();
    app.surface = Some(surface);
    app.xdg_surface = Some(xdg_surface);
    app.toplevel = Some(toplevel);

    let stop_poller = Arc::new(AtomicBool::new(false));
    spawn_daemon_poller(
        paths,
        Arc::clone(&app.polled),
        Arc::clone(&app.polled_dirty),
        Arc::clone(&app.poll_now),
        Arc::clone(&stop_poller),
    );

    let mut last_tick = Instant::now();

    while app.running {
        app.sync_polled();
        let now = Instant::now();
        let dt = now.duration_since(last_tick).as_secs_f32().min(0.1);
        last_tick = now;

        if app.ui.needs_animation() {
            app.ui.tick(dt);
            app.dirty = true;
        }

        if app.dirty {
            app.redraw(&qh);
        }

        let _ = conn.flush();
        if let Some(guard) = event_queue.prepare_read() {
            let fd = guard.connection_fd().as_raw_fd();
            let timeout_ms = if app.ui.needs_animation() { 40 } else { 220 };
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ret = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if ret > 0 {
                let _ = guard.read();
            } else {
                drop(guard);
            }
        }
        let _ = event_queue.dispatch_pending(&mut app);
    }

    stop_poller.store(true, Ordering::SeqCst);
}

impl Dispatch<wl_registry::WlRegistry, ()> for App {
    fn event(
        state: &mut Self,
        reg: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor = Some(reg.bind::<wl_compositor::WlCompositor, _, _>(
                        name,
                        version.min(5),
                        qh,
                        (),
                    ));
                }
                "wl_shm" => {
                    state.shm = Some(reg.bind::<wl_shm::WlShm, _, _>(name, 1, qh, ()));
                }
                "xdg_wm_base" => {
                    state.wm_base = Some(reg.bind::<xdg_wm_base::XdgWmBase, _, _>(
                        name,
                        version.min(5),
                        qh,
                        (),
                    ));
                }
                "zxdg_decoration_manager_v1" => {
                    state.decoration_mgr = Some(
                        reg.bind::<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1, _, _>(
                            name,
                            1,
                            qh,
                            (),
                        ),
                    );
                }
                "wl_seat" => {
                    let seat = reg.bind::<wl_seat::WlSeat, _, _>(name, version.min(7), qh, ());
                    state.pointer = Some(seat.get_pointer(qh, ()));
                    state.seat = Some(seat);
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for App {
    fn event(
        _: &mut Self,
        wm: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for App {
    fn event(
        state: &mut Self,
        xdg_surf: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surf.ack_configure(serial);
            state.configured = true;
            state.dirty = true;
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for App {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                if width > 0 && height > 0 {
                    state.width = width as u32;
                    state.height = height as u32;
                    state.dirty = true;
                }
            }
            xdg_toplevel::Event::Close => {
                state.running = false;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for App {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.ui.hover_pos = (surface_x as f32, surface_y as f32);
                state.dirty = true;
            }
            wl_pointer::Event::Leave { .. } => {
                state.ui.hover_pos = (-1.0, -1.0);
                state.dirty = true;
            }
            wl_pointer::Event::Button {
                button,
                state: btn_state,
                ..
            } => {
                if button == BTN_LEFT && btn_state == WEnum::Value(wl_pointer::ButtonState::Pressed)
                {
                    let (x, y) = state.ui.hover_pos;
                    state.handle_click(x, y);
                }
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => {
                state.ui.queue_scroll = (state.ui.queue_scroll + value as f32 * 2.5).max(0.0);
                state.dirty = true;
            }
            _ => {}
        }
    }
}

macro_rules! noop_dispatch {
    ($($ty:ty),*) => {
        $(
            impl Dispatch<$ty, ()> for App {
                fn event(
                    _: &mut Self,
                    _: &$ty,
                    _: <$ty as wayland_client::Proxy>::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {}
            }
        )*
    };
}

noop_dispatch!(
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    wl_surface::WlSurface,
    wl_seat::WlSeat,
    zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
    zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1
);
