//! The Settings page and the review screen in the window (HISTORY.md § 8):
//! opening them, routing keys, approving and applying, and drawing them.
//!
//! Data comes from the history thread off the UI thread and is picked up
//! by a short timer, so Home never waits for it.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use rusttv_history::door::ApprovedChange;
use rusttv_history::tv::{ApplyOutcome, Refused};
use rusttv_history::{Author, Change, PackageState, SETTING_KEYS, State, diff};
use slint::{
    ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode,
};

use super::{
    AboutListRow, Controller, HistoryListRow, HistoryPanel, HomeWindow, ReviewLine, SettingsRow,
    Strings,
};
use crate::corners::CornerEdit;
use crate::device::ControlKind;
use crate::history::History;
use crate::model::Input;
use crate::order_file;
use crate::panels::{self, CLOCK_SET_AFTER};
use crate::review::{Arrow, Outcome, Phase, Review};
use crate::settings::{AboutRow, Action, Draft, EntryView, Overview, Section, SettingsPage};

/// How long after leaving the screen the history is packed (HISTORY.md § 3):
/// not at once, so it doesn't compete with the app being opened.
const PACK_AFTER: Duration = Duration::from_secs(5);

/// Panel rows visible at once for each `(rows_tall, has_note)` combination.
const fn visible_panel_rows(tall: bool, has_note: bool) -> usize {
    match (tall, has_note) {
        (true, true) => 5,
        (true, false) => 6,
        (false, true) => 7,
        (false, false) => 8,
    }
}

/// Pixels per module of a Settings QR code; Slint scales it to the panel.
const CODE_SCALE: usize = 8;

/// How often Settings reads the platform's tabs again while a QR code is
/// shown (a sign-in on a phone changes the tab).
const CODE_EVERY: Duration = Duration::from_secs(3);

/// Review lines visible at once.
const REVIEW_ROWS: usize = 8;

/// Where RustTV's source code is (the About tab's Source row; the About
/// page says it in its template's "Source: …" text).
const SOURCE: &str = "github.com/damienmiheev/rusttv";

thread_local! {
    /// The controller, for results that arrive from other threads.
    static CONTROLLER: RefCell<Weak<RefCell<Controller>>> = const { RefCell::new(Weak::new()) };
}

/// Runs `f` on the controller, if it still exists (for events delivered to
/// the UI thread from other threads).
pub(super) fn with_controller(f: impl FnOnce(&mut Controller)) {
    if let Some(controller) = CONTROLLER.with(|slot| slot.borrow().upgrade()) {
        f(&mut controller.borrow_mut());
    }
}

/// Lets results from the history thread find the controller.
pub(super) fn register(controller: &Rc<RefCell<Controller>>) {
    CONTROLLER.with(|slot| *slot.borrow_mut() = Rc::downgrade(controller));
}

/// How often the UI looks for a result from a worker thread, only while
/// one is pending.
const POLL: Duration = Duration::from_millis(16);

/// Runs `work` on a new thread and `done` with its result on the UI thread.
/// The UI picks the result up with a short timer that runs only until it
/// arrives (no event-loop proxy needed, and it works with mocked time).
pub(super) fn in_background<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&mut Controller, T) + 'static,
) -> std::io::Result<()> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let _ = sender.send(work());
        })?;
    poll(receiver, done);
    Ok(())
}

fn poll<T: 'static>(
    receiver: std::sync::mpsc::Receiver<T>,
    done: impl FnOnce(&mut Controller, T) + 'static,
) {
    Timer::single_shot(POLL, move || match receiver.try_recv() {
        Ok(result) => {
            let controller = CONTROLLER.with(|slot| slot.borrow().upgrade());
            if let Some(controller) = controller {
                done(&mut controller.borrow_mut(), result);
            }
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => poll(receiver, done),
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
    });
}

/// `settings-status` kinds (home.slint).
mod status {
    pub const NONE: i32 = 0;
    pub const APPLIED: i32 = 1;
    pub const SAVED_FOR_COMPUTER: i32 = 2;
    pub const NOTHING_CHANGED: i32 = 3;
    pub const WRONG_CODE: i32 = 4;
    pub const LOCKED: i32 = 5;
    pub const TEST_BUILD: i32 = 6;
    pub const BUSY: i32 = 7;
    pub const ROLLBACK_FAILED: i32 = 8;
    pub const NOTHING_TO_RESTORE: i32 = 9;
    pub const FORMAT_NEWER: i32 = 10;
    pub const READING: i32 = 11;
    pub const UNREADABLE: i32 = 12;
    pub const REMOVED_PHONE: i32 = 13;
}

/// "Removed {phone}" under the title (ui/remote_view.rs).
pub(super) const REMOVED_PHONE: i32 = status::REMOVED_PHONE;
/// The hint under the title (ui/remote_view.rs).
pub(super) const NO_STATUS: i32 = status::NONE;

impl Controller {
    /// OK on the Settings entry of the top-right menu.
    pub(super) fn open_settings(&mut self) {
        self.reload_themes();
        let themes = self.theme_options();
        let active = self.active_theme_id().to_owned();
        self.settings = Some(
            // About is a section of Settings, not a tile (PANELS.md § 6).
            SettingsPage::new(Overview::default(), self.options.right_to_left)
                .with_themes(themes, active)
                .with_about(true),
        );
        self.settings_status = (status::READING, String::new());
        self.refresh_settings_data();
        if self.device.is_some() {
            // The list shows once the platform's tabs are read, so it does
            // not grow under the person's eyes.
            self.refresh_device_tabs();
        } else if let Some(page) = &mut self.settings {
            page.mark_loaded();
            // Opened from the About tile: straight to that tab.
            if let Some(tab) = self.settings_tab.take() {
                page.show_tab(tab);
            }
        }
    }

    /// A change to the device failed: says why under the Settings title.
    pub(super) fn settings_failed(&mut self, reason: String) {
        self.settings_status = (status::NOTHING_CHANGED, reason);
    }

    /// Asks the history thread for the page's data; it arrives later.
    fn refresh_settings_data(&mut self) {
        let Some(history) = History::get() else {
            self.settings_status = (status::UNREADABLE, "history is off".to_owned());
            return;
        };
        let started = in_background(
            "rusttv-settings",
            move || history.overview(),
            Controller::overview_arrived,
        );
        if let Err(error) = started {
            self.settings_status = (status::UNREADABLE, error.to_string());
        }
    }

    fn overview_arrived(&mut self, overview: Overview) {
        let Some(page) = &mut self.settings else {
            return;
        };
        match &overview.error {
            Some(error) => self.settings_status = (status::UNREADABLE, error.clone()),
            None if self.settings_status.0 == status::READING => {
                self.settings_status = (status::NONE, String::new());
            }
            None => {}
        }
        let reduced = overview.launcher.reduced_effects;
        if let Some(window) = self.window.upgrade() {
            super::apply_effects(&window, reduced);
        }
        page.refresh(overview);
        let ambient_off = page.overview().launcher.ambient_off;
        self.set_ambient_setting(ambient_off);
        self.on_effects_changed(reduced);
        // The history thread read the summary with the page's data.
        self.show_history_panel();
        self.render();
    }

    /// History's tile and Settings row (PANELS.md § 4): the history
    /// thread's last summary (a copy, no history I/O, HISTORY.md § 9) with
    /// its age formatted for the clock now. Sets History's two properties,
    /// never the tile list; until the thread has read the history (the
    /// first Settings page or change), the tile shows its plain state.
    pub(super) fn show_history_panel(&mut self) {
        // The TV's clock (Unix seconds), as RustTV Remote reads it.
        let now = i64::try_from(crate::remote::now()).unwrap_or(i64::MAX);
        let before = self.history.0;
        self.history = (History::get().and_then(History::summary), now);
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let mut shown = false;
        if let Some(tile) = panels::history_view(self.history.0.as_ref(), self.history.1).tile {
            let panel = window.global::<HistoryPanel>();
            let (status, count) = (tile.props.get("status"), tile.props.get("count"));
            shown = panel.get_status() != status || panel.get_count() != count;
            panel.set_status(status.into());
            panel.set_count(count.into());
        }
        // A banner if the computer applied waiting approvals; the corner's
        // glyph and the idle screen's line follow the summary. Only when
        // something changed: this runs on every focus change.
        if self.history.0 != before {
            self.history_summary_changed(before);
        }
        if shown || self.history.0 != before {
            self.show_faces();
        }
    }

    /// A key while Settings (or its review screen) is open.
    /// The pointer on Settings: hovering moves the focus, a click is OK.
    pub(super) fn settings_pointer(&mut self, panel: bool, index: i32, action: i32) {
        if action == 0 && self.hover_settling() {
            return;
        }
        self.pointer_moved();
        // Nothing behind the review screen, pairing or a prompt.
        if !self.pointer_reaches(false) || self.prompt.is_some() {
            return;
        }
        let (Some(page), Ok(index)) = (&mut self.settings, usize::try_from(index)) else {
            return;
        };
        if panel {
            page.point_row(index);
        } else {
            page.point_section(index);
        }
        if action == 1 {
            self.settings_input(Input::OkReleased);
        }
        self.render();
    }

    /// Pointer click or drag directly on a slider track in Settings (`0.0..=1.0`).
    pub(super) fn settings_slider(&mut self, index: i32, fraction: f32) {
        self.pointer_moved();
        if !self.pointer_reaches(false) || self.prompt.is_some() {
            return;
        }
        let (Some(page), Ok(index)) = (&mut self.settings, usize::try_from(index)) else {
            return;
        };
        if let Some(Action::Set {
            tab,
            control,
            value,
        }) = page.set_slider(index, fraction)
        {
            self.change_device(tab, control, value);
        }
        self.restart_idle();
        self.render();
    }

    pub(super) fn settings_input(&mut self, input: Input) {
        if self.pairing.is_some() {
            self.pairing_input(input);
            return;
        }
        if self.review.is_some() {
            self.review_input(input);
            return;
        }
        if input == Input::OkReleased && std::mem::take(&mut self.swallow_ok_release) {
            return;
        }
        let Some(page) = &mut self.settings else {
            return;
        };
        if matches!(input, Input::Up | Input::Down | Input::OkReleased)
            && !matches!(self.settings_status.0, status::READING | status::UNREADABLE)
        {
            self.settings_status = (status::NONE, String::new());
        }
        match page.handle(input) {
            Some(Action::Close) => {
                self.settings = None;
                self.settings_status = (status::NONE, String::new());
                self.home.close_settings();
            }
            // A setting's choice applies at once: one click, undone by
            // another (and kept in the history). Only a restore, which can
            // change many things at once, asks for Approve first.
            Some(Action::Review(draft)) => self.apply_now(draft),
            Some(Action::Restore(id)) => {
                let Some(history) = History::get() else {
                    return;
                };
                match history.restore_draft(id) {
                    Ok(draft) if draft.is_empty() => {
                        self.settings_status = (status::NOTHING_TO_RESTORE, String::new());
                    }
                    Ok(draft) => self.open_review(draft),
                    Err(error) => self.settings_status = (status::NOTHING_CHANGED, error),
                }
            }
            Some(Action::Set {
                tab,
                control,
                value,
            }) => self.change_device(tab, control, value),
            Some(Action::AskText {
                tab,
                control,
                title,
                secret,
            }) => self.ask_text(tab, control, title, secret),
            Some(Action::AskCorners {
                tab,
                control,
                title,
                points,
                size,
            }) => {
                self.corners = Some(CornerEdit::new(tab, control, title, points, size));
                self.corners_status.clear();
            }
            Some(Action::Update) => self.update_action(),
            Some(Action::Notices) => {
                let effect = self.home.open_about();
                self.apply(effect);
            }
            Some(Action::Remote) => {
                let effect = self.home.open_remote();
                self.apply(effect);
            }
            Some(Action::SetTheme(id)) => self.select_theme(&id),
            None => {}
        }
    }

    fn open_review(&mut self, draft: Draft) {
        let Some(page) = &self.settings else {
            return;
        };
        let overview = page.overview();
        if overview.test_build {
            self.settings_status = (status::TEST_BUILD, String::new());
            return;
        }
        if overview.locked_ms > 0 {
            self.settings_status = (status::LOCKED, self.duration_text(overview.locked_ms));
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let lines = self.review_lines_for(&window, &draft, overview);
        let count = lines.len();
        self.review_lines.set_vec(lines);
        // Package changes go on to the computer, which carries them out
        // because a person approved them here: only the code shown on a
        // FLAG_SECURE screen proves that (SECURITY.md § Approval on the
        // TV), so they still ask for it. Otherwise Approve confirms.
        let has_packages = draft
            .changes
            .iter()
            .any(|change| matches!(change, ApprovedChange::Package { .. }));
        let code = has_packages.then(|| self.platform.random_code().map(Arrow::from_random));
        self.review_code.set_vec(
            code.iter()
                .flatten()
                .map(|arrow| arrow_value(*arrow))
                .collect::<Vec<_>>(),
        );
        // Secure before the code can ever be drawn (it appears after Approve).
        self.platform.set_secure(code.is_some());
        self.review = Some(Review::new(draft, count, code, (self.clock)()));
        self.settings_status = (status::NONE, String::new());
    }

    /// Opens the review for one package change, as a restore with one
    /// would: the screen that still asks for the code.
    #[cfg(test)]
    pub(super) fn review_package_change(&mut self) {
        self.open_review(Draft {
            changes: vec![ApprovedChange::Package {
                name: "com.example.app".into(),
                old: Some(rusttv_history::PackageState::Enabled),
                new: rusttv_history::PackageState::Disabled,
            }],
            launcher: None,
        });
        self.render();
    }

    /// Applies a setting's new choice without a review.
    fn apply_now(&mut self, draft: Draft) {
        let Some(page) = &self.settings else {
            return;
        };
        if page.overview().test_build {
            self.settings_status = (status::TEST_BUILD, String::new());
            return;
        }
        self.start_apply(draft);
    }

    /// Hands `draft` to the history thread; [`Self::applied`] reports.
    fn start_apply(&mut self, draft: Draft) {
        let Some(history) = History::get() else {
            return;
        };
        self.settings_status = (status::BUSY, String::new());
        let started = in_background(
            "rusttv-apply",
            move || history.apply(draft),
            Controller::applied,
        );
        if let Err(error) = started {
            self.settings_status = (status::NOTHING_CHANGED, error.to_string());
        }
    }

    fn review_input(&mut self, input: Input) {
        let now = (self.clock)();
        let Some(review) = &mut self.review else {
            return;
        };
        let outcome = review.handle(input, now);
        match review.hold_ends() {
            Some(end) => {
                let me = self.me.clone();
                self.hold_timer
                    .start(TimerMode::SingleShot, end.saturating_sub(now), move || {
                        if let Some(controller) = me.upgrade() {
                            controller.borrow_mut().input(Input::Tick);
                        }
                    });
            }
            None => self.hold_timer.stop(),
        }
        match outcome {
            None => {}
            Some(Outcome::Cancelled) => self.close_review(),
            Some(Outcome::WrongCode) => {
                self.close_review();
                let locked = History::get().map_or(0, History::wrong_code);
                self.settings_status = if locked > 0 {
                    (status::LOCKED, self.duration_text(locked))
                } else {
                    (status::WRONG_CODE, String::new())
                };
                self.refresh_settings_data();
            }
            Some(Outcome::Confirmed) => {
                let draft = review.draft().clone();
                self.close_review();
                self.swallow_ok_release = true;
                // Clears a lockout's count of wrong codes.
                if let Some(history) = History::get() {
                    history.correct_code();
                }
                self.start_apply(draft);
            }
        }
    }

    fn applied(&mut self, result: Result<ApplyOutcome, Refused>) {
        self.settings_status = match result {
            Ok(ApplyOutcome::Applied { pending }) if pending.is_empty() => {
                (status::APPLIED, String::new())
            }
            Ok(ApplyOutcome::Applied { .. }) => (status::SAVED_FOR_COMPUTER, String::new()),
            Ok(ApplyOutcome::RolledBack { reason }) => (status::NOTHING_CHANGED, reason),
            Ok(ApplyOutcome::RollbackFailed { reason, left }) => {
                let names: Vec<String> = left
                    .iter()
                    .map(|(key, value)| format!("{key} = {}", value.as_deref().unwrap_or("-")))
                    .collect();
                (
                    status::ROLLBACK_FAILED,
                    format!("{reason} ({})", names.join(", ")),
                )
            }
            Err(refused) => match refused.code {
                "TEST_BUILD" => (status::TEST_BUILD, String::new()),
                "TV_BUSY" => (status::BUSY, String::new()),
                "HISTORY_FORMAT_NEWER" => (status::FORMAT_NEWER, String::new()),
                _ => (status::NOTHING_CHANGED, refused.message),
            },
        };
        if History::get().is_some_and(History::take_launcher_changed) {
            self.reload_launcher_state();
        }
        // The thread read the summary before it answered.
        self.show_history_panel();
        self.refresh_settings_data();
        self.render();
    }

    fn close_review(&mut self) {
        if self.review.take().is_some() {
            self.hold_timer.stop();
            self.platform.set_secure(false);
        }
    }

    /// The launcher left the screen: drafts and reviews are dropped.
    pub(super) fn close_settings_view(&mut self) {
        self.close_review();
        self.close_pairing();
        self.settings = None;
        self.remote_page = None;
        self.settings_status = (status::NONE, String::new());
    }

    /// Packs the history a few seconds after a pause, unless the launcher
    /// is back by then (HISTORY.md § 3).
    pub(super) fn schedule_pack(&mut self) {
        if History::get().is_none() {
            return;
        }
        self.pack_timer
            .start(TimerMode::SingleShot, PACK_AFTER, || {
                if let Some(history) = History::get() {
                    history.pack();
                }
            });
    }

    /// Reloads the tile order, folders and hidden apps after the history rewrote them.
    pub(super) fn reload_launcher_state(&mut self) {
        let Some(path) = &self.options.order_file else {
            return;
        };
        let loaded = order_file::load(path);
        let ambient_off = path
            .parent()
            .is_some_and(|dir| dir.join(order_file::AMBIENT_OFF).exists());
        self.set_ambient_setting(ambient_off);
        self.home
            .replace_order(loaded.order, loaded.folders, loaded.hidden);
        // A restore may have removed phones.
        if let Some(link) = &self.remote {
            link.drop_removed_phones();
        }
        self.phones_changed();
        self.shown.clear();
        self.render();
    }

    fn duration_text(&self, ms: u64) -> String {
        let Some(window) = self.window.upgrade() else {
            return String::new();
        };
        duration_text(&window, ms)
    }

    /// The review screen's lines: what the TV changes now, then what the
    /// computer applies (HISTORY.md § 8.5).
    fn review_lines_for(
        &self,
        window: &HomeWindow,
        draft: &Draft,
        overview: &Overview,
    ) -> Vec<ReviewLine> {
        let strings = window.global::<Strings>();
        let mut tv = Vec::new();
        let mut computer = Vec::new();
        for change in &draft.changes {
            let line = match change {
                ApprovedChange::Setting { key, old, new } => change_line(
                    window,
                    &Change::Setting {
                        key: key.clone(),
                        old: old.clone(),
                        new: new.clone(),
                    },
                    |tile| self.tile_label(tile),
                ),
                ApprovedChange::Package { name, old, new } => change_line(
                    window,
                    &Change::Package {
                        name: name.clone(),
                        old: *old,
                        new: Some(*new),
                    },
                    |tile| self.tile_label(tile),
                ),
            };
            let on_tv =
                matches!(change, ApprovedChange::Setting { .. }) && overview.can_write_settings;
            if on_tv { &mut tv } else { &mut computer }.push(line);
        }
        if let Some(target) = &draft.launcher {
            let mut before = State::new();
            before.launcher = overview.launcher.clone();
            let mut after = State::new();
            after.launcher = target.clone();
            for change in diff(&before, &after) {
                tv.push(change_line(window, &change, |tile| self.tile_label(tile)));
            }
        }
        let mut lines = Vec::new();
        for (group, texts) in [(0, tv), (1, computer)] {
            if texts.is_empty() {
                continue;
            }
            lines.push(ReviewLine {
                text: strings.invoke_review_group(group),
                header: true,
            });
            lines.extend(texts.into_iter().map(|text| ReviewLine {
                text,
                header: false,
            }));
        }
        lines
    }

    /// An app's label with its package id, for the review screen and the
    /// history (labels come from apps, so bidi controls and line breaks go).
    pub(super) fn tile_label(&self, tile: &str) -> String {
        // A built-in tile hidden or put in a folder (PANELS.md § 6).
        if let Some(window) = self.window.upgrade() {
            let name = window.global::<Strings>().invoke_builtin_name(tile.into());
            if !name.is_empty() {
                return name.into();
            }
        }
        let package = tile.split('/').next().unwrap_or(tile);
        match self.apps.get(tile) {
            Some(app) => {
                let label: String = app
                    .label
                    .chars()
                    .filter(|c| !c.is_control() && !is_bidi_control(*c))
                    .collect();
                format!("{label} ({package})")
            }
            None => package.to_owned(),
        }
    }

    /// Draws the Settings page and the review screen.
    pub(super) fn render_settings(&mut self, window: &HomeWindow) {
        let strings = window.global::<Strings>();
        let detail = match self.settings_status.0 {
            status::SAVED_FOR_COMPUTER => strings
                .invoke_run_apply_pending(
                    duration_text(window, rusttv_history::tv::PENDING_VALID_MS).into(),
                )
                .to_string(),
            _ => self.settings_status.1.clone(),
        };
        window.set_settings_status(
            strings.invoke_settings_status(self.settings_status.0, detail.into()),
        );

        if let Some(review) = &self.review {
            let (phase, row, entered) = match review.phase() {
                Phase::List { row } => (0, row, 0),
                Phase::Code { entered } => (1, self.review_lines.row_count(), entered),
                Phase::Hold { .. } => (2, self.review_lines.row_count(), 4),
            };
            window.set_review_phase(phase);
            window.set_review_row(to_i32(row));
            window.set_review_first_line(to_i32(row.saturating_sub(REVIEW_ROWS - 1)));
            window.set_review_entered(to_i32(entered));
            window.set_review_holding(matches!(review.phase(), Phase::Hold { since: Some(_) }));
        }

        let Some(page) = &self.settings else {
            return;
        };
        // Until the platform's tabs are read the page stays empty (a
        // moment), so the section list doesn't grow while it is shown.
        window.set_settings_loading(!page.is_loaded());
        if !page.is_loaded() {
            if self.settings_sections.row_count() > 0 {
                self.settings_sections.set_vec(Vec::new());
            }
            if self.settings_rows.row_count() > 0 {
                self.settings_rows.set_vec(Vec::new());
            }
            window.set_settings_panel_title(SharedString::new());
            window.set_settings_note(SharedString::new());
            window.set_settings_row(-1);
            return;
        }
        let sections: Vec<SettingsRow> = page
            .sections()
            .iter()
            .map(|section| match section {
                Section::Tab(index) => row(
                    page.tabs()
                        .get(*index)
                        .map(|tab| tab.title.as_str().into())
                        .unwrap_or_default(),
                    "",
                ),
                // History's row face (templates/history_row.json): the last
                // change's age, or the accent dot while an approval waits.
                Section::History => self.history_row(window),
                _ => row(strings.invoke_section_name(section_value(*section)), ""),
            })
            .collect();
        if !self.settings_sections.iter().eq(sections.iter().cloned()) {
            self.settings_sections.set_vec(sections);
        }
        window.set_settings_section(to_i32(page.section_index()));
        let overview = page.overview();
        let mut note = Vec::new();
        let (title, mut rows, focused): (SharedString, Vec<SettingsRow>, Option<usize>) =
            if let Some(entry) = page.detail() {
                let mut rows: Vec<SettingsRow> = entry
                    .changes
                    .iter()
                    .map(|change| {
                        row(
                            change_line(window, change, |tile| self.tile_label(tile)),
                            "",
                        )
                    })
                    .collect();
                if rows.is_empty() {
                    let line = if entry.first {
                        strings.invoke_history_started()
                    } else {
                        strings.invoke_change_line(8, "".into(), "".into(), "".into())
                    };
                    rows.push(row(line, ""));
                }
                let focused = if page.can_restore() {
                    rows.push(row(strings.invoke_restore_this(), ""));
                    Some(rows.len() - 1)
                } else {
                    Some(rows.len())
                };
                (self.when_and_who(window, entry).into(), rows, focused)
            } else {
                let section = page.section();
                let rows = match section {
                    Section::General => vec![
                        SettingsRow {
                            title: strings.invoke_effects_choice(true),
                            detail: strings
                                .invoke_effects_detail(overview.launcher.reduced_effects),
                            toggle: true,
                            toggle_on: overview.launcher.reduced_effects,
                            ..SettingsRow::default()
                        },
                        SettingsRow {
                            title: strings.invoke_section_name(6),
                            detail: strings.invoke_ambient_detail(!overview.launcher.ambient_off),
                            toggle: true,
                            toggle_on: !overview.launcher.ambient_off,
                            ..SettingsRow::default()
                        },
                        SettingsRow {
                            title: strings.invoke_update_check_title(),
                            detail: "".into(),
                            toggle: true,
                            toggle_on: overview.launcher.update_check,
                            ..SettingsRow::default()
                        },
                    ],
                    Section::Theme => page
                        .themes()
                        .iter()
                        .map(|theme| SettingsRow {
                            title: theme.name.as_str().into(),
                            detail: theme.detail.as_str().into(),
                            current: page.active_theme() == theme.id,
                            dim: false,
                            ..SettingsRow::default()
                        })
                        .collect(),
                    Section::Updates => [true, false]
                        .into_iter()
                        .map(|on| SettingsRow {
                            title: strings.invoke_on_off(on),
                            detail: "".into(),
                            current: overview.launcher.update_check == on,
                            dim: false,
                            ..SettingsRow::default()
                        })
                        .collect(),
                    Section::History => {
                        if overview.entries.is_empty()
                            && overview.error.is_none()
                            && self.settings_status.0 != status::READING
                        {
                            note.push(strings.invoke_history_empty().to_string());
                        }
                        overview
                            .entries
                            .iter()
                            .map(|entry| {
                                let title = if entry.first {
                                    strings.invoke_history_started().to_string()
                                } else {
                                    summary_line(window, &entry.changes, |tile| {
                                        self.tile_label(tile)
                                    })
                                };
                                row(title.into(), &self.when_and_who(window, entry))
                            })
                            .collect()
                    }
                    Section::Tab(index) => page
                        .tabs()
                        .get(index)
                        .map(|tab| {
                            tab.controls
                                .iter()
                                .map(|control| super::device_view::control_row(window, control))
                                .collect()
                        })
                        .unwrap_or_default(),
                    Section::About => page
                        .about_rows()
                        .into_iter()
                        .map(|about| self.about_row(window, page, about))
                        .collect(),
                    Section::Remote => vec![row(
                        strings.invoke_pair_phone(),
                        &strings.invoke_pair_phone_detail(),
                    )],
                    Section::Waiting => overview
                        .pending
                        .iter()
                        .map(|approval| {
                            let changes: Vec<Change> =
                                approval.change.iter().map(as_change).collect();
                            let title =
                                summary_line(window, &changes, |tile| self.tile_label(tile));
                            let left =
                                duration_text(window, approval.seconds_left.saturating_mul(1000));
                            row(title.into(), &strings.invoke_run_apply_pending(left.into()))
                        })
                        .collect(),
                };
                let title = if section == Section::Updates {
                    strings.invoke_update_check_title()
                } else if let Section::Tab(index) = section {
                    page.tabs()
                        .get(index)
                        .map(|tab| tab.title.as_str().into())
                        .unwrap_or_default()
                } else {
                    strings.invoke_section_name(section_value(section))
                };
                (title, rows, page.panel_row())
            };
        let code = match page.section() {
            Section::Tab(index) if page.detail().is_none() => page
                .tabs()
                .get(index)
                .and_then(|tab| {
                    tab.controls
                        .iter()
                        .find(|control| control.kind == ControlKind::Code)
                })
                .map(|control| control.detail.clone()),
            _ => None,
        };
        let len = rows.len();
        for i in 0..len {
            if rows[i].indented {
                rows[i].indented_first = i == 0 || !rows[i - 1].indented;
                rows[i].indented_last = i + 1 == len || !rows[i + 1].indented;
            }
        }
        let rows_tall = rows
            .iter()
            .any(|r| !r.detail.is_empty() || r.slider || r.tall);
        let note_text = note.join("\n");
        let panel_rows = visible_panel_rows(rows_tall, !note_text.is_empty());
        window.set_settings_rows_tall(rows_tall);
        window.set_settings_panel_title(title);
        window.set_settings_note(note_text.into());
        let first = focused.map_or(0, |row| row.saturating_sub(panel_rows - 1));
        window.set_settings_first_row(to_i32(first));
        window.set_settings_row(focused.map_or(-1, to_i32));
        if !self.settings_rows.iter().eq(rows.iter().cloned()) {
            self.settings_rows.set_vec(rows);
        }
        self.show_settings_code(window, code.as_deref().unwrap_or_default());
    }

    /// Shows `link` as a QR code beside the rows (empty: none), and reads
    /// the platform's tabs again every [`CODE_EVERY`] while it is shown.
    fn show_settings_code(&mut self, window: &HomeWindow, link: &str) {
        if link == self.settings_code {
            return;
        }
        link.clone_into(&mut self.settings_code);
        let image = if link.is_empty() {
            None
        } else {
            crate::remote::qr_pixels(link, CODE_SCALE).map(|(side, pixels)| {
                Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &pixels, side, side,
                ))
            })
        };
        window.set_settings_code(image.unwrap_or_default());
        if link.is_empty() {
            self.code_timer.stop();
            return;
        }
        let me = self.me.clone();
        self.code_timer
            .start(TimerMode::Repeated, CODE_EVERY, move || {
                let Some(controller) = me.upgrade() else {
                    return;
                };
                let Ok(mut controller) = controller.try_borrow_mut() else {
                    return;
                };
                if controller.settings.is_none() {
                    controller.settings_code.clear();
                    controller.code_timer.stop();
                } else {
                    controller.refresh_device_tabs();
                }
            });
    }

    /// A row of the About tab: RustTV (About's row face, PANELS.md § 4),
    /// the updater, the source, the host's facts.
    fn about_row(&self, window: &HomeWindow, page: &SettingsPage, about: AboutRow) -> SettingsRow {
        let strings = window.global::<Strings>();
        match about {
            AboutRow::RustTv => self.about_list_row(window),
            AboutRow::Update => SettingsRow {
                title: strings.invoke_section_name(section_value(Section::Updates)),
                detail: super::update_line(window, &self.update),
                current: self.update.is_available(),
                ..SettingsRow::default()
            },
            AboutRow::Source => row(strings.invoke_source_code(), SOURCE),
            AboutRow::Host(index) => {
                let (label, value) = page.host().get(index).cloned().unwrap_or_default();
                row(label.into(), &value)
            }
        }
    }

    /// About's row face (PANELS.md § 4): Settings' RustTV row and its row
    /// in the RustTV quick panel, from the same view as its tile.
    pub(super) fn about_list_row(&self, window: &HomeWindow) -> SettingsRow {
        let face = window.global::<AboutListRow>();
        let Some(view) = panels::about_view(env!("CARGO_PKG_VERSION"), &self.update).row else {
            return SettingsRow::default();
        };
        let version: SharedString = view.props.get("version").into();
        let status: SharedString = view.props.get("status").into();
        SettingsRow {
            title: face.invoke_title(version.clone(), status.clone()),
            detail: face.invoke_detail(version.clone(), status.clone()),
            current: face.invoke_attention(version, status),
            ..SettingsRow::default()
        }
    }

    /// History's row face (PANELS.md § 4): its entry in Settings' list and
    /// its row in the RustTV quick panel, from the same view as its tile.
    pub(super) fn history_row(&self, window: &HomeWindow) -> SettingsRow {
        let face = window.global::<HistoryListRow>();
        let Some(view) = panels::history_view(self.history.0.as_ref(), self.history.1).row else {
            return SettingsRow::default();
        };
        let status: SharedString = view.props.get("status").into();
        let count: SharedString = view.props.get("count").into();
        SettingsRow {
            title: face.invoke_title(status.clone(), count.clone()),
            detail: face.invoke_detail(status.clone(), count.clone()),
            current: face.invoke_attention(status, count),
            // The age arrives with the history's first answer: room for
            // it from the start, so the sections under it stay put.
            tall: true,
            ..SettingsRow::default()
        }
    }

    fn when_and_who(&self, window: &HomeWindow, entry: &EntryView) -> String {
        let strings = window.global::<Strings>();
        let author = match (entry.imported, entry.author) {
            (true, _) | (false, Author::Import) => 3,
            (false, Author::Tv) => 0,
            (false, Author::Mac) => 1,
            (false, Author::Drift) => 2,
        };
        let when = if entry.time_unix < CLOCK_SET_AFTER {
            strings.invoke_time_unknown().to_string()
        } else {
            format_time(entry.time_unix + i64::from(self.platform.utc_offset_secs()))
        };
        format!("{when} · {}", strings.invoke_who(author))
    }
}

fn row(title: SharedString, detail: &str) -> SettingsRow {
    SettingsRow {
        title,
        detail: detail.into(),
        current: false,
        dim: false,
        ..SettingsRow::default()
    }
}

fn to_i32(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn arrow_value(arrow: Arrow) -> i32 {
    match arrow {
        Arrow::Up => 0,
        Arrow::Down => 1,
        Arrow::Left => 2,
        Arrow::Right => 3,
    }
}

fn section_value(section: Section) -> i32 {
    match section {
        Section::General => 9,
        Section::Updates => 1,
        Section::History => 2,
        Section::Waiting => 3,
        Section::Remote => 7,
        Section::Theme => 8,
        // Tabs are named by the platform.
        Section::About | Section::Tab(_) => 5,
    }
}

fn as_change(change: &ApprovedChange) -> Change {
    match change {
        ApprovedChange::Setting { key, old, new } => Change::Setting {
            key: key.clone(),
            old: old.clone(),
            new: new.clone(),
        },
        ApprovedChange::Package { name, old, new } => Change::Package {
            name: name.clone(),
            old: *old,
            new: Some(*new),
        },
    }
}

/// Unicode bidi controls (embeddings, overrides, isolates, marks).
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// One change in words, in the window's language.
fn change_line(
    window: &HomeWindow,
    change: &Change,
    label: impl Fn(&str) -> String,
) -> SharedString {
    let strings = window.global::<Strings>();
    let value = |value: &Option<String>| -> SharedString {
        value
            .as_deref()
            .map_or_else(|| strings.invoke_unset_value(), SharedString::from)
    };
    let package = |state: &Option<PackageState>| -> SharedString {
        strings.invoke_package_state(match state {
            Some(PackageState::Enabled) => 0,
            Some(PackageState::Disabled) => 1,
            None => 2,
        })
    };
    let (kind, name, old, new): (i32, SharedString, SharedString, SharedString) = match change {
        Change::Reordered { .. } => (0, "".into(), "".into(), "".into()),
        Change::Hidden { tile, hidden } => (
            if *hidden { 1 } else { 2 },
            label(tile).into(),
            "".into(),
            "".into(),
        ),
        Change::UpdateCheck { on } => (3, "".into(), "".into(), strings.invoke_on_off(*on)),
        Change::Effects { reduced } => (
            18,
            "".into(),
            "".into(),
            strings.invoke_effects_choice(*reduced),
        ),
        Change::Ambient { on } => (19, "".into(), "".into(), strings.invoke_on_off(*on)),
        Change::Setting { key, old, new } => {
            let index = SETTING_KEYS
                .iter()
                .position(|known| known == key)
                .unwrap_or(0);
            (
                4,
                strings.invoke_setting_name(to_i32(index)),
                value(old),
                value(new),
            )
        }
        Change::Package { name, old, new } => (5, name.as_str().into(), package(old), package(new)),
        Change::Added { tile } => (9, label(tile).into(), "".into(), "".into()),
        Change::FolderAdded { name, .. } => (11, name.as_str().into(), "".into(), "".into()),
        Change::FolderRemoved { name, .. } => (12, name.as_str().into(), "".into(), "".into()),
        Change::FolderRenamed { old, new, .. } => {
            (13, "".into(), old.as_str().into(), new.as_str().into())
        }
        Change::InFolder {
            tile, name, inside, ..
        } => (
            if *inside { 14 } else { 15 },
            label(tile).into(),
            name.as_str().into(),
            "".into(),
        ),
        Change::Removed { tile } => (10, label(tile).into(), "".into(), "".into()),
        Change::PhonePaired { name, .. } => (16, name.as_str().into(), "".into(), "".into()),
        Change::PhoneRemoved { name, .. } => (17, name.as_str().into(), "".into(), "".into()),
        Change::Firmware { .. } => (6, "".into(), "".into(), "".into()),
        Change::Takeover { active } => (7, "".into(), "".into(), strings.invoke_on_off(*active)),
        _ => (8, "".into(), "".into(), "".into()),
    };
    strings.invoke_change_line(kind, name, old, new)
}

/// The first change, and how many more.
fn summary_line(window: &HomeWindow, changes: &[Change], label: impl Fn(&str) -> String) -> String {
    let strings = window.global::<Strings>();
    let Some(first) = changes.first() else {
        return strings
            .invoke_change_line(8, "".into(), "".into(), "".into())
            .to_string();
    };
    let line = change_line(window, first, label);
    match changes.len() {
        1 => line.to_string(),
        n => strings.invoke_and_more(line, to_i32(n - 1)).to_string(),
    }
}

/// "1 h 20 min" or "40 min", minutes rounded up.
fn duration_text(window: &HomeWindow, ms: u64) -> String {
    let minutes = ms.div_ceil(60_000);
    let strings = window.global::<Strings>();
    strings
        .invoke_duration(
            i32::try_from(minutes / 60).unwrap_or(i32::MAX),
            i32::try_from(minutes % 60).unwrap_or(0),
        )
        .to_string()
}

/// `YYYY-MM-DD HH:MM` for a local Unix time (days-from-civil, Howard Hinnant).
fn format_time(local_unix: i64) -> String {
    let days = local_unix.div_euclid(86_400);
    let seconds = local_unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        seconds / 3600,
        seconds % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_formatted_as_local_dates() {
        assert_eq!(format_time(0), "1970-01-01 00:00");
        assert_eq!(format_time(1_792_842_708), "2026-10-24 11:51");
        assert_eq!(format_time(951_782_400), "2000-02-29 00:00");
    }

    #[test]
    fn bidi_controls_are_recognised() {
        assert!(is_bidi_control('\u{202E}'));
        assert!(is_bidi_control('\u{2067}'));
        assert!(!is_bidi_control('a'));
    }

    #[test]
    fn visible_panel_rows_fit_without_bottom_overflow() {
        for tall in [false, true] {
            for has_note in [false, true] {
                let pitch = if tall { 104 } else { 72 };
                let top = if has_note { 200 } else { 96 };
                let available = 760 - top - 24;
                let visible = visible_panel_rows(tall, has_note);
                assert!(
                    visible * pitch <= available,
                    "overflow for tall={tall}, has_note={has_note}: {} > {available}",
                    visible * pitch
                );
                assert!(
                    (visible + 1) * pitch > available,
                    "underutilized space for tall={tall}, has_note={has_note}"
                );
                // Reaching a row past the page scrolls so it stays within [first, first + visible).
                let focused = visible + 2;
                let first = focused.saturating_sub(visible - 1);
                assert!(focused >= first && focused < first + visible);
            }
        }
    }
}
