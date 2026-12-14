//! The apps the launcher started and keeps running: one instance per app,
//! at most [`Limits::max_apps`] at once, and background apps closed when
//! memory runs low. The least recently used app closes first. Apps in the
//! background can be frozen (SIGSTOP), like Android's cached-app freezer:
//! they keep their memory but take no CPU or GPU time from the app in front.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};

/// How many apps run and how much memory they leave.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Limits {
    /// Apps kept running besides the launcher; starting one more closes the
    /// least recently used. `None`: no limit.
    pub max_apps: Option<usize>,
    /// Close background apps (least recently used first) while the kernel's
    /// `MemAvailable` is below this many MiB. `None`: never.
    pub min_available_mib: Option<u64>,
    /// Close background apps the same way while more than this many MiB of
    /// swap are in use, so the box stays responsive instead of swapping.
    /// `None`: never.
    pub max_swap_mib: Option<u64>,
    /// Stop (SIGSTOP) every app but the one in front, and continue it when
    /// its window comes to the front again. Also pauses background music.
    pub freeze_background: bool,
    /// Apps (desktop file IDs without `.desktop`, any case) that are never
    /// frozen (only muted) and are closed for memory only after every other
    /// background app: those that must keep talking to the network, such as a game
    /// stream, which a paused app loses.
    pub keep_running: Vec<String>,
}

impl Limits {
    fn keeps_running(&self, id: &str) -> bool {
        let app = id.strip_suffix(".desktop").unwrap_or(id);
        self.keep_running
            .iter()
            .any(|kept| kept.eq_ignore_ascii_case(app))
    }
}

/// How long an app has to quit after SIGTERM before it gets SIGKILL.
const GRACE: Duration = Duration::from_secs(5);

/// How often available memory is checked.
const MEMORY_POLL: Duration = Duration::from_secs(2);

/// Grace period before freezing background apps when Home activates, so
/// brief launcher activations during app window switches (e.g. opening a
/// video player window) never freeze the switching app mid-transition.
const HOME_FREEZE_DELAY: Duration = Duration::from_millis(1200);

/// After closing an app for memory, how long to wait before judging memory
/// again: the app needs time to exit and hand its memory back.
const MEMORY_SETTLE: Duration = Duration::from_secs(6);

#[derive(Debug, Default)]
struct FreezeState {
    generation: u64,
    deadline: Option<Instant>,
    open: Vec<String>,
    stopped: bool,
}

/// Shared wakeup signal between [`Tasks`] and the `rusttv-freeze` thread so
/// Home activations can delay `SIGSTOP` with zero CPU wakeups when idle.
#[derive(Debug, Default)]
struct FreezeWake {
    state: Mutex<FreezeState>,
    cond: Condvar,
}

impl FreezeWake {
    fn lock(&self) -> MutexGuard<'_, FreezeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn generation(&self) -> u64 {
        self.lock().generation
    }

    fn cancel(&self, open: Option<&[String]>) {
        let mut state = self.lock();
        state.generation = state.generation.wrapping_add(1);
        state.deadline = None;
        if let Some(open) = open {
            open.clone_into(&mut state.open);
        }
        self.cond.notify_one();
    }

    fn schedule(&self, delay: Duration, open: &[String]) {
        let mut state = self.lock();
        state.generation = state.generation.wrapping_add(1);
        state.deadline = Some(Instant::now() + delay);
        open.clone_into(&mut state.open);
        self.cond.notify_one();
    }

    fn update_open(&self, open: &[String]) {
        let mut state = self.lock();
        if state.deadline.is_some() {
            open.clone_into(&mut state.open);
        }
    }

    fn stop(&self) {
        let mut state = self.lock();
        state.generation = state.generation.wrapping_add(1);
        state.deadline = None;
        state.stopped = true;
        self.cond.notify_all();
    }
}

/// Shared wakeup signal between [`Tasks`] and the `rusttv-memory` thread so
/// the memory watcher parks with zero wakeups while fewer than two apps run.
#[derive(Debug, Default)]
struct MemoryWake {
    /// `(running_app_count, stopped)`.
    state: Mutex<(usize, bool)>,
    cond: Condvar,
}

impl MemoryWake {
    fn set_count(&self, count: usize) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.0 = count;
        if count >= 2 {
            self.cond.notify_one();
        }
    }

    fn stop(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.1 = true;
        self.cond.notify_all();
    }
}

/// The running apps, shared with the threads that wait for them.
#[derive(Debug, Default)]
pub struct Tasks {
    limits: Limits,
    running: Mutex<Vec<Task>>,
    /// The app whose window was last in front (not the launcher's).
    front: Mutex<Option<String>>,
    /// Wakes `rusttv-memory` only when two or more apps are running.
    wake: Arc<MemoryWake>,
    home_freeze_delay: Duration,
    freeze_wake: Arc<FreezeWake>,
}

impl Drop for Tasks {
    fn drop(&mut self) {
        self.wake.stop();
        self.freeze_wake.stop();
    }
}

#[derive(Debug, Clone)]
struct Task {
    id: String,
    /// The app's process group (its first process's PID).
    group: i32,
    /// Lower-case app IDs its windows may have.
    keys: Vec<String>,
    /// Reads game controllers itself.
    reads_pads: bool,
    used: Instant,
    closing: bool,
    frozen: bool,
    /// Its sound is muted while it keeps running in the background.
    muted: bool,
}

impl Tasks {
    /// Starts watching memory (and delayed Home freezing) if `limits` asks for it.
    pub fn start(limits: Limits) -> Arc<Self> {
        Self::start_with_home_freeze_delay(limits, HOME_FREEZE_DELAY)
    }

    fn start_with_home_freeze_delay(limits: Limits, home_freeze_delay: Duration) -> Arc<Self> {
        let (min, max_swap) = (limits.min_available_mib, limits.max_swap_mib);
        let freeze_background = limits.freeze_background;
        let wake = Arc::new(MemoryWake::default());
        let freeze_wake = Arc::new(FreezeWake::default());
        let tasks = Arc::new(Self {
            limits,
            running: Mutex::default(),
            front: Mutex::default(),
            wake: wake.clone(),
            home_freeze_delay,
            freeze_wake: freeze_wake.clone(),
        });
        if freeze_background && !home_freeze_delay.is_zero() {
            let weak = Arc::downgrade(&tasks);
            let spawned = std::thread::Builder::new()
                .name("rusttv-freeze".into())
                .spawn(move || {
                    loop {
                        let (expected_gen, open) = {
                            let mut state = freeze_wake.lock();
                            loop {
                                if state.stopped {
                                    return;
                                }
                                let Some(deadline) = state.deadline else {
                                    state = freeze_wake
                                        .cond
                                        .wait(state)
                                        .unwrap_or_else(PoisonError::into_inner);
                                    continue;
                                };
                                let now = Instant::now();
                                if now >= deadline {
                                    state.deadline = None;
                                    break (state.generation, state.open.clone());
                                }
                                (state, _) = freeze_wake
                                    .cond
                                    .wait_timeout(state, deadline - now)
                                    .unwrap_or_else(PoisonError::into_inner);
                            }
                        };
                        let Some(tasks) = weak.upgrade() else {
                            return;
                        };
                        tasks.freeze_if_still_pending(expected_gen, &open);
                    }
                });
            if let Err(error) = spawned {
                log::warn!("no thread to delay background freeze: {error}");
            }
        }
        if min.is_some() || max_swap.is_some() {
            let weak = Arc::downgrade(&tasks);
            let spawned = std::thread::Builder::new()
                .name("rusttv-memory".into())
                .spawn(move || {
                    loop {
                        // Park completely while fewer than 2 apps run (with
                        // 0 or 1 app, `close_one_in_background` never closes
                        // anything, so polling `/proc/meminfo` wastes CPU).
                        {
                            let mut guard =
                                wake.state.lock().unwrap_or_else(PoisonError::into_inner);
                            while guard.0 < 2 && !guard.1 {
                                guard = wake
                                    .cond
                                    .wait(guard)
                                    .unwrap_or_else(PoisonError::into_inner);
                            }
                            if guard.1 {
                                break;
                            }
                        }
                        let Some(tasks) = weak.upgrade() else {
                            break;
                        };
                        let reason =
                            read_meminfo().and_then(|memory| memory_short(memory, min, max_swap));
                        let closed =
                            reason.is_some_and(|reason| tasks.close_one_in_background(reason));
                        drop(tasks);
                        let wait_for = if closed { MEMORY_SETTLE } else { MEMORY_POLL };
                        let guard = wake.state.lock().unwrap_or_else(PoisonError::into_inner);
                        if guard.1 {
                            break;
                        }
                        let _ = wake.cond.wait_timeout(guard, wait_for);
                    }
                });
            if let Err(error) = spawned {
                log::warn!("no thread to watch memory: {error}");
            }
        }
        tasks
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Task>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The running app whose window was last in front of the launcher.
    pub fn front(&self) -> Option<String> {
        let front = self
            .front
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()?;
        self.is_running(&front).then_some(front)
    }

    /// Closes app `id` if it runs.
    pub fn close_app(&self, id: &str) {
        let task = {
            let mut running = self.lock();
            let Some(task) = running
                .iter_mut()
                .find(|task| task.id == id && !task.closing)
            else {
                return;
            };
            task.closing = true;
            task.clone()
        };
        log::info!("closing {id} (asked for)");
        self.close(task);
    }

    /// Whether `id` runs (and is not being closed).
    pub fn is_running(&self, id: &str) -> bool {
        self.lock()
            .iter()
            .any(|task| task.id == id && !task.closing)
    }

    /// The window keys of `id` if it is running (and not being closed); marks
    /// it as just used.
    pub fn reuse(&self, id: &str) -> Option<Vec<String>> {
        let mut running = self.lock();
        let task = running
            .iter_mut()
            .find(|task| task.id == id && !task.closing)?;
        task.used = Instant::now();
        self.freeze_wake.cancel(None);
        if task.frozen {
            task.frozen = false;
            signal(task.group, Signal::CONT);
        }
        Some(task.keys.clone())
    }

    /// The process groups of the apps it follows.
    pub fn groups(&self) -> Vec<u32> {
        self.lock()
            .iter()
            .filter_map(|task| u32::try_from(task.group).ok())
            .collect()
    }

    /// Records a started app, then closes the least recently used others
    /// beyond [`Limits::max_apps`].
    pub fn started(&self, id: &str, group: u32, keys: Vec<String>, reads_pads: bool) {
        let Ok(group) = i32::try_from(group) else {
            return;
        };
        let victims: Vec<Task> = {
            let mut running = self.lock();
            running.push(Task {
                id: id.to_owned(),
                group,
                keys,
                reads_pads,
                used: Instant::now(),
                closing: false,
                frozen: false,
                muted: false,
            });
            let count = running.len();
            self.freeze_wake.cancel(None);
            let Some(max) = self.limits.max_apps else {
                drop(running);
                self.wake.set_count(count);
                return;
            };
            let mut open: Vec<&mut Task> = running
                .iter_mut()
                .filter(|task| !task.closing && task.group != group)
                .collect();
            open.sort_by_key(|task| task.used);
            let excess = (open.len() + 1).saturating_sub(max.max(1));
            let victims: Vec<Task> = open
                .into_iter()
                .take(excess)
                .map(|task| {
                    task.closing = true;
                    task.clone()
                })
                .collect();
            self.wake.set_count(count);
            victims
        };
        for task in victims {
            log::info!(
                "closing {} (more than {:?} apps)",
                task.id,
                self.limits.max_apps
            );
            self.close(task);
        }
    }

    /// The app in process group `group` ended.
    pub fn ended(&self, group: u32) {
        let Ok(group) = i32::try_from(group) else {
            return;
        };
        let count = {
            let mut running = self.lock();
            running.retain(|task| task.group != group);
            running.len()
        };
        self.wake.set_count(count);
    }

    /// Freezes open background apps if `freeze_wake` is still at `expected_gen`.
    fn freeze_if_still_pending(&self, expected_gen: u64, open: &[String]) {
        if !self.limits.freeze_background {
            return;
        }
        // Keep strict 1-way lock ordering: running -> freeze_wake.
        let mut running = self.lock();
        if self.freeze_wake.generation() != expected_gen {
            return;
        }
        for task in running.iter_mut() {
            let windowed = task.keys.iter().any(|key| open.contains(key));
            let kept = self.limits.keeps_running(&task.id);
            if windowed && !task.frozen && !task.closing && !kept {
                task.frozen = true;
                log::info!("freezing {} in the background", task.id);
                signal(task.group, Signal::STOP);
            }
        }
    }

    /// A window with this app ID came to the front (or the launcher itself
    /// when `is_home` is true); `open` are the app IDs of the open windows
    /// (lower case). With [`Limits::freeze_background`]:
    /// - When a tracked app activates, every other windowed app stops at once
    ///   (except [`Limits::keep_running`], which are muted).
    /// - When Home activates, background apps are muted at once but stopping
    ///   (`SIGSTOP`) waits [`HOME_FREEZE_DELAY`] so transient Home flashes during
    ///   app-to-video-player switches do not freeze the app mid-transition.
    /// - When an untracked non-Home window activates (for example a child
    ///   video player whose `app_id` was not matched), the currently active
    ///   front app stays unfrozen and keeps receiving input.
    ///
    /// Returns whether the front app reads game controllers itself; `None`
    /// when Home is in front or no started app matches.
    pub fn activated(&self, app_id: &str, is_home: bool, open: &[String]) -> Option<bool> {
        let app_id = app_id.to_lowercase();
        // Lock ordering: self.front -> self.running -> self.freeze_wake.state.
        let current_front = self
            .front
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut running = self.lock();

        if is_home {
            for task in running.iter_mut() {
                let kept = self.limits.keeps_running(&task.id);
                if kept && !task.muted && !task.closing {
                    task.muted = true;
                    super::audio::set_muted(task.id.clone(), task.group, true);
                }
            }
            if self.limits.freeze_background {
                if self.home_freeze_delay.is_zero() {
                    self.freeze_wake.cancel(Some(open));
                    for task in running.iter_mut() {
                        let windowed = task.keys.iter().any(|key| open.contains(key));
                        let kept = self.limits.keeps_running(&task.id);
                        if windowed && !task.frozen && !task.closing && !kept {
                            task.frozen = true;
                            log::info!("freezing {} in the background", task.id);
                            signal(task.group, Signal::STOP);
                        }
                    }
                } else {
                    self.freeze_wake.schedule(self.home_freeze_delay, open);
                }
            }
            return None;
        }

        self.freeze_wake.cancel(Some(open));
        let matched = !app_id.is_empty()
            && running
                .iter()
                .any(|task| !task.closing && task.keys.contains(&app_id));

        if matched {
            let mut front_id = None;
            for task in running.iter_mut() {
                let front = task.keys.contains(&app_id);
                if front {
                    task.used = Instant::now();
                    front_id = Some((task.id.clone(), task.reads_pads));
                }
                let windowed = task.keys.iter().any(|key| open.contains(key));
                let kept = self.limits.keeps_running(&task.id);
                if front && task.muted {
                    task.muted = false;
                    super::audio::set_muted(task.id.clone(), task.group, false);
                } else if !front && kept && !task.muted && !task.closing {
                    task.muted = true;
                    super::audio::set_muted(task.id.clone(), task.group, true);
                }
                if front && task.frozen {
                    task.frozen = false;
                    signal(task.group, Signal::CONT);
                } else if !front
                    && windowed
                    && !task.frozen
                    && !task.closing
                    && self.limits.freeze_background
                    && !kept
                {
                    task.frozen = true;
                    log::info!("freezing {} in the background", task.id);
                    signal(task.group, Signal::STOP);
                }
            }
            drop(running);
            let (id, reads_pads) = front_id?;
            *self.front.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
            return Some(reads_pads);
        }

        let active_id = current_front
            .filter(|id| running.iter().any(|task| task.id == *id && !task.closing))?;

        let mut active_reads_pads = None;
        for task in running.iter_mut() {
            let front = task.id == active_id;
            if front {
                task.used = Instant::now();
                active_reads_pads = Some(task.reads_pads);
            }
            let windowed = task.keys.iter().any(|key| open.contains(key));
            let kept = self.limits.keeps_running(&task.id);
            if front && task.muted {
                task.muted = false;
                super::audio::set_muted(task.id.clone(), task.group, false);
            } else if !front && kept && !task.muted && !task.closing {
                task.muted = true;
                super::audio::set_muted(task.id.clone(), task.group, true);
            }
            if front && task.frozen {
                task.frozen = false;
                signal(task.group, Signal::CONT);
            } else if !front
                && windowed
                && !task.frozen
                && !task.closing
                && self.limits.freeze_background
                && !kept
            {
                task.frozen = true;
                log::info!("freezing {} in the background", task.id);
                signal(task.group, Signal::STOP);
            }
        }
        log::info!("untracked window {app_id:?} activated; keeping {active_id} running");
        active_reads_pads
    }

    /// A window closed; `open` are the app IDs of those still open (lower
    /// case). A frozen app left without a window continues: it is quitting
    /// (its window closed before it was frozen) and must run to the end.
    pub fn window_closed(&self, open: &[String]) {
        for task in self.lock().iter_mut() {
            if task.frozen && !task.keys.iter().any(|key| open.contains(key)) {
                task.frozen = false;
                log::info!("continuing {}: its window closed", task.id);
                signal(task.group, Signal::CONT);
            }
        }
        self.freeze_wake.update_open(open);
    }

    /// Whether the app is frozen.
    #[cfg(test)]
    fn is_frozen(&self, id: &str) -> bool {
        self.lock().iter().any(|task| task.id == id && task.frozen)
    }

    /// Closes one background app: never the most recently used one, apps in
    /// [`Limits::keep_running`] only when no other is left, else the least
    /// recently used. Whether one was closed.
    fn close_one_in_background(&self, reason: &str) -> bool {
        let victim = {
            let mut running = self.lock();
            let mut open: Vec<&mut Task> =
                running.iter_mut().filter(|task| !task.closing).collect();
            if open.len() < 2 {
                return false;
            }
            open.sort_by_key(|task| task.used);
            open.pop();
            // `min_by_key` keeps the first of equals: the least recently used.
            let Some(task) = open
                .into_iter()
                .min_by_key(|task| self.limits.keeps_running(&task.id))
            else {
                return false;
            };
            task.closing = true;
            task.clone()
        };
        log::warn!("closing {} ({reason})", victim.id);
        self.close(victim);
        true
    }

    /// SIGTERM to the app's process group; SIGKILL if it is still there
    /// after [`GRACE`].
    fn close(&self, task: Task) {
        let Some(pid) = Pid::from_raw(task.group) else {
            return;
        };
        if let Err(error) = kill_process_group(pid, Signal::TERM) {
            log::warn!("stopping {} failed: {error}", task.id);
            return;
        }
        // A frozen app must run to handle SIGTERM.
        signal(task.group, Signal::CONT);
        let name = task.id.clone();
        let spawned = std::thread::Builder::new()
            .name("rusttv-app-close".into())
            .spawn(move || {
                std::thread::sleep(GRACE);
                if test_kill_process_group(pid).is_ok() {
                    log::warn!("{} ignored SIGTERM; killing it", task.id);
                    let _ = kill_process_group(pid, Signal::KILL);
                }
            });
        if let Err(error) = spawned {
            log::warn!("no thread to finish closing {name}: {error}");
        }
    }
}

/// The process group of a running `program` (a file name) of this user that
/// leads a group of its own, as apps the launcher starts do, and isn't one
/// of the `tracked` groups: an app left running by an earlier launcher.
pub fn find_group(program: &str, tracked: &[u32]) -> Option<u32> {
    use std::os::unix::fs::MetadataExt as _;
    let uid = rustix::process::getuid().as_raw();
    let me = std::process::id();
    let mut found: Vec<u32> = fs::read_dir("/proc")
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            if pid == me || tracked.contains(&pid) || entry.metadata().ok()?.uid() != uid {
                return None;
            }
            let dir = entry.path();
            let stat = fs::read_to_string(dir.join("stat")).ok()?;
            let cmdline = fs::read(dir.join("cmdline")).ok()?;
            let exe = fs::read_link(dir.join("exe")).ok();
            (leads_group(&stat, pid) && runs(exe.as_deref(), &cmdline, program)).then_some(pid)
        })
        .collect();
    // The oldest, should there be more.
    found.sort_unstable();
    found.first().copied()
}

/// Whether `/proc/<pid>/stat` says `pid` leads its process group.
fn leads_group(stat: &str, pid: u32) -> bool {
    // "pid (comm) state ppid pgrp …"; comm may hold spaces and parentheses.
    stat.rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(2))
        .and_then(|group| group.parse::<u32>().ok())
        == Some(pid)
}

/// Whether a process with this executable (`/proc/<pid>/exe`) and
/// `/proc/<pid>/cmdline` runs `program`: the executable or the first
/// argument is it. A script counts under the interpreter its `#!` line
/// names, as the kernel starts it (`/bin/sh /usr/bin/kodi`): only then is
/// the second argument looked at, so `vim kodi` is not Kodi.
fn runs(exe: Option<&Path>, cmdline: &[u8], program: &str) -> bool {
    let named = |path: &Path| path.file_name().is_some_and(|name| name == program);
    if exe.is_some_and(named) {
        return true;
    }
    let mut args = cmdline
        .split(|&byte| byte == 0)
        .map(|arg| PathBuf::from(&*String::from_utf8_lossy(arg)));
    let Some(first) = args.next() else {
        return false;
    };
    if named(&first) {
        return true;
    }
    args.next().is_some_and(|script| {
        script.is_absolute() && named(&script) && interpreter(&script).is_some_and(|it| it == first)
    })
}

/// The interpreter a script's `#!` line names, if it has one.
fn interpreter(script: &Path) -> Option<PathBuf> {
    use std::io::Read as _;
    let mut head = [0_u8; 256];
    let read = fs::File::open(script).ok()?.read(&mut head).ok()?;
    let line = head.get(..read)?.strip_prefix(b"#!")?;
    let line = line.split(|&byte| byte == b'\n').next()?;
    let path = String::from_utf8_lossy(line);
    path.split_whitespace().next().map(PathBuf::from)
}

/// Sends `sig` to process group `group`; logs a failure.
fn signal(group: i32, sig: Signal) {
    let Some(pid) = Pid::from_raw(group) else {
        return;
    };
    if let Err(error) = kill_process_group(pid, sig) {
        log::warn!("signal {sig:?} to process group {group} failed: {error}");
    }
}

/// `MemAvailable` from `/proc/meminfo`, in MiB.
/// What `/proc/meminfo` says, in MiB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Memory {
    available: u64,
    swap_used: u64,
}

fn read_meminfo() -> Option<Memory> {
    parse_meminfo(&fs::read_to_string("/proc/meminfo").ok()?)
}

fn parse_meminfo(text: &str) -> Option<Memory> {
    let field = |name: &str| -> Option<u64> {
        let line = text.lines().find(|line| line.starts_with(name))?;
        line.get(name.len()..)?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    let available = field("MemAvailable:")?;
    // No swap at all reads as none in use.
    let swap_used = field("SwapTotal:")
        .zip(field("SwapFree:"))
        .map_or(0, |(total, free)| total.saturating_sub(free));
    Some(Memory {
        available: available / 1024,
        swap_used: swap_used / 1024,
    })
}

/// Why a background app must close now, if it must.
fn memory_short(memory: Memory, min: Option<u64>, max_swap: Option<u64>) -> Option<&'static str> {
    if min.is_some_and(|min| memory.available < min) {
        Some("memory is low")
    } else if max_swap.is_some_and(|max| memory.swap_used > max) {
        Some("swap is in use")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_apps_by_program_and_group() {
        assert!(leads_group("23840 (dolphin) S 1 23840 23840 0", 23840));
        assert!(leads_group("77 (odd ) name) S 1 77 77", 77));
        assert!(!leads_group("23841 (dolphin) S 23840 23840 23840", 23841));
        assert!(runs(None, b"dolphin\0", "dolphin"));
        assert!(runs(None, b"/usr/bin/dolphin\0--new-window\0", "dolphin"));
        // The executable counts whatever the first argument says.
        assert!(runs(Some(Path::new("/usr/bin/dolphin")), b"x\0", "dolphin"));
        assert!(!runs(None, b"/usr/bin/dolphin-helper\0", "dolphin"));
        assert!(!runs(None, b"", "dolphin"));
        // Another program merely given the name is not it.
        assert!(!runs(
            Some(Path::new("/usr/bin/vim")),
            b"vim\0kodi\0",
            "kodi"
        ));
        // A wrapper script, under the interpreter its #! line names.
        let dir = std::env::temp_dir().join(format!("rusttv-runs-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("kodi");
        fs::write(&script, "#!/bin/sh\nexec kodi.bin\n").unwrap();
        let cmdline = |first: &str| format!("{first}\0{}\0", script.display()).into_bytes();
        assert!(runs(
            Some(Path::new("/usr/bin/dash")),
            &cmdline("/bin/sh"),
            "kodi"
        ));
        assert!(!runs(
            Some(Path::new("/usr/bin/vim")),
            &cmdline("vim"),
            "kodi"
        ));
        // Relative: not how the kernel starts a script.
        assert!(!runs(None, b"/bin/sh\0kodi\0", "kodi"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_available_memory_and_swap_in_use() {
        let text = "MemTotal:  941056 kB\nMemFree:  61164 kB\nMemAvailable:  201600 kB\n\
                    SwapTotal:  941052 kB\nSwapFree:  335900 kB\n";
        assert_eq!(
            parse_meminfo(text),
            Some(Memory {
                available: 196,
                swap_used: 590
            })
        );
        let no_swap = "MemAvailable:  512000 kB\n";
        assert_eq!(
            parse_meminfo(no_swap).map(|memory| memory.swap_used),
            Some(0)
        );
        assert_eq!(parse_meminfo("MemFree: 1 kB\n"), None);
    }

    #[test]
    fn closes_for_low_memory_or_for_swap_in_use() {
        let memory = |available, swap_used| Memory {
            available,
            swap_used,
        };
        assert_eq!(
            memory_short(memory(250, 0), Some(300), Some(100)),
            Some("memory is low")
        );
        assert_eq!(
            memory_short(memory(400, 150), Some(300), Some(100)),
            Some("swap is in use")
        );
        assert_eq!(memory_short(memory(400, 50), Some(300), Some(100)), None);
        assert_eq!(memory_short(memory(10, 900), None, None), None);
    }

    #[test]
    fn a_kept_app_is_never_frozen_and_closes_last() {
        let limits = Limits {
            freeze_background: true,
            keep_running: vec!["com.moonlight_stream.Moonlight".into()],
            ..Limits::default()
        };
        assert!(limits.keeps_running("com.moonlight_stream.Moonlight.desktop"));
        assert!(limits.keeps_running("COM.moonlight_stream.moonlight"));
        assert!(!limits.keeps_running("org.kde.dolphin.desktop"));
        let tasks = Tasks::start(limits);
        let moonlight = "com.moonlight_stream.Moonlight.desktop";
        tasks.started(
            moonlight,
            4_000_010,
            vec!["com.moonlight_stream.moonlight".into()],
            false,
        );
        tasks.started(
            "org.kde.dolphin.desktop",
            4_000_011,
            vec!["org.kde.dolphin".into()],
            false,
        );
        tasks.started(
            "org.gnome.Loupe.desktop",
            4_000_012,
            vec!["org.gnome.loupe".into()],
            false,
        );
        let open = [
            "com.moonlight_stream.moonlight",
            "org.kde.dolphin",
            "org.gnome.loupe",
        ]
        .map(str::to_owned);
        tasks.activated("org.gnome.loupe", false, &open);
        let frozen = |id: &str| tasks.lock().iter().any(|task| task.id == id && task.frozen);
        assert!(!frozen(moonlight), "a game stream keeps running");
        assert!(frozen("org.kde.dolphin.desktop"));
        // Moonlight is the least recently used, yet Dolphin goes first; the
        // app in front never does.
        assert!(tasks.close_one_in_background("test"));
        assert!(!tasks.is_running("org.kde.dolphin.desktop"));
        assert!(tasks.is_running(moonlight));
        assert!(tasks.close_one_in_background("test"));
        assert!(!tasks.is_running(moonlight));
        assert!(!tasks.close_one_in_background("test"));
        assert!(tasks.is_running("org.gnome.Loupe.desktop"));
    }

    #[test]
    fn reuses_a_running_app_and_forgets_it_when_it_ends() {
        let tasks = Tasks::start(Limits::default());
        assert_eq!(tasks.reuse("kodi.desktop"), None);
        tasks.started("kodi.desktop", 4_000_000, vec!["kodi".into()], true);
        assert_eq!(tasks.reuse("kodi.desktop"), Some(vec!["kodi".to_owned()]));
        tasks.ended(4_000_000);
        assert_eq!(tasks.reuse("kodi.desktop"), None);
    }

    #[test]
    fn freezes_apps_with_a_window_but_not_one_that_is_quitting() {
        let tasks = Tasks::start_with_home_freeze_delay(
            Limits {
                freeze_background: true,
                ..Limits::default()
            },
            Duration::ZERO,
        );
        // Groups that don't exist: the signals fail, the bookkeeping counts.
        tasks.started("mpv.desktop", 4_000_002, vec!["mpv".into()], false);
        tasks.started("kodi.desktop", 4_000_003, vec!["kodi".into()], false);
        let both = ["mpv".to_owned(), "kodi".to_owned()];
        tasks.activated("mpv", false, &both);
        assert!(tasks.is_frozen("kodi.desktop"));
        assert!(!tasks.is_frozen("mpv.desktop"));
        // mpv quits: its window closes first, then Home comes to the front.
        let kodi = ["kodi".to_owned()];
        tasks.window_closed(&kodi);
        tasks.activated("", true, &kodi);
        assert!(!tasks.is_frozen("mpv.desktop"), "a quitting app runs on");
        // Frozen first, window closed after: it continues.
        tasks.activated("", true, &both);
        assert!(tasks.is_frozen("mpv.desktop"));
        tasks.window_closed(&kodi);
        assert!(!tasks.is_frozen("mpv.desktop"));
        assert!(tasks.is_frozen("kodi.desktop"));
    }

    #[test]
    fn remembers_the_app_last_in_front_but_not_the_launcher() {
        let limits = Limits {
            freeze_background: false,
            ..Limits::default()
        };
        let tasks = Tasks::start(limits);
        assert_eq!(tasks.front(), None);
        tasks.started(
            "org.kde.dolphin.desktop",
            4_000_001,
            vec!["org.kde.dolphin".into()],
            false,
        );
        let open = ["org.kde.dolphin".to_owned()];
        assert_eq!(
            tasks.activated("org.kde.dolphin", false, &open),
            Some(false)
        );
        // The launcher's own window comes to the front: Dolphin stays the one.
        assert_eq!(tasks.activated("", true, &open), None);
        assert_eq!(tasks.front().as_deref(), Some("org.kde.dolphin.desktop"));
        tasks.ended(4_000_001);
        assert_eq!(tasks.front(), None);
    }

    #[test]
    fn transient_home_activation_does_not_freeze_switching_app() {
        let tasks = Tasks::start_with_home_freeze_delay(
            Limits {
                freeze_background: true,
                ..Limits::default()
            },
            Duration::from_millis(80),
        );
        tasks.started(
            "arte.desktop",
            4_000_004,
            vec!["tvwebapp-arte".into()],
            false,
        );
        let open = ["tvwebapp-arte".to_owned()];
        assert_eq!(tasks.activated("tvwebapp-arte", false, &open), Some(false));
        // App closes one window or compositor briefly activates Home while
        // switching to the player window.
        assert_eq!(tasks.activated("", true, &open), None);
        assert!(
            !tasks.is_frozen("arte.desktop"),
            "app must not freeze immediately on transient Home"
        );
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(tasks.activated("tvwebapp-arte", false, &open), Some(false));
        // Wait well past the original grace period to prove the timer was cancelled.
        std::thread::sleep(Duration::from_millis(120));
        assert!(!tasks.is_frozen("arte.desktop"));
    }

    #[test]
    fn staying_on_home_freezes_after_grace_delay() {
        let tasks = Tasks::start_with_home_freeze_delay(
            Limits {
                freeze_background: true,
                ..Limits::default()
            },
            Duration::from_millis(40),
        );
        tasks.started(
            "arte.desktop",
            4_000_005,
            vec!["tvwebapp-arte".into()],
            false,
        );
        let open = ["tvwebapp-arte".to_owned()];
        tasks.activated("tvwebapp-arte", false, &open);
        tasks.activated("", true, &open);
        assert!(!tasks.is_frozen("arte.desktop"));
        std::thread::sleep(Duration::from_millis(120));
        assert!(
            tasks.is_frozen("arte.desktop"),
            "background app should freeze after staying on Home"
        );
    }

    #[test]
    fn untracked_child_video_window_does_not_freeze_front_app() {
        let tasks = Tasks::start_with_home_freeze_delay(
            Limits {
                freeze_background: true,
                ..Limits::default()
            },
            Duration::from_millis(200),
        );
        tasks.started(
            "arte.desktop",
            4_000_006,
            vec!["tvwebapp-arte".into()],
            false,
        );
        tasks.started("kodi.desktop", 4_000_007, vec!["kodi".into()], true);
        let both = [
            "tvwebapp-arte".to_owned(),
            "kodi".to_owned(),
            "gtkwaylandsink".to_owned(),
        ];
        assert_eq!(tasks.activated("tvwebapp-arte", false, &both), Some(false));
        assert!(tasks.is_frozen("kodi.desktop"));
        // ATL/GStreamer opens an untracked player window while arte is in front.
        assert_eq!(tasks.activated("gtkwaylandsink", false, &both), Some(false));
        assert!(
            !tasks.is_frozen("arte.desktop"),
            "front app must stay running when its child video window activates"
        );
        assert!(tasks.is_frozen("kodi.desktop"));
    }
}
