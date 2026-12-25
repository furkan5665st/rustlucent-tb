use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum ConfigError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse(String),
}

impl ConfigError {
    pub fn exit_code(&self) -> i32 {
        match self {
            ConfigError::Io { .. } => 1,
            ConfigError::Parse(_) => 2,
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io { path, source } => {
                write!(f, "failed to read '{}': {source}", path.display())
            }
            ConfigError::Parse(msg) => write!(f, "invalid config: {msg}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccentState {
    Normal,
    Opaque,
    Clear,
    Blur,
    Acrylic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HexColor {
    raw: String,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl HexColor {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let bytes = raw.as_bytes();
        if bytes.len() != 9 || bytes[0] != b'#' {
            return Err(format!(
                "invalid color '{raw}': expected '#RRGGBBAA' (8 hex digits)"
            ));
        }
        let r = parse_hex_byte(&raw[1..3], raw)?;
        let g = parse_hex_byte(&raw[3..5], raw)?;
        let b = parse_hex_byte(&raw[5..7], raw)?;
        let a = parse_hex_byte(&raw[7..9], raw)?;
        Ok(Self {
            raw: raw.to_owned(),
            r,
            g,
            b,
            a,
        })
    }

    pub fn from_rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            raw: format!("#{r:02X}{g:02X}{b:02X}{a:02X}"),
            r,
            g,
            b,
            a,
        }
    }

    pub fn rgba(&self) -> (u8, u8, u8, u8) {
        (self.r, self.g, self.b, self.a)
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// Converts `#RRGGBBAA` to Win32 `ACCENT_POLICY.GradientColor` (`0xAABBGGRR`).
    pub fn to_abgr(&self) -> u32 {
        (u32::from(self.a) << 24)
            | (u32::from(self.b) << 16)
            | (u32::from(self.g) << 8)
            | u32::from(self.r)
    }
}

fn parse_hex_byte(slice: &str, full: &str) -> Result<u8, String> {
    if !slice.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "invalid color '{full}': expected '#RRGGBBAA' (8 hex digits)"
        ));
    }
    u8::from_str_radix(slice, 16)
        .map_err(|_| format!("invalid color '{full}': expected '#RRGGBBAA' (8 hex digits)"))
}

impl TryFrom<String> for HexColor {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<HexColor> for String {
    fn from(color: HexColor) -> Self {
        color.raw
    }
}

fn default_true() -> bool {
    true
}

fn default_blur_radius() -> f64 {
    9.0
}

fn default_clear_color() -> HexColor {
    // INFALLIBLE: constant literal matches `#RRGGBBAA`.
    HexColor::parse("#00000000").expect("valid constant hex color")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskbarAppearance {
    pub accent: AccentState,
    #[serde(default = "default_clear_color")]
    pub color: HexColor,
    #[serde(default = "default_true")]
    pub show_peek: bool,
    #[serde(default = "default_true")]
    pub show_line: bool,
    #[serde(default = "default_blur_radius")]
    pub blur_radius: f64,
}

impl TaskbarAppearance {
    fn validate(&self, label: &str) -> Result<(), ConfigError> {
        if !self.blur_radius.is_finite() || self.blur_radius < 0.0 {
            return Err(ConfigError::Parse(format!(
                "{label}.blur_radius must be a non-negative finite number"
            )));
        }
        Ok(())
    }
}

impl Default for TaskbarAppearance {
    fn default() -> Self {
        Self {
            accent: AccentState::Normal,
            color: default_clear_color(),
            show_peek: true,
            show_line: true,
            blur_radius: default_blur_radius(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Rules {
    #[serde(default)]
    pub window_class: BTreeMap<String, TaskbarAppearance>,
    #[serde(default)]
    pub window_title: BTreeMap<String, TaskbarAppearance>,
    #[serde(default)]
    pub process_name: BTreeMap<String, TaskbarAppearance>,
}

impl Rules {
    fn validate(&self, label: &str) -> Result<(), ConfigError> {
        for (k, v) in &self.window_class {
            v.validate(&format!("{label}.window_class.{k}"))?;
        }
        for (k, v) in &self.window_title {
            v.validate(&format!("{label}.window_title.{k}"))?;
        }
        for (k, v) in &self.process_name {
            v.validate(&format!("{label}.process_name.{k}"))?;
        }
        Ok(())
    }

    fn match_window<'a>(
        &'a self,
        prefix: &str,
        window: &WindowSnapshot<'_>,
    ) -> Option<(String, &'a TaskbarAppearance)> {
        if let Some(cls) = window.window_class
            && let Some(app) = self.window_class.get(cls)
        {
            return Some((format!("{prefix}.rules.window_class.{cls}"), app));
        }
        if let Some(title) = window.window_title
            && let Some(app) = self.window_title.get(title)
        {
            return Some((format!("{prefix}.rules.window_title.{title}"), app));
        }
        if let Some(proc_name) = window.process_name
            && let Some((key, app)) = self
                .process_name
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(proc_name))
        {
            return Some((format!("{prefix}.rules.process_name.{key}"), app));
        }
        None
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuleAppearance {
    #[serde(default)]
    pub enabled: bool,
    #[serde(flatten)]
    pub appearance: TaskbarAppearance,
    #[serde(default)]
    pub rules: Option<Rules>,
}

impl RuleAppearance {
    fn validate(&self, label: &str) -> Result<(), ConfigError> {
        self.appearance.validate(label)?;
        if let Some(rules) = &self.rules {
            rules.validate(&format!("{label}.rules"))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OptionalAppearance {
    #[serde(default)]
    pub enabled: bool,
    #[serde(flatten)]
    pub appearance: TaskbarAppearance,
}

impl OptionalAppearance {
    fn validate(&self, label: &str) -> Result<(), ConfigError> {
        self.appearance.validate(label)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IgnoredWindows {
    #[serde(default)]
    pub window_class: Vec<String>,
    #[serde(default)]
    pub window_title: Vec<String>,
    #[serde(default)]
    pub process_name: Vec<String>,
}

impl IgnoredWindows {
    pub fn matches(&self, window: &WindowSnapshot<'_>) -> bool {
        if let Some(cls) = window.window_class
            && self.window_class.iter().any(|c| c == cls)
        {
            return true;
        }
        if let Some(title) = window.window_title
            && self.window_title.iter().any(|t| t == title)
        {
            return true;
        }
        if let Some(proc_name) = window.process_name
            && self
                .process_name
                .iter()
                .any(|p| p.eq_ignore_ascii_case(proc_name))
        {
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(rename = "$schema", default)]
    pub schema: Option<String>,
    #[serde(default)]
    pub desktop_appearance: TaskbarAppearance,
    #[serde(default)]
    pub visible_window_appearance: RuleAppearance,
    #[serde(default)]
    pub maximized_window_appearance: RuleAppearance,
    #[serde(default)]
    pub start_opened_appearance: OptionalAppearance,
    #[serde(default)]
    pub search_opened_appearance: OptionalAppearance,
    #[serde(default)]
    pub task_view_opened_appearance: OptionalAppearance,
    #[serde(default)]
    pub battery_saver_appearance: OptionalAppearance,
    #[serde(default)]
    pub ignored_windows: IgnoredWindows,
    #[serde(default)]
    pub disable_saving: bool,
    #[serde(default)]
    pub verbosity: Option<String>,
}

impl Settings {
    pub fn default_settings() -> Self {
        Self {
            schema: None,
            desktop_appearance: TaskbarAppearance {
                accent: AccentState::Clear,
                color: default_clear_color(),
                show_peek: true,
                show_line: false,
                blur_radius: 9.0,
            },
            visible_window_appearance: RuleAppearance {
                enabled: false,
                appearance: TaskbarAppearance {
                    accent: AccentState::Clear,
                    color: default_clear_color(),
                    show_peek: true,
                    show_line: false,
                    blur_radius: 9.0,
                },
                rules: Some(Rules::default()),
            },
            maximized_window_appearance: RuleAppearance {
                enabled: true,
                appearance: TaskbarAppearance {
                    accent: AccentState::Acrylic,
                    color: default_clear_color(),
                    show_peek: true,
                    show_line: true,
                    blur_radius: 9.0,
                },
                rules: Some(Rules::default()),
            },
            start_opened_appearance: OptionalAppearance {
                enabled: true,
                appearance: TaskbarAppearance {
                    accent: AccentState::Normal,
                    color: default_clear_color(),
                    show_peek: true,
                    show_line: true,
                    blur_radius: 9.0,
                },
            },
            search_opened_appearance: OptionalAppearance {
                enabled: true,
                appearance: TaskbarAppearance {
                    accent: AccentState::Normal,
                    color: default_clear_color(),
                    show_peek: true,
                    show_line: true,
                    blur_radius: 9.0,
                },
            },
            task_view_opened_appearance: OptionalAppearance {
                enabled: true,
                appearance: TaskbarAppearance {
                    accent: AccentState::Normal,
                    color: default_clear_color(),
                    show_peek: false,
                    show_line: true,
                    blur_radius: 9.0,
                },
            },
            battery_saver_appearance: OptionalAppearance {
                enabled: false,
                appearance: TaskbarAppearance {
                    accent: AccentState::Opaque,
                    color: default_clear_color(),
                    show_peek: true,
                    show_line: false,
                    blur_radius: 9.0,
                },
            },
            ignored_windows: IgnoredWindows::default(),
            disable_saving: false,
            verbosity: Some("warn".to_owned()),
        }
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.desktop_appearance.validate("desktop_appearance")?;
        self.visible_window_appearance
            .validate("visible_window_appearance")?;
        self.maximized_window_appearance
            .validate("maximized_window_appearance")?;
        self.start_opened_appearance
            .validate("start_opened_appearance")?;
        self.search_opened_appearance
            .validate("search_opened_appearance")?;
        self.task_view_opened_appearance
            .validate("task_view_opened_appearance")?;
        self.battery_saver_appearance
            .validate("battery_saver_appearance")?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarState {
    Desktop,
    VisibleWindow,
    MaximizedWindow,
    StartOpened,
    SearchOpened,
    TaskViewOpened,
    BatterySaver,
}

impl TaskbarState {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "desktop" => Ok(TaskbarState::Desktop),
            "visible_window" => Ok(TaskbarState::VisibleWindow),
            "maximized_window" => Ok(TaskbarState::MaximizedWindow),
            "start_opened" => Ok(TaskbarState::StartOpened),
            "search_opened" => Ok(TaskbarState::SearchOpened),
            "task_view_opened" => Ok(TaskbarState::TaskViewOpened),
            "battery_saver" => Ok(TaskbarState::BatterySaver),
            _ => Err(format!(
                "invalid state '{raw}': expected desktop, visible_window, maximized_window, start_opened, search_opened, task_view_opened, or battery_saver"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowSnapshot<'a> {
    pub window_class: Option<&'a str>,
    pub window_title: Option<&'a str>,
    pub process_name: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResolvedAppearance {
    pub source: String,
    pub accent: AccentState,
    pub color: String,
    pub abgr: String,
    pub show_peek: bool,
    pub show_line: bool,
    pub blur_radius: f64,
}

impl ResolvedAppearance {
    fn from_appearance(source: impl Into<String>, appearance: &TaskbarAppearance) -> Self {
        let abgr = appearance.color.to_abgr();
        Self {
            source: source.into(),
            accent: appearance.accent,
            color: appearance.color.raw().to_owned(),
            abgr: format!("0x{abgr:08X}"),
            show_peek: appearance.show_peek,
            show_line: appearance.show_line,
            blur_radius: appearance.blur_radius,
        }
    }

    pub fn abgr_value(&self) -> u32 {
        self.abgr
            .strip_prefix("0x")
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .unwrap_or(0)
    }
}

/// Resolves the highest-priority *enabled* live desktop state, falling through disabled states
/// instead of prematurely returning `desktop_appearance`.
pub fn resolve_live_state(
    settings: &Settings,
    task_view_open: bool,
    start_open: bool,
    search_open: bool,
    battery_saver: bool,
    maximized_window: Option<&WindowSnapshot<'_>>,
    visible_window: Option<&WindowSnapshot<'_>>,
) -> ResolvedAppearance {
    if task_view_open && settings.task_view_opened_appearance.enabled {
        return ResolvedAppearance::from_appearance(
            "task_view_opened_appearance",
            &settings.task_view_opened_appearance.appearance,
        );
    }
    if start_open && settings.start_opened_appearance.enabled {
        return ResolvedAppearance::from_appearance(
            "start_opened_appearance",
            &settings.start_opened_appearance.appearance,
        );
    }
    if search_open && settings.search_opened_appearance.enabled {
        return ResolvedAppearance::from_appearance(
            "search_opened_appearance",
            &settings.search_opened_appearance.appearance,
        );
    }
    if battery_saver && settings.battery_saver_appearance.enabled {
        return ResolvedAppearance::from_appearance(
            "battery_saver_appearance",
            &settings.battery_saver_appearance.appearance,
        );
    }
    if let Some(win) = maximized_window
        && settings.maximized_window_appearance.enabled
        && !settings.ignored_windows.matches(win)
    {
        return resolve_rule_appearance(
            "maximized_window_appearance",
            &settings.maximized_window_appearance,
            win,
            || {
                ResolvedAppearance::from_appearance(
                    "desktop_appearance",
                    &settings.desktop_appearance,
                )
            },
        );
    }
    if let Some(win) = visible_window
        && settings.visible_window_appearance.enabled
        && !settings.ignored_windows.matches(win)
    {
        return resolve_rule_appearance(
            "visible_window_appearance",
            &settings.visible_window_appearance,
            win,
            || {
                ResolvedAppearance::from_appearance(
                    "desktop_appearance",
                    &settings.desktop_appearance,
                )
            },
        );
    }
    ResolvedAppearance::from_appearance("desktop_appearance", &settings.desktop_appearance)
}

pub fn resolve_state(
    settings: &Settings,
    state: TaskbarState,
    window: &WindowSnapshot<'_>,
) -> ResolvedAppearance {
    let fallback =
        || ResolvedAppearance::from_appearance("desktop_appearance", &settings.desktop_appearance);

    match state {
        TaskbarState::Desktop => fallback(),
        TaskbarState::VisibleWindow => {
            if settings.ignored_windows.matches(window) {
                return fallback();
            }
            resolve_rule_appearance(
                "visible_window_appearance",
                &settings.visible_window_appearance,
                window,
                fallback,
            )
        }
        TaskbarState::MaximizedWindow => {
            if settings.ignored_windows.matches(window) {
                return fallback();
            }
            resolve_rule_appearance(
                "maximized_window_appearance",
                &settings.maximized_window_appearance,
                window,
                fallback,
            )
        }
        TaskbarState::StartOpened => resolve_optional(
            "start_opened_appearance",
            &settings.start_opened_appearance,
            fallback,
        ),
        TaskbarState::SearchOpened => resolve_optional(
            "search_opened_appearance",
            &settings.search_opened_appearance,
            fallback,
        ),
        TaskbarState::TaskViewOpened => resolve_optional(
            "task_view_opened_appearance",
            &settings.task_view_opened_appearance,
            fallback,
        ),
        TaskbarState::BatterySaver => resolve_optional(
            "battery_saver_appearance",
            &settings.battery_saver_appearance,
            fallback,
        ),
    }
}

fn resolve_rule_appearance(
    name: &str,
    rule_app: &RuleAppearance,
    window: &WindowSnapshot<'_>,
    fallback: impl FnOnce() -> ResolvedAppearance,
) -> ResolvedAppearance {
    if !rule_app.enabled {
        return fallback();
    }
    if let Some(rules) = &rule_app.rules
        && let Some((source, matched)) = rules.match_window(name, window)
    {
        return ResolvedAppearance::from_appearance(source, matched);
    }
    ResolvedAppearance::from_appearance(name, &rule_app.appearance)
}

fn resolve_optional(
    name: &str,
    opt: &OptionalAppearance,
    fallback: impl FnOnce() -> ResolvedAppearance,
) -> ResolvedAppearance {
    if opt.enabled {
        ResolvedAppearance::from_appearance(name, &opt.appearance)
    } else {
        fallback()
    }
}

pub fn save_settings(path: &Path, settings: &Settings) -> Result<(), String> {
    if settings.disable_saving {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
    }
    let json =
        serde_json::to_string_pretty(settings).map_err(|e| format!("serialize failed: {e}"))?;
    let content = format!("// rustlucent-tb configuration\n{json}\n");
    fs::write(path, content).map_err(|e| format!("write '{}' failed: {e}", path.display()))
}

pub fn load_settings(path: &Path) -> Result<Settings, ConfigError> {
    let raw = fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    parse_settings_jsonc(&raw)
}

pub fn parse_settings_jsonc(raw: &str) -> Result<Settings, ConfigError> {
    let without_bom = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let stripped = strip_jsonc_comments(without_bom);
    let settings: Settings =
        serde_json::from_str(&stripped).map_err(|err| ConfigError::Parse(err.to_string()))?;
    settings.validate()?;
    Ok(settings)
}

/// Strips `//` line comments and `/* ... */` block comments outside JSON string literals.
pub fn strip_jsonc_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }

        if ch == '"' {
            in_string = true;
            out.push(ch);
            continue;
        }

        if ch == '/' {
            match chars.peek() {
                Some('/') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next == '\n' {
                            out.push('\n');
                            break;
                        }
                    }
                    continue;
                }
                Some('*') => {
                    chars.next();
                    let mut prev = '\0';
                    for next in chars.by_ref() {
                        if prev == '*' && next == '/' {
                            break;
                        }
                        if next == '\n' {
                            out.push('\n');
                        }
                        prev = next;
                    }
                    continue;
                }
                _ => {}
            }
        }

        out.push(ch);
    }

    out
}

pub fn default_config_path() -> PathBuf {
    if let Some(app_data) = std::env::var_os("APPDATA") {
        return PathBuf::from(app_data)
            .join("rustlucent-tb")
            .join("settings.json");
    }
    PathBuf::from("settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_comments_preserves_urls_in_strings() {
        let input = r##"// top comment
{
  "$schema": "https://example.com/settings.schema.json", /* inline */
  "desktop_appearance": {
    "accent": "clear", // trailing
    "color": "#00000000"
  }
}"##;
        let settings = parse_settings_jsonc(input).expect("valid jsonc");
        assert_eq!(
            settings.schema.as_deref(),
            Some("https://example.com/settings.schema.json")
        );
        assert_eq!(settings.desktop_appearance.accent, AccentState::Clear);
    }

    #[test]
    fn color_converts_rrggbaa_to_aabbggrr() {
        let color = HexColor::parse("#11223344").expect("valid color");
        assert_eq!(color.to_abgr(), 0x4433_2211);
    }

    #[test]
    fn rejects_short_or_non_hex_colors() {
        assert!(HexColor::parse("#112233").is_err());
        assert!(HexColor::parse("11223344").is_err());
        assert!(HexColor::parse("#GGGGGGGG").is_err());
    }

    #[test]
    fn resolves_turkish_window_title_rule() {
        let input = r##"{
  "desktop_appearance": { "accent": "clear", "color": "#00000000" },
  "maximized_window_appearance": {
    "enabled": true,
    "accent": "acrylic",
    "color": "#11223344",
    "rules": {
      "window_title": {
        "İstanbul": { "accent": "opaque", "color": "#FF0000FF" }
      }
    }
  }
}"##;
        let settings = parse_settings_jsonc(input).expect("valid jsonc");
        let resolved = resolve_state(
            &settings,
            TaskbarState::MaximizedWindow,
            &WindowSnapshot {
                window_title: Some("İstanbul"),
                ..Default::default()
            },
        );
        assert_eq!(
            resolved.source,
            "maximized_window_appearance.rules.window_title.İstanbul"
        );
        assert_eq!(resolved.accent, AccentState::Opaque);
        assert_eq!(resolved.abgr, "0xFF0000FF");
    }

    #[test]
    fn ignored_window_falls_back_to_desktop() {
        let input = r##"{
  "desktop_appearance": { "accent": "clear", "color": "#00000000" },
  "maximized_window_appearance": { "enabled": true, "accent": "acrylic", "color": "#11223344" },
  "ignored_windows": { "process_name": ["notepad.exe"] }
}"##;
        let settings = parse_settings_jsonc(input).expect("valid jsonc");
        let resolved = resolve_state(
            &settings,
            TaskbarState::MaximizedWindow,
            &WindowSnapshot {
                process_name: Some("Notepad.exe"),
                ..Default::default()
            },
        );
        assert_eq!(resolved.source, "desktop_appearance");
        assert_eq!(resolved.accent, AccentState::Clear);
    }

    #[test]
    fn disabled_state_falls_back_to_desktop() {
        let input = r##"{
  "desktop_appearance": { "accent": "clear", "color": "#00000000" },
  "start_opened_appearance": { "enabled": false, "accent": "normal", "color": "#00000000" }
}"##;
        let settings = parse_settings_jsonc(input).expect("valid jsonc");
        let resolved = resolve_state(
            &settings,
            TaskbarState::StartOpened,
            &WindowSnapshot::default(),
        );
        assert_eq!(resolved.source, "desktop_appearance");
    }

    #[test]
    fn strips_utf8_bom_before_jsonc_comments() {
        let input = "\u{FEFF}// header comment\n{\"desktop_appearance\":{\"accent\":\"clear\",\"color\":\"#00000000\"}}";
        let settings = parse_settings_jsonc(input).expect("valid BOM jsonc");
        assert_eq!(settings.desktop_appearance.accent, AccentState::Clear);
    }

    #[test]
    fn disabled_start_menu_falls_through_to_maximized_window() {
        let input = r##"{
  "desktop_appearance": { "accent": "clear", "color": "#00000000" },
  "maximized_window_appearance": { "enabled": true, "accent": "acrylic", "color": "#00000000" },
  "start_opened_appearance": { "enabled": false, "accent": "normal", "color": "#00000000" }
}"##;
        let settings = parse_settings_jsonc(input).expect("valid jsonc");
        let max_win = WindowSnapshot {
            window_class: Some("Chrome_WidgetWin_1"),
            window_title: Some("Antigravity"),
            process_name: Some("Antigravity.exe"),
        };
        let resolved = resolve_live_state(
            &settings,
            false,
            true, // Start menu open, but start_opened_appearance.enabled == false
            false,
            false,
            Some(&max_win),
            Some(&max_win),
        );
        assert_eq!(resolved.source, "maximized_window_appearance");
        assert_eq!(resolved.accent, AccentState::Acrylic);
    }

    #[test]
    fn rejects_negative_or_invalid_blur_radius() {
        let input = r#"{ "desktop_appearance": { "accent": "blur", "blur_radius": -1.0 } }"#;
        assert!(parse_settings_jsonc(input).is_err());
    }
}
