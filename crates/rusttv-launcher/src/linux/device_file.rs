//! Device files: controls a particular device adds to Settings (and to the
//! side menu over apps), described in `/etc/rusttv/device.d/*.toml` by the
//! device's image instead of in the launcher. A projector adds its lens
//! focus this way:
//!
//! ```toml
//! [[tab]]
//! id = "projector"
//! title = "Projector"
//! titles = { de = "Projektor" }
//!
//! [[tab.control]]
//! id = "focus"
//! label = "Focus"
//! labels = { de = "Fokus" }
//! # Left and Right step it; nothing to show but the picture itself.
//! kind = "nudge"
//! # While it moves, a test pattern shows over everything.
//! pattern = true
//! # Also a row of the side menu over apps (holding Home).
//! side_menu = true
//! # The remote's keys for it (evdev codes, Left then Right; here
//! # KEY_PROG3/KEY_PROG4): the side menu takes them itself while it is open
//! # (it has the keyboard then, so the compositor's bindings don't run).
//! keys = [202, 203]
//! # Run as the launcher's user, without a shell.
//! left = ["hy320f-focus", "down"]
//! right = ["hy320f-focus", "up"]
//!
//! [[tab.control]]
//! id = "keystone"
//! label = "Keystone"
//! labels = { de = "Trapezkorrektur" }
//! # Four corners: OK opens a full-screen view to move them.
//! kind = "corners"
//! # The screen, in the pixels the commands count in.
//! size = [1920, 1080]
//! # Prints the corners, 8 numbers: x y of top left, top right, bottom
//! # left, bottom right.
//! get = ["hy320f-keystone", "get"]
//! # Gets the 8 numbers added; fails (with a reason on stderr) for
//! # corners it can't use.
//! set = ["hy320f-keystone", "set"]
//! ```
//!
//! A device with a video input (HDMI) names it, and the launcher puts it
//! in the top-right menu over Home and switches to it by itself when a
//! source starts sending a picture:
//!
//! ```toml
//! [[input]]
//! id = "hdmi"
//! label = "HDMI"
//! # The desktop entry that shows the input (it needs no tile on Home;
//! # `NoDisplay=true` is fine).
//! app = "hy320f-hdmi.desktop"
//! # Runs while the launcher does: prints a line whenever the input
//! # changes, "signal ..." while a source sends a picture, "absent" while
//! # the input is unknown (its service not running), anything else while
//! # no picture arrives. A "signal" after a line without one opens the
//! # input; after "absent" (or at start) it doesn't.
//! watch = ["hy320f-hdmi", "watch"]
//! ```
//!
//! The files are root-owned: they name commands. Files are read in name
//! order; a tab id already taken by an earlier file is skipped, and only
//! the first input counts.

use std::collections::HashMap;
use std::path::Path;

use crate::device::{Control, ControlKind, Tab, Value};

/// Where device files are.
pub const DIR: &str = "/etc/rusttv/device.d";

/// One device file.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    tab: Vec<FileTab>,
    #[serde(default)]
    input: Vec<FileInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FileInput {
    id: String,
    label: String,
    #[serde(default)]
    labels: HashMap<String, String>,
    app: String,
    #[serde(default)]
    watch: Vec<String>,
}

/// A video input of the device (HDMI), shown by its own app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub id: String,
    /// In the UI's language.
    pub label: String,
    /// The desktop file ID of the app that shows it.
    pub app: String,
    /// The command that reports its signal (empty: never switched to by
    /// itself).
    pub watch: Vec<String>,
}

/// Whether a line of an input's `watch` command says a picture arrives.
pub fn has_signal(line: &str) -> bool {
    line.split_whitespace().next() == Some("signal")
}

/// Whether a line of an input's `watch` command says the input is unknown
/// ("absent": its driver or service isn't there, e.g. still starting).
pub fn is_absent(line: &str) -> bool {
    line.trim() == "absent"
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FileTab {
    id: String,
    title: String,
    /// `title` in other languages, by language code (`de`, `pt_BR`).
    #[serde(default)]
    titles: HashMap<String, String>,
    #[serde(default)]
    control: Vec<FileControl>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FileControl {
    id: String,
    label: String,
    #[serde(default)]
    labels: HashMap<String, String>,
    kind: Kind,
    #[serde(default)]
    pattern: bool,
    #[serde(default)]
    side_menu: bool,
    #[serde(default)]
    keys: Option<[u32; 2]>,
    /// A nudge's commands.
    #[serde(default)]
    left: Vec<String>,
    #[serde(default)]
    right: Vec<String>,
    /// A corners control's screen and commands.
    #[serde(default)]
    size: Option<[i32; 2]>,
    #[serde(default)]
    get: Vec<String>,
    #[serde(default)]
    set: Vec<String>,
    /// A choice control's options.
    #[serde(default)]
    options: Vec<String>,
    /// A slider control's range and step.
    #[serde(default)]
    min: Option<i32>,
    #[serde(default)]
    max: Option<i32>,
    #[serde(default)]
    step: Option<i32>,
}

/// What a device file's control is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    /// [`ControlKind::Nudge`].
    Nudge,
    /// [`ControlKind::Slider`].
    Slider,
    /// [`ControlKind::Corners`].
    Corners,
    /// [`ControlKind::Toggle`].
    Toggle,
    /// [`ControlKind::Choice`].
    Choice,
}

/// A corners control's points as its `get` command prints them: 8
/// numbers; `None` otherwise.
pub fn parse_corners(text: &str) -> Option<[i32; 8]> {
    let numbers: Vec<i32> = text
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    numbers.try_into().ok()
}

/// A control the side menu over apps shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideRow {
    /// Its tab's id and its own, for [`DeviceControls::command`].
    pub tab: String,
    pub id: String,
    /// In the UI's language.
    pub label: String,
    /// Shows the test pattern while it is the focused row.
    pub pattern: bool,
    /// The keys that step it left and right (evdev codes).
    pub keys: Option<[u32; 2]>,
    /// Optional slider state `(value, min, max, step)`.
    pub slider: Option<(i32, i32, i32, i32)>,
}

/// The controls of every device file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceControls {
    tabs: Vec<FileTab>,
    inputs: Vec<FileInput>,
    /// The UI's language (`LANG` style, e.g. `de_DE.UTF-8`).
    language: Option<String>,
}

impl DeviceControls {
    /// Reads the `*.toml` files in `dir`; a file that doesn't parse is
    /// skipped with a warning.
    pub fn load(dir: &Path, language: Option<String>) -> Self {
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
                    .collect()
            })
            .unwrap_or_default();
        paths.sort();
        let mut controls = Self {
            tabs: Vec::new(),
            inputs: Vec::new(),
            language,
        };
        for path in paths {
            let parsed = std::fs::read_to_string(&path)
                .map_err(|error| error.to_string())
                .and_then(|text| parse_tolerant(&text));
            match parsed {
                Ok((file, warnings)) => {
                    for warning in warnings {
                        log::warn!("{}: {warning}", path.display());
                    }
                    controls.add(file);
                }
                Err(error) => log::warn!("{}: {error}", path.display()),
            }
        }
        controls
    }

    fn add(&mut self, file: File) {
        for input in file.input {
            if self.inputs.iter().any(|known| known.id == input.id) {
                log::warn!("input {} is described twice; the first counts", input.id);
                continue;
            }
            self.inputs.push(input);
        }
        for tab in file.tab {
            if self.tabs.iter().any(|known| known.id == tab.id) {
                log::warn!("device tab {} is described twice; the first counts", tab.id);
                continue;
            }
            self.tabs.push(tab);
        }
    }

    /// All video inputs described by device files, in file order.
    pub fn inputs(&self) -> Vec<Input> {
        self.inputs
            .iter()
            .map(|input| Input {
                id: input.id.clone(),
                label: self.pick(&input.label, &input.labels),
                app: input.app.clone(),
                watch: input.watch.clone(),
            })
            .collect()
    }

    /// The device's primary (first) video input, if a device file names one.
    pub fn input(&self) -> Option<Input> {
        self.inputs().into_iter().next()
    }

    /// The Settings tabs, in the UI's language. `read` runs a corners
    /// control's `get` command and returns what it printed; without an
    /// answer it shows the full screen.
    pub fn tabs(&self, read: impl Fn(&[String]) -> Option<String>) -> Vec<Tab> {
        self.tabs
            .iter()
            .map(|tab| Tab {
                id: tab.id.clone(),
                title: self.pick(&tab.title, &tab.titles),
                controls: tab
                    .control
                    .iter()
                    .map(|control| Control {
                        id: control.id.clone(),
                        label: self.pick(&control.label, &control.labels),
                        detail: String::new(),
                        kind: match (control.kind, control.size) {
                            (Kind::Corners, Some(size)) => {
                                let [w, h] = size;
                                let points = read(&control.get)
                                    .and_then(|text| parse_corners(&text))
                                    .unwrap_or([0, 0, w - 1, 0, 0, h - 1, w - 1, h - 1]);
                                ControlKind::Corners { points, size }
                            }
                            (Kind::Toggle, _) => {
                                let on = read(&control.get).is_some_and(|text| {
                                    let trimmed = text.trim();
                                    trimmed == "1"
                                        || trimmed.eq_ignore_ascii_case("true")
                                        || trimmed.eq_ignore_ascii_case("on")
                                });
                                ControlKind::Toggle { on }
                            }
                            (Kind::Choice, _) => {
                                let selected = read(&control.get)
                                    .and_then(|text| text.trim().parse::<usize>().ok())
                                    .filter(|&index| index < control.options.len())
                                    .unwrap_or(0);
                                ControlKind::Choice {
                                    options: control.options.clone(),
                                    selected,
                                }
                            }
                            (Kind::Slider, _) => {
                                let min = control.min.unwrap_or(0);
                                let max = control.max.unwrap_or(100);
                                let step = control.step.unwrap_or(5);
                                let value = read(&control.get)
                                    .and_then(|text| text.trim().parse::<i32>().ok())
                                    .unwrap_or(max)
                                    .clamp(min, max);
                                ControlKind::Slider {
                                    value,
                                    min,
                                    max,
                                    step,
                                }
                            }
                            (Kind::Nudge | Kind::Corners, _) => ControlKind::Nudge,
                        },
                        expandable: None,
                        indented: false,
                        checked: false,
                    })
                    .collect(),
            })
            .collect()
    }

    /// The command that gives control `id` of tab `tab` this value: a
    /// nudge's side (`Step` > 0: right), a corners control's `set` with
    /// the numbers; `None` if no device file has it, or not for that value.
    pub fn command(&self, tab: &str, id: &str, value: &Value) -> Option<Vec<String>> {
        let control = self.find(tab, id)?;
        match (control.kind, value) {
            (Kind::Slider, Value::Number(number)) => Some(
                control
                    .set
                    .iter()
                    .cloned()
                    .chain(std::iter::once(number.to_string()))
                    .collect(),
            ),
            (Kind::Slider, Value::Step(step)) => {
                let cmd = if *step > 0 {
                    &control.right
                } else {
                    &control.left
                };
                (!cmd.is_empty()).then(|| cmd.clone())
            }
            (Kind::Nudge, Value::Step(step)) => Some(if *step > 0 {
                control.right.clone()
            } else {
                control.left.clone()
            }),
            (Kind::Corners, Value::Corners(points)) => Some(
                control
                    .set
                    .iter()
                    .cloned()
                    .chain(points.iter().map(i32::to_string))
                    .collect(),
            ),
            (Kind::Toggle, Value::Toggle(on)) => Some(
                control
                    .set
                    .iter()
                    .cloned()
                    .chain(std::iter::once(if *on { "1" } else { "0" }.to_owned()))
                    .collect(),
            ),
            (Kind::Choice, Value::Choice(index)) => Some(
                control
                    .set
                    .iter()
                    .cloned()
                    .chain(std::iter::once(index.to_string()))
                    .collect(),
            ),
            _ => None,
        }
    }

    /// Whether control `id` of tab `tab` shows the test pattern.
    pub fn pattern(&self, tab: &str, id: &str) -> bool {
        self.find(tab, id).is_some_and(|control| control.pattern)
    }

    /// The controls of the side menu over apps, in file order.
    pub fn side_menu(&self, read: impl Fn(&[String]) -> Option<String>) -> Vec<SideRow> {
        self.tabs
            .iter()
            .flat_map(|tab| {
                tab.control
                    .iter()
                    .filter(|control| control.side_menu)
                    .map(|control| {
                        let slider = (control.kind == Kind::Slider).then(|| {
                            let min = control.min.unwrap_or(0);
                            let max = control.max.unwrap_or(100);
                            let step = control.step.unwrap_or(5);
                            let value = read(&control.get)
                                .and_then(|text| text.trim().parse::<i32>().ok())
                                .unwrap_or(max)
                                .clamp(min, max);
                            (value, min, max, step)
                        });
                        SideRow {
                            tab: tab.id.clone(),
                            id: control.id.clone(),
                            label: self.pick(&control.label, &control.labels),
                            pattern: control.pattern,
                            keys: control.keys,
                            slider,
                        }
                    })
            })
            .collect()
    }

    fn find(&self, tab: &str, id: &str) -> Option<&FileControl> {
        self.tabs
            .iter()
            .find(|known| known.id == tab)?
            .control
            .iter()
            .find(|control| control.id == id)
    }

    /// `text` in the UI's language: `de_DE.UTF-8` tries `de_DE`, then
    /// `de`, then `text` itself.
    fn pick(&self, text: &str, translations: &HashMap<String, String>) -> String {
        let Some(language) = &self.language else {
            return text.to_owned();
        };
        let locale = language.split(['.', '@']).next().unwrap_or(language);
        let base = locale.split('_').next().unwrap_or(locale);
        translations
            .get(locale)
            .or_else(|| translations.get(base))
            .cloned()
            .unwrap_or_else(|| text.to_owned())
    }
}

fn validate_control(tab_id: &str, control: &FileControl) -> Result<(), String> {
    if control.id.is_empty() || control.label.is_empty() {
        return Err(format!("a control of tab {tab_id} needs an id and a label"));
    }
    match control.kind {
        Kind::Nudge if control.left.is_empty() || control.right.is_empty() => Err(format!(
            "control {} needs left and right commands",
            control.id
        )),
        Kind::Corners
            if control.get.is_empty()
                || control.set.is_empty()
                || control.size.is_none_or(|[w, h]| w < 2 || h < 2) =>
        {
            Err(format!(
                "control {} needs get and set commands and a size",
                control.id
            ))
        }
        Kind::Toggle if control.get.is_empty() || control.set.is_empty() => {
            Err(format!("control {} needs get and set commands", control.id))
        }
        Kind::Choice
            if control.get.is_empty() || control.set.is_empty() || control.options.is_empty() =>
        {
            Err(format!(
                "control {} needs get and set commands and options",
                control.id
            ))
        }
        Kind::Slider
            if control.get.is_empty()
                || control.set.is_empty()
                || control
                    .min
                    .zip(control.max)
                    .is_none_or(|(min, max)| min >= max)
                || control.step.is_none_or(|step| step <= 0) =>
        {
            Err(format!(
                "control {} needs get and set commands, min < max, and step > 0",
                control.id
            ))
        }
        Kind::Nudge | Kind::Slider | Kind::Corners | Kind::Toggle | Kind::Choice => Ok(()),
    }
}

fn validate_input(input: &FileInput) -> Result<(), String> {
    if input.id.is_empty() || input.label.is_empty() || input.app.is_empty() {
        return Err("an input needs an id, a label and an app".into());
    }
    Ok(())
}

/// A device file; every control needs ids, a label and both commands,
/// every input an id, a label and an app.
#[cfg(test)]
fn parse(text: &str) -> Result<File, String> {
    let file: File = toml::from_str(text).map_err(|error| error.to_string())?;
    for tab in &file.tab {
        if tab.id.is_empty() || tab.title.is_empty() {
            return Err("a tab needs an id and a title".into());
        }
        for control in &tab.control {
            validate_control(&tab.id, control)?;
        }
    }
    for input in &file.input {
        validate_input(input)?;
    }
    Ok(file)
}

/// Parses a device file per `[[tab]]`, `[[tab.control]]`, and `[[input]]` so
/// one unrecognized or malformed control never discards valid controls such as
/// projector focus or HDMI input.
fn parse_tolerant(text: &str) -> Result<(File, Vec<String>), String> {
    let mut root: toml::Table = toml::from_str(text).map_err(|error| error.to_string())?;
    let mut warnings = Vec::new();
    let mut file = File::default();

    if let Some(inputs_val) = root.remove("input") {
        match inputs_val.try_into::<Vec<toml::Value>>() {
            Ok(items) => {
                for item in items {
                    match item.try_into::<FileInput>() {
                        Ok(input) => match validate_input(&input) {
                            Ok(()) => file.input.push(input),
                            Err(err) => warnings.push(format!("skipping invalid input: {err}")),
                        },
                        Err(err) => warnings.push(format!("skipping invalid input: {err}")),
                    }
                }
            }
            Err(err) => warnings.push(format!("ignoring invalid [[input]] list: {err}")),
        }
    }

    if let Some(tabs_val) = root.remove("tab") {
        match tabs_val.try_into::<Vec<toml::Value>>() {
            Ok(items) => {
                for item in items {
                    let mut table = match item {
                        toml::Value::Table(table) => table,
                        other => {
                            warnings.push(format!(
                                "skipping non-table [[tab]] entry: {}",
                                other.type_str()
                            ));
                            continue;
                        }
                    };
                    let controls_val = table.remove("control");
                    let mut tab = match toml::Value::Table(table).try_into::<FileTab>() {
                        Ok(tab) => tab,
                        Err(err) => {
                            warnings.push(format!("skipping invalid [[tab]]: {err}"));
                            continue;
                        }
                    };
                    if tab.id.is_empty() || tab.title.is_empty() {
                        warnings.push("skipping [[tab]] without id or title".into());
                        continue;
                    }
                    if let Some(controls_val) = controls_val {
                        match controls_val.try_into::<Vec<toml::Value>>() {
                            Ok(ctrl_items) => {
                                for ctrl_item in ctrl_items {
                                    match ctrl_item.try_into::<FileControl>() {
                                        Ok(control) => match validate_control(&tab.id, &control) {
                                            Ok(()) => tab.control.push(control),
                                            Err(err) => warnings.push(format!(
                                                "tab {}: skipping invalid control: {err}",
                                                tab.id
                                            )),
                                        },
                                        Err(err) => warnings.push(format!(
                                            "tab {}: skipping invalid control: {err}",
                                            tab.id
                                        )),
                                    }
                                }
                            }
                            Err(err) => warnings.push(format!(
                                "tab {}: ignoring invalid [[tab.control]] list: {err}",
                                tab.id
                            )),
                        }
                    }
                    file.tab.push(tab);
                }
            }
            Err(err) => warnings.push(format!("ignoring invalid [[tab]] list: {err}")),
        }
    }

    for key in root.keys() {
        warnings.push(format!("ignoring unknown top-level key `{key}`"));
    }

    Ok((file, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOCUS: &str = r#"
        [[tab]]
        id = "projector"
        title = "Projector"
        titles = { de = "Projektor" }

        [[tab.control]]
        id = "focus"
        label = "Focus"
        labels = { de = "Fokus" }
        kind = "nudge"
        pattern = true
        side_menu = true
        keys = [202, 203]
        left = ["hy320f-focus", "down"]
        right = ["hy320f-focus", "up"]

        [[tab.control]]
        id = "zoom"
        label = "Zoom"
        kind = "nudge"
        left = ["zoom", "out"]
        right = ["zoom", "in"]
    "#;

    fn controls(language: Option<&str>) -> DeviceControls {
        let mut controls = DeviceControls {
            tabs: Vec::new(),
            inputs: Vec::new(),
            language: language.map(str::to_owned),
        };
        controls.add(parse(FOCUS).unwrap());
        controls
    }

    #[test]
    fn tabs_and_labels_follow_the_language() {
        let tabs = controls(Some("de_DE.UTF-8")).tabs(|_| None);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].title, "Projektor");
        assert_eq!(tabs[0].controls[0].label, "Fokus");
        assert_eq!(tabs[0].controls[0].kind, ControlKind::Nudge);
        // No translation: the plain text.
        assert_eq!(tabs[0].controls[1].label, "Zoom");
        assert_eq!(controls(None).tabs(|_| None)[0].title, "Projector");
        assert_eq!(
            controls(Some("fr_FR.UTF-8")).tabs(|_| None)[0].title,
            "Projector"
        );
    }

    #[test]
    fn steps_run_their_side_s_command() {
        let controls = controls(None);
        assert_eq!(
            controls
                .command("projector", "focus", &Value::Step(1))
                .unwrap(),
            ["hy320f-focus", "up"]
        );
        assert_eq!(
            controls
                .command("projector", "focus", &Value::Step(-1))
                .unwrap(),
            ["hy320f-focus", "down"]
        );
        assert_eq!(
            controls.command("projector", "brightness", &Value::Step(1)),
            None
        );
        assert_eq!(controls.command("sound", "focus", &Value::Step(1)), None);
        assert!(controls.pattern("projector", "focus"));
        assert!(!controls.pattern("projector", "zoom"));
    }

    #[test]
    fn only_side_menu_controls_go_to_the_side_menu() {
        assert_eq!(
            controls(Some("de")).side_menu(|_| None),
            [SideRow {
                tab: "projector".into(),
                id: "focus".into(),
                label: "Fokus".into(),
                pattern: true,
                keys: Some([202, 203]),
                slider: None,
            }]
        );
    }

    #[test]
    fn slider_control_parses_reads_and_builds_commands() {
        let toml = r#"
            [[tab]]
            id = "projector"
            title = "Projector"

            [[tab.control]]
            id = "brightness"
            label = "Brightness"
            labels = { de = "Helligkeit" }
            kind = "slider"
            side_menu = true
            min = 5
            max = 100
            step = 5
            get = ["hy320f-brightness", "get"]
            set = ["hy320f-brightness", "set"]
            left = ["hy320f-brightness", "step", "-5"]
            right = ["hy320f-brightness", "step", "5"]
        "#;
        let file = parse(toml).unwrap();
        let mut c = DeviceControls {
            language: Some("de_DE.UTF-8".into()),
            ..DeviceControls::default()
        };
        c.add(file);
        let tabs = c.tabs(|_| Some("75\n".into()));
        assert_eq!(
            tabs[0].controls[0].kind,
            ControlKind::Slider {
                value: 75,
                min: 5,
                max: 100,
                step: 5,
            }
        );
        assert_eq!(tabs[0].controls[0].label, "Helligkeit");
        assert_eq!(
            c.side_menu(|_| Some("60".into())),
            [SideRow {
                tab: "projector".into(),
                id: "brightness".into(),
                label: "Helligkeit".into(),
                pattern: false,
                keys: None,
                slider: Some((60, 5, 100, 5)),
            }]
        );
        assert_eq!(
            c.command("projector", "brightness", &Value::Number(45)),
            Some(vec!["hy320f-brightness".into(), "set".into(), "45".into()])
        );
        assert_eq!(
            c.command("projector", "brightness", &Value::Step(-1)),
            Some(vec!["hy320f-brightness".into(), "step".into(), "-5".into()])
        );
        assert!(
            parse(
                r#"
                [[tab]]
                id = "projector"
                title = "Projector"
                [[tab.control]]
                id = "bad"
                label = "Bad"
                kind = "slider"
                min = 100
                max = 10
                step = 5
                get = ["a"]
                set = ["b"]
            "#
            )
            .is_err()
        );
    }

    const KEYSTONE: &str = r#"
        [[tab]]
        id = "projector"
        title = "Projector"

        [[tab.control]]
        id = "keystone"
        label = "Keystone"
        kind = "corners"
        size = [1920, 1080]
        get = ["hy320f-keystone", "get"]
        set = ["hy320f-keystone", "set"]
    "#;

    #[test]
    fn corners_read_their_points_and_set_them_with_the_numbers() {
        let mut controls = DeviceControls::default();
        controls.add(parse(KEYSTONE).unwrap());
        let tabs = controls.tabs(|command| {
            assert_eq!(command, ["hy320f-keystone", "get"]);
            Some(
                "10 20 1900 0 0 1079 1919 1060
"
                .into(),
            )
        });
        assert_eq!(
            tabs[0].controls[0].kind,
            ControlKind::Corners {
                points: [10, 20, 1900, 0, 0, 1079, 1919, 1060],
                size: [1920, 1080],
            }
        );
        // No answer, or a strange one: the full screen.
        let full = ControlKind::Corners {
            points: [0, 0, 1919, 0, 0, 1079, 1919, 1079],
            size: [1920, 1080],
        };
        assert_eq!(controls.tabs(|_| None)[0].controls[0].kind, full);
        assert_eq!(
            controls.tabs(|_| Some("1 2 3".into()))[0].controls[0].kind,
            full
        );
        assert_eq!(
            controls
                .command(
                    "projector",
                    "keystone",
                    &Value::Corners([1, 2, 3, 4, 5, 6, 7, 8])
                )
                .unwrap(),
            [
                "hy320f-keystone",
                "set",
                "1",
                "2",
                "3",
                "4",
                "5",
                "6",
                "7",
                "8"
            ]
        );
        assert_eq!(
            controls.command("projector", "keystone", &Value::Step(1)),
            None
        );
        let no_size = KEYSTONE.replace("size = [1920, 1080]", "");
        assert!(parse(&no_size).is_err());
    }

    #[test]
    fn broken_files_are_refused() {
        assert!(parse("[[tab]]\nid = \"x\"\n").is_err(), "no title");
        assert!(parse("[[tab]]\nid = \"x\"\ntitle = \"X\"\nmystery = 1\n").is_err());
        let no_command = r#"
            [[tab]]
            id = "x"
            title = "X"
            [[tab.control]]
            id = "a"
            label = "A"
            kind = "nudge"
            left = []
            right = ["b"]
        "#;
        assert!(parse(no_command).is_err());
        assert_eq!(parse("").unwrap(), File::default());
        assert!(
            parse(
                "[[input]]
id = \"hdmi\"
label = \"HDMI\"
"
            )
            .is_err(),
            "no app"
        );
    }

    #[test]
    fn a_tab_described_twice_counts_once() {
        let mut twice = controls(None);
        twice.add(parse(FOCUS).unwrap());
        assert_eq!(twice.tabs(|_| None).len(), 1);
    }

    #[test]
    fn a_missing_directory_has_no_controls() {
        let controls = DeviceControls::load(Path::new("/nonexistent/rusttv"), None);
        assert!(controls.tabs(|_| None).is_empty());
        assert_eq!(controls.input(), None);
    }

    const HDMI: &str = r#"
        [[input]]
        id = "hdmi"
        label = "HDMI"
        labels = { de = "HDMI-Eingang" }
        app = "hy320f-hdmi.desktop"
        watch = ["hy320f-hdmi", "watch"]
    "#;

    #[test]
    fn the_first_input_counts() {
        let mut controls = controls(Some("de_DE.UTF-8"));
        assert_eq!(controls.input(), None);
        controls.add(parse(HDMI).unwrap());
        controls.add(parse(&HDMI.replace("\"hdmi\"", "\"hdmi2\"")).unwrap());
        assert_eq!(
            controls.input(),
            Some(Input {
                id: "hdmi".into(),
                label: "HDMI-Eingang".into(),
                app: "hy320f-hdmi.desktop".into(),
                watch: vec!["hy320f-hdmi".into(), "watch".into()],
            })
        );
        // Inputs and tabs in one file.
        let both = parse(&format!("{HDMI}{FOCUS}")).unwrap();
        assert_eq!((both.tab.len(), both.input.len()), (1, 1));
    }

    #[test]
    fn a_signal_line_starts_with_signal() {
        assert!(has_signal("signal 1920x1080@60"));
        assert!(has_signal("signal"));
        assert!(!has_signal("no-signal"));
        assert!(!has_signal("absent"));
        assert!(!has_signal(""));
        assert!(is_absent("absent"));
        assert!(!is_absent("no-signal"));
    }

    const HY320F_DEVICE: &str = r#"
        [[tab]]
        id = "projector"
        title = "Projector"
        titles = { de = "Projektor" }

        [[tab.control]]
        id = "focus"
        label = "Focus"
        labels = { de = "Fokus" }
        kind = "nudge"
        pattern = true
        side_menu = true
        keys = [202, 203]
        left = ["hy320f-focus", "down"]
        right = ["hy320f-focus", "up"]

        [[tab.control]]
        id = "keystone"
        label = "Keystone"
        labels = { de = "Trapezkorrektur" }
        kind = "corners"
        size = [1920, 1080]
        get = ["hy320f-keystone", "get"]
        set = ["hy320f-keystone", "set"]

        [[tab.control]]
        id = "auto-keystone"
        label = "Auto Keystone"
        labels = { de = "Auto-Trapezkorrektur" }
        kind = "toggle"
        get = ["hy320f-keystone", "auto", "get"]
        set = ["hy320f-keystone", "auto"]

        [[tab.control]]
        id = "surface"
        label = "Projection surface"
        labels = { de = "Projektionsfläche" }
        kind = "choice"
        options = ["Auto", "Wall", "Ceiling / Floor"]
        get = ["hy320f-keystone", "surface", "get"]
        set = ["hy320f-keystone", "surface"]

        [[tab.control]]
        id = "flip-h"
        label = "Mirror (horizontal flip)"
        labels = { de = "Spiegeln (horizontal)" }
        kind = "toggle"
        get = ["hy320f-keystone", "flip-h", "get"]
        set = ["hy320f-keystone", "flip-h"]

        [[tab.control]]
        id = "flip-v"
        label = "Flip vertically"
        labels = { de = "Vertikal spiegeln" }
        kind = "toggle"
        get = ["hy320f-keystone", "flip-v", "get"]
        set = ["hy320f-keystone", "flip-v"]

        [[tab.control]]
        id = "rotate"
        label = "Rotation"
        labels = { de = "Drehung" }
        kind = "choice"
        options = ["0°", "90°", "180°", "270°"]
        get = ["hy320f-keystone", "rotate", "get"]
        set = ["hy320f-keystone", "rotate"]

        [[input]]
        id = "hdmi"
        label = "HDMI"
        app = "hy320f-hdmi.desktop"
        watch = ["hy320f-hdmi", "watch"]
    "#;

    #[test]
    fn parses_hy320f_device_toml() {
        let (file, warnings) = parse_tolerant(HY320F_DEVICE).unwrap();
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

        let mut controls = DeviceControls::default();
        controls.add(file);

        let tabs = controls.tabs(|_| None);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].id, "projector");
        let ids: Vec<&str> = tabs[0].controls.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "focus",
                "keystone",
                "auto-keystone",
                "surface",
                "flip-h",
                "flip-v",
                "rotate",
            ]
        );
        assert_eq!(
            controls.side_menu(|_| None),
            [SideRow {
                tab: "projector".into(),
                id: "focus".into(),
                label: "Focus".into(),
                pattern: true,
                keys: Some([202, 203]),
                slider: None,
            }]
        );
        assert_eq!(
            controls.input(),
            Some(Input {
                id: "hdmi".into(),
                label: "HDMI".into(),
                app: "hy320f-hdmi.desktop".into(),
                watch: vec!["hy320f-hdmi".into(), "watch".into()],
            })
        );
    }

    #[test]
    fn unknown_control_does_not_drop_projector_tab() {
        let with_future_control = format!(
            "{HY320F_DEVICE}\n[[tab.control]]\nid = \"future\"\nlabel = \"Future\"\n\
             kind = \"future_widget\"\nfuture_field = 42\n"
        );
        let (file, warnings) = parse_tolerant(&with_future_control).unwrap();
        assert_eq!(warnings.len(), 1, "expected 1 warning, got {warnings:?}");
        assert!(
            warnings[0].contains("projector") && warnings[0].contains("skipping invalid control"),
            "unexpected warning text: {}",
            warnings[0]
        );

        let mut controls = DeviceControls::default();
        controls.add(file);
        let tabs = controls.tabs(|_| None);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].controls.len(), 7);
        assert!(
            controls
                .command("projector", "focus", &Value::Step(1))
                .is_some()
        );
        assert!(controls.input().is_some());
    }
}
