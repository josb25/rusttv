//! The compositor's app windows, via `wlr-foreign-toplevel-management`
//! (labwc, sway, Wayfire, Hyprland, niri, …): which apps have a window, which
//! one is in front, and bringing one to the front.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, Proxy as _, QueueHandle, event_created_child};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as handle, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self as manager, ZwlrForeignToplevelManagerV1},
};

/// `zwlr_foreign_toplevel_handle_v1.state` value of the window in front.
const ACTIVATED: u32 = 2;

/// Event reported by [`Toplevels`] when a compositor window activates or closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToplevelEvent<'a> {
    Activated { app_id: &'a str, is_home: bool },
    Closed,
}

/// Called when a window comes to the front or closes, with the app IDs of the
/// windows open then (lower case).
pub type OnActivated = Box<dyn Fn(ToplevelEvent<'_>, &[String]) + Send>;

/// Whether a compositor toplevel belongs to the RustTV launcher itself.
/// Anonymous video-player windows (empty `app_id`, non-RustTV title) must
/// not be mistaken for Home.
pub(crate) fn is_launcher_window(app_id: &str, title: &str) -> bool {
    app_id.to_ascii_lowercase().contains("rusttv")
        || (app_id.is_empty() && title.eq_ignore_ascii_case("rusttv"))
}

/// The app windows the compositor reports, updated on a thread of their own.
#[derive(Clone)]
pub struct Toplevels {
    shared: Arc<Mutex<Shared>>,
    connection: Connection,
    seat: WlSeat,
}

impl std::fmt::Debug for Toplevels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Toplevels").finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Shared {
    windows: Vec<Window>,
    /// Apps left while they were starting (Home): the first window of one
    /// that comes to the front before `until` is minimized instead.
    held: Vec<Held>,
    /// Counts activations, for [`Window::last_front`].
    activations: u64,
}

/// An app whose window must not cover Home ([`Toplevels::hold_back`]).
struct Held {
    /// App IDs of its window, lower case.
    keys: Vec<String>,
    until: Instant,
}

impl Shared {
    /// Whether a window of `app_id` coming to the front is held back; it is
    /// so only once.
    fn take_held(&mut self, app_id: &str, now: Instant) -> bool {
        self.held.retain(|held| held.until > now);
        let app_id = app_id.to_lowercase();
        let Some(index) = self
            .held
            .iter()
            .position(|held| held.keys.contains(&app_id))
        else {
            return false;
        };
        self.held.remove(index);
        true
    }

    fn app_ids(&self) -> Vec<String> {
        self.windows
            .iter()
            .filter(|window| !window.app_id.is_empty())
            .map(|window| window.app_id.to_lowercase())
            .collect()
    }
}

struct Window {
    handle: ZwlrForeignToplevelHandleV1,
    app_id: String,
    title: String,
    activated: bool,
    /// When it last came to the front ([`Shared::activations`]); 0 never.
    last_front: u64,
    /// State received since the last `done`.
    pending_app_id: Option<String>,
    pending_title: Option<String>,
    pending_activated: Option<bool>,
}

impl Toplevels {
    /// Connects to the compositor (`WAYLAND_DISPLAY`) and follows its windows.
    /// `None` if there is no compositor or it lacks the protocol.
    pub fn start(on_activated: OnActivated) -> Option<Self> {
        let connection = Connection::connect_to_env()
            .map_err(|error| log::warn!("no Wayland connection for the app windows: {error}"))
            .ok()?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection)
            .map_err(|error| log::warn!("reading the Wayland globals failed: {error}"))
            .ok()?;
        let qh = queue.handle();
        let _manager: ZwlrForeignToplevelManagerV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|error| {
                log::warn!(
                    "the compositor does not list app windows ({error}); apps may start twice"
                );
            })
            .ok()?;
        let seat: WlSeat = globals
            .bind(&qh, 1..=1, ())
            .map_err(|error| log::warn!("no Wayland seat: {error}"))
            .ok()?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut state = State {
            shared: shared.clone(),
            on_activated,
        };
        let spawned = std::thread::Builder::new()
            .name("rusttv-windows".into())
            .spawn(move || {
                loop {
                    if let Err(error) = queue.blocking_dispatch(&mut state) {
                        log::warn!("following the app windows stopped: {error}");
                        return;
                    }
                }
            });
        if let Err(error) = spawned {
            log::warn!("no thread for the app windows: {error}");
            return None;
        }
        Some(Self {
            shared,
            connection,
            seat,
        })
    }

    /// The app ID of the window in front, if it is not a window of the
    /// launcher's (and has a non-empty app ID).
    pub fn front(&self) -> Option<String> {
        lock(&self.shared)
            .windows
            .iter()
            .find(|window| {
                window.activated
                    && !window.app_id.is_empty()
                    && !is_launcher_window(&window.app_id, &window.title)
            })
            .map(|window| window.app_id.clone())
    }

    /// The app IDs of the open windows, lower case.
    pub fn app_ids(&self) -> Vec<String> {
        lock(&self.shared).app_ids()
    }

    /// Brings the window whose app ID matches one of `keys` (lower case) to
    /// the front; whether there was one. Of an app's windows, the one last
    /// in front: Moonlight's stream rather than its menu behind it.
    pub fn activate(&self, keys: &[String]) -> bool {
        let shared = lock(&self.shared);
        let Some(index) = newest(
            shared
                .windows
                .iter()
                .map(|window| (window.app_id.as_str(), window.last_front)),
            keys,
        ) else {
            return false;
        };
        let window = &shared.windows[index];
        window.handle.activate(&self.seat);
        if let Err(error) = self.connection.flush() {
            log::warn!("raising {} failed: {error}", window.app_id);
            return false;
        }
        true
    }
}

/// The index of the window last in front among those (app ID, last time in
/// front) whose app ID is one of `keys`; on a tie (never in front) the first.
fn newest<'a>(windows: impl Iterator<Item = (&'a str, u64)>, keys: &[String]) -> Option<usize> {
    let mut best: Option<(usize, u64)> = None;
    for (index, (app_id, last_front)) in windows.enumerate() {
        if keys.contains(&app_id.to_lowercase())
            && best.is_none_or(|(_, newest)| last_front > newest)
        {
            best = Some((index, last_front));
        }
    }
    best.map(|(index, _)| index)
}

impl Toplevels {
    /// Keeps the next window of the app with these `keys` (lower case) from
    /// covering Home: it is minimized when it comes to the front, until
    /// `until` or [`Toplevels::release`].
    pub fn hold_back(&self, keys: Vec<String>, until: Instant) {
        let mut shared = lock(&self.shared);
        shared.held.retain(|held| held.keys != keys);
        shared.held.push(Held { keys, until });
    }

    /// The app with these `keys` was opened again: its window may come to
    /// the front.
    pub fn release(&self, keys: &[String]) {
        lock(&self.shared).held.retain(|held| held.keys != keys);
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

struct State {
    shared: Arc<Mutex<Shared>>,
    on_activated: OnActivated,
}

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

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let manager::Event::Toplevel { toplevel } = event {
            lock(&state.shared).windows.push(Window {
                handle: toplevel,
                app_id: String::new(),
                title: String::new(),
                activated: false,
                last_front: 0,
                pending_app_id: None,
                pending_title: None,
                pending_activated: None,
            });
        }
    }

    event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        manager::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrForeignToplevelHandleV1,
        event: handle::Event,
        _: &(),
        connection: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut shared = lock(&state.shared);
        let Some(index) = shared
            .windows
            .iter()
            .position(|window| window.handle.id() == proxy.id())
        else {
            return;
        };
        let mut activated_app = None;
        let mut closed = false;
        match event {
            handle::Event::Title { title } => shared.windows[index].pending_title = Some(title),
            handle::Event::AppId { app_id } => shared.windows[index].pending_app_id = Some(app_id),
            handle::Event::State { state: states } => {
                let activated = states
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|bytes| u32::from_ne_bytes(*bytes))
                    .any(|value| value == ACTIVATED);
                shared.windows[index].pending_activated = Some(activated);
            }
            handle::Event::Done => {
                let now = shared.activations + 1;
                let window = &mut shared.windows[index];
                if let Some(title) = window.pending_title.take() {
                    window.title = title;
                }
                if let Some(app_id) = window.pending_app_id.take() {
                    if window.app_id.is_empty() {
                        log::info!("window of {app_id} opened");
                    }
                    window.app_id = app_id;
                }
                if let Some(activated) = window.pending_activated.take() {
                    let came_up = activated && !window.activated;
                    window.activated = activated;
                    if came_up {
                        let app_id = window.app_id.clone();
                        let is_home = is_launcher_window(&app_id, &window.title);
                        let title_note = window.title.clone();
                        if shared.take_held(&app_id, Instant::now()) {
                            // Home was pressed while it started: Home stays.
                            log::info!("window of {app_id} kept behind Home");
                            shared.windows[index].handle.set_minimized();
                            if let Err(error) = connection.flush() {
                                log::warn!("minimizing {app_id} failed: {error}");
                            }
                        } else {
                            if app_id.is_empty() {
                                log::info!("window of (anonymous, title={title_note:?}) activated");
                            } else {
                                log::info!("window of {app_id} activated");
                            }
                            shared.windows[index].last_front = now;
                            activated_app = Some((app_id, is_home));
                        }
                    }
                }
                if activated_app.is_some() {
                    shared.activations = now;
                }
            }
            handle::Event::Closed => {
                let window = shared.windows.remove(index);
                window.handle.destroy();
                closed = true;
            }
            _ => {}
        }
        let open = shared.app_ids();
        drop(shared);
        if let Some((app_id, is_home)) = activated_app {
            (state.on_activated)(
                ToplevelEvent::Activated {
                    app_id: &app_id,
                    is_home,
                },
                &open,
            );
        } else if closed {
            (state.on_activated)(ToplevelEvent::Closed, &open);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn held(keys: &[&str], until: Instant) -> Held {
        Held {
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            until,
        }
    }

    #[test]
    fn a_held_app_is_kept_back_once() {
        let now = Instant::now();
        let mut shared = Shared::default();
        shared.held.push(held(
            &["org.kde.kdeconnect.app", "kdeconnect-app"],
            now + Duration::from_secs(30),
        ));
        assert!(!shared.take_held("firefox", now), "another app comes up");
        assert!(
            shared.take_held("org.kde.kdeconnect.App", now),
            "app IDs in any case"
        );
        assert!(
            !shared.take_held("org.kde.kdeconnect.app", now),
            "only its first window"
        );
    }

    #[test]
    fn a_hold_ends_with_the_launch_timeout() {
        let now = Instant::now();
        let mut shared = Shared::default();
        shared
            .held
            .push(held(&["kodi"], now + Duration::from_secs(30)));
        assert!(!shared.take_held("kodi", now + Duration::from_secs(31)));
        assert!(shared.held.is_empty());
    }

    #[test]
    fn an_app_comes_back_with_the_window_last_in_front() {
        let keys = ["com.moonlight_stream.moonlight".to_owned()];
        // Moonlight's menu first, then its stream window over it.
        let windows = [
            ("com.moonlight_stream.Moonlight", 3),
            ("org.kde.dolphin", 5),
            ("com.moonlight_stream.Moonlight", 4),
        ];
        assert_eq!(newest(windows.into_iter(), &keys), Some(2));
        // Never in front yet: the first one, as before.
        let fresh = [
            ("org.kde.dolphin", 0),
            ("com.moonlight_stream.Moonlight", 0),
        ];
        assert_eq!(newest(fresh.into_iter(), &keys), Some(1));
        assert_eq!(newest([("org.kde.dolphin", 9)].into_iter(), &keys), None);
    }

    #[test]
    fn identifies_launcher_window_without_catching_anonymous_players() {
        assert!(is_launcher_window("", "RustTV"));
        assert!(is_launcher_window("rusttv-launcher-linux", ""));
        assert!(!is_launcher_window("", "Video Player"));
        assert!(!is_launcher_window("", ""));
        assert!(!is_launcher_window("mpv", "RustTV"));
    }
}
