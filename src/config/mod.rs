//! User configuration: loaded from `~/.config/ttyp/config.toml`, every field
//! optional with sane defaults. Settings changed at runtime are written back
//! immediately so the file always mirrors the live state.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::test::mode::Mode;

mod edit;
mod files;
mod hud;
mod keyboard;
pub use edit::{merge_toml, parse_with_unknown};
pub use files::{bad_path, load_state, move_aside, read_state, write_atomic, write_private};
pub use hud::{Hud, HudItem};
pub use keyboard::Keyboard;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not write {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config {path}: {source}")]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("could not serialize config: {0}")]
    Serialize(#[from] toml::ser::Error),
}

/// Which sections of the results screen are shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResultsConfig {
    pub chart: bool,
    pub char_breakdown: bool,
    pub consistency: bool,
    pub raw: bool,
    /// A keyboard heatmap of the keys this test went wrong on.
    pub keys: bool,
}

impl Default for ResultsConfig {
    fn default() -> Self {
        Self {
            chart: true,
            char_breakdown: true,
            consistency: true,
            raw: true,
            keys: true,
        }
    }
}

impl ResultsConfig {
    pub const SECTIONS: [&'static str; 5] = ["chart", "breakdown", "consistency", "raw", "keys"];

    pub fn get(&self, section: &str) -> Option<bool> {
        match section {
            "chart" => Some(self.chart),
            "breakdown" | "char_breakdown" => Some(self.char_breakdown),
            "consistency" => Some(self.consistency),
            "raw" => Some(self.raw),
            "keys" => Some(self.keys),
            _ => None,
        }
    }

    pub fn set(&mut self, section: &str, value: bool) -> bool {
        match section {
            "chart" => self.chart = value,
            "breakdown" | "char_breakdown" => self.char_breakdown = value,
            "consistency" => self.consistency = value,
            "raw" => self.raw = value,
            "keys" => self.keys = value,
            _ => return false,
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: String,
    pub language: String,
    pub mode: Mode,
    pub punctuation: bool,
    pub numbers: bool,
    /// Glyph scale for the typing text, see `FontSize`.
    pub font_size: u8,
    /// Width of the word box, in words (× 6 characters per word).
    pub words_per_line: u8,
    /// How many lines of words the typing box shows.
    pub lines: u8,
    /// Words only: hide brand, timer and mode line while typing.
    pub zen: bool,
    /// Fill the terminal: pick the largest font size at which
    /// `words_per_line` × `lines` words still fit, then show as many lines
    /// as fill the height, with the chrome (brand, timer, mode line)
    /// hidden. Overrides `font_size` and the shown line count.
    pub fullscreen: bool,
    /// Font for enlarged text when drawn as images: a family name, a file in
    /// the config `fonts/` dir, or a path. Empty uses the system monospace.
    pub font: String,
    pub graphics: Graphics,
    pub results: ResultsConfig,
    /// Active profiles (see `crate::profile`), in activation order. Each one
    /// controls a distinct set of settings and matches the values above.
    pub profiles: Vec<String>,
    /// Base URL of the ttyp server (`https://…`), `BUILT_IN_SERVER` by
    /// default. Empty means fully offline: no network at all. Not a profile
    /// setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Client id of the GitHub OAuth App used by `:login` (not a secret).
    /// Not a profile setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_client_id: Option<String>,
    /// Keep a daily run from being thrown away mid-way: while one is under
    /// way, restart and test-changing commands wait until it's done. Not a
    /// profile setting.
    pub daily_lock: bool,
    /// Where `:install` fetches languages and themes: a base URL or a
    /// local directory. Unset means `catalog::BUILT_IN_CATALOG`; empty
    /// turns the catalogue off. Not a profile setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    /// Play the short landing screen (logo, login/daily hints) on start.
    /// Not a profile setting.
    pub splash: bool,
    /// Look for a newer ttyp at start (at most hourly) and say so on the landing screen.
    /// Never while offline (`server = ""`). Not a profile setting.
    pub update_check: bool,
    /// What the results screen does when a test sets a new personal best:
    /// confetti, a trophy by the score, both or neither. Older files'
    /// `celebrate = true/false` read as both/off.
    #[serde(alias = "celebrate")]
    pub pb_effect: PbEffect,
    /// The pace caret (see `Pace`).
    pub pace: Pace,
    /// A wrong key ends the test, failed. Not in dailies.
    pub sudden_death: bool,
    /// Falling under this speed ends the test, failed (see `MinWpm`).
    pub min_wpm: MinWpm,
    /// The layout the results screen's missed-keys keyboard is drawn in.
    pub keyboard: Keyboard,
    /// The live readouts above the words, left to right (see `Hud`).
    pub hud: Hud,
    /// Offer the fonts installed on this machine in `:font` (off: only
    /// bundled fonts and those in the fonts dir, from `:install`).
    pub system_fonts: bool,
    /// Strip each language's boilerplate (its `trim` list, e.g. Python's
    /// `()`) from the words.
    pub trim_syntax: bool,
    /// The custom word set (`custom/<name>.toml`) typed instead of the
    /// language; empty for none. Not a profile setting.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub custom: String,
    /// Installed language modules to mix in, by language
    /// (`code_python = ["numpy", "pandas"]`). Not a profile setting.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub modules: BTreeMap<String, Vec<String>>,
}

/// How font sizes above 1 are drawn. Only set in the config file; there is
/// no command for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Graphics {
    /// Real font images via the kitty graphics protocol when the terminal
    /// supports it; block characters otherwise.
    #[default]
    #[serde(alias = "auto")]
    Kitty,
    /// Always use block characters.
    Off,
}

impl Graphics {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "kitty" | "auto" | "on" => Ok(Graphics::Kitty),
            "off" | "blocks" => Ok(Graphics::Off),
            _ => Err(format!("expected kitty or off, got `{s}`")),
        }
    }
}

/// The new-best effect on the results screen. In the config a word, or a
/// bool from before there was a choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "PbEffectValue", into = "PbEffectValue")]
pub enum PbEffect {
    Off,
    Confetti,
    Trophy,
    #[default]
    Both,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum PbEffectValue {
    Flag(bool),
    Name(String),
}

impl TryFrom<PbEffectValue> for PbEffect {
    type Error = String;
    fn try_from(v: PbEffectValue) -> Result<Self, String> {
        match v {
            PbEffectValue::Flag(true) => Ok(PbEffect::Both),
            PbEffectValue::Flag(false) => Ok(PbEffect::Off),
            PbEffectValue::Name(s) => PbEffect::parse(&s),
        }
    }
}

impl From<PbEffect> for PbEffectValue {
    fn from(e: PbEffect) -> Self {
        PbEffectValue::Name(e.label().into())
    }
}

impl PbEffect {
    pub const ALL: [PbEffect; 4] = [
        PbEffect::Both,
        PbEffect::Confetti,
        PbEffect::Trophy,
        PbEffect::Off,
    ];

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim() {
            "both" | "on" | "true" | "yes" | "all" => Ok(PbEffect::Both),
            "confetti" => Ok(PbEffect::Confetti),
            "trophy" => Ok(PbEffect::Trophy),
            "off" | "false" | "no" | "none" => Ok(PbEffect::Off),
            _ => Err(format!("expected both, confetti, trophy or off, got `{s}`")),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PbEffect::Off => "off",
            PbEffect::Confetti => "confetti",
            PbEffect::Trophy => "trophy",
            PbEffect::Both => "both",
        }
    }

    pub fn confetti(self) -> bool {
        matches!(self, PbEffect::Confetti | PbEffect::Both)
    }

    pub fn trophy(self) -> bool {
        matches!(self, PbEffect::Trophy | PbEffect::Both)
    }
}

/// The pace caret: a ghost caret racing you through the words at a target
/// speed. Purely visual. In the config: `pace = "off"`, `"pb"`, `"last"` or
/// a number of wpm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "PaceValue", into = "PaceValue")]
pub enum Pace {
    #[default]
    Off,
    /// Your personal best for the mode and language.
    Pb,
    /// Your last result for the mode and language.
    Last,
    /// A fixed speed.
    Wpm(u16),
}

/// Fastest fixed pace.
pub const PACE_MAX: u16 = 400;

/// How `Pace` reads and writes in TOML: a word or a number.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum PaceValue {
    Wpm(u16),
    Name(String),
}

impl TryFrom<PaceValue> for Pace {
    type Error = String;
    fn try_from(v: PaceValue) -> Result<Self, String> {
        match v {
            PaceValue::Wpm(n) => Pace::parse(&n.to_string()),
            PaceValue::Name(s) => Pace::parse(&s),
        }
    }
}

impl From<Pace> for PaceValue {
    fn from(p: Pace) -> Self {
        match p {
            Pace::Wpm(n) => PaceValue::Wpm(n),
            other => PaceValue::Name(other.label()),
        }
    }
}

impl Pace {
    /// Suggestions for the palette and the profile editor.
    pub const PRESETS: [Pace; 7] = [
        Pace::Off,
        Pace::Pb,
        Pace::Last,
        Pace::Wpm(60),
        Pace::Wpm(80),
        Pace::Wpm(100),
        Pace::Wpm(120),
    ];

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim() {
            "off" | "none" | "0" => Ok(Pace::Off),
            "pb" | "best" => Ok(Pace::Pb),
            "last" => Ok(Pace::Last),
            n => match n.trim_end_matches("wpm").trim().parse::<u16>() {
                Ok(n) if (1..=PACE_MAX).contains(&n) => Ok(Pace::Wpm(n)),
                _ => Err(format!(
                    "expected off, pb, last or a wpm (1-{PACE_MAX}), got `{s}`"
                )),
            },
        }
    }

    pub fn label(self) -> String {
        match self {
            Pace::Off => "off".into(),
            Pace::Pb => "pb".into(),
            Pace::Last => "last".into(),
            Pace::Wpm(n) => n.to_string(),
        }
    }
}

/// The minimum speed: once a test is `MinWpm::GRACE_SECS` in, a wpm under
/// this fails it. `0` (written `off`) turns it off. Not in dailies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MinWpm(pub u16);

impl MinWpm {
    pub const OFF: MinWpm = MinWpm(0);
    /// Seconds before the speed is checked: the first words are too few
    /// to judge by.
    pub const GRACE_SECS: u64 = 3;
    /// Suggestions for the palette and the profile editor.
    pub const PRESETS: [MinWpm; 7] = [
        MinWpm(0),
        MinWpm(40),
        MinWpm(60),
        MinWpm(80),
        MinWpm(100),
        MinWpm(120),
        MinWpm(150),
    ];

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim() {
            "off" | "none" | "0" => Ok(MinWpm::OFF),
            n => match n.trim_end_matches("wpm").trim().parse::<u16>() {
                Ok(n) if (1..=PACE_MAX).contains(&n) => Ok(MinWpm(n)),
                _ => Err(format!("expected off or a wpm (1-{PACE_MAX}), got `{s}`")),
            },
        }
    }

    pub fn is_on(self) -> bool {
        self.0 > 0
    }

    pub fn label(self) -> String {
        if self.is_on() {
            self.0.to_string()
        } else {
            "off".into()
        }
    }
}

/// The public ttyp server and the GitHub OAuth App (device flow) every
/// build points at, so `:login` and `:daily` work out of the box. Override
/// per build with `TTYP_DEFAULT_SERVER` / `TTYP_DEFAULT_GITHUB_CLIENT_ID`
/// in the build environment; users override in their config. Set `server`
/// to an empty string in the config (or `:set server ""`) to go offline.
pub const BUILT_IN_SERVER: &str = match option_env!("TTYP_DEFAULT_SERVER") {
    Some(s) => s,
    None => "https://api-ttyp.andrewplescan.com",
};
pub const BUILT_IN_GITHUB_CLIENT_ID: &str = match option_env!("TTYP_DEFAULT_GITHUB_CLIENT_ID") {
    Some(s) => s,
    None => "Ov23li4yNGanDPbJkMSV",
};

pub const FONT_SIZE_RANGE: (u8, u8) = (1, 16);
pub const DEFAULT_FONT_SIZE: u8 = 2;
pub const WORDS_PER_LINE_RANGE: (u8, u8) = (4, 30);
pub const LINES_RANGE: (u8, u8) = (1, 10);
pub const DEFAULT_LINES: u8 = 3;
/// Most lines fullscreen fills the screen with.
const LINES_MAX_FULLSCREEN: u16 = 60;
/// The conventional word length used to turn words-per-line into columns.
pub const CHARS_PER_WORD: u16 = 6;

/// Which block characters rasterize the pixel font.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockSet {
    /// 2×3 pixels per cell (Unicode 13 "Symbols for Legacy Computing").
    Sextant,
    /// 1×2 pixels per cell (`▀ ▄ █`), available everywhere.
    Half,
}

impl BlockSet {
    pub fn pixels_per_cell(self) -> (u16, u16) {
        match self {
            BlockSet::Sextant => (2, 3),
            BlockSet::Half => (1, 2),
        }
    }
}

/// How the typing text is drawn. Size 1 is the terminal's own font; the
/// rest rasterize the 4×6 pixel font (`ui::font`) at increasing scales so
/// each step is a gentle one: glyphs are 1, 2, 3, 4 and 6 rows tall, then
/// two rows taller per size (8, 10, … 28). Fullscreen isn't limited to
/// the numbered sizes: it picks from every block set and scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontSize(Option<(BlockSet, u16)>);

/// Tallest glyph any size draws, in rows (matches the top numbered size).
const MAX_GLYPH_ROWS: u16 = 28;

impl FontSize {
    pub fn from_level(level: u8) -> Self {
        FontSize(match level.clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1) {
            1 => None,
            2 => Some((BlockSet::Sextant, 1)),
            3 => Some((BlockSet::Half, 1)),
            4 => Some((BlockSet::Sextant, 2)),
            5 => Some((BlockSet::Half, 2)),
            n => Some((BlockSet::Sextant, n as u16 - 2)),
        })
    }

    /// A block set at any scale, numbered size or not.
    pub fn blocks(set: BlockSet, scale: u16) -> Self {
        FontSize(Some((set, scale.max(1))))
    }

    pub fn is_native(self) -> bool {
        self.0.is_none()
    }

    /// Block set and pixel scale for rasterized sizes; `None` for native.
    pub fn raster(self) -> Option<(BlockSet, u16)> {
        self.0
    }

    /// The terminal font plus every block set at every scale up to
    /// `MAX_GLYPH_ROWS`, numbered or not.
    fn all() -> impl Iterator<Item = FontSize> {
        let scales = |set: BlockSet| {
            (1..)
                .map(move |s| FontSize(Some((set, s))))
                .take_while(|f| f.cell_dims().1 <= MAX_GLYPH_ROWS)
        };
        std::iter::once(FontSize(None))
            .chain(scales(BlockSet::Sextant))
            .chain(scales(BlockSet::Half))
    }

    /// Rows between the tops of consecutive lines: a gap row for big fonts.
    pub fn line_stride(self) -> u16 {
        let (_, gh) = self.cell_dims();
        if gh > 1 { gh + 1 } else { 1 }
    }

    /// Rows a box of `lines` lines needs.
    pub fn box_height(self, lines: u8) -> u16 {
        let (_, gh) = self.cell_dims();
        let stride = self.line_stride();
        lines.max(1) as u16 * stride - (stride - gh)
    }

    /// How many lines of this size fit in `rows`.
    pub fn lines_in(self, rows: u16) -> u16 {
        let (_, gh) = self.cell_dims();
        let stride = self.line_stride();
        (rows + stride - gh) / stride
    }

    /// Fullscreen sizing: the largest size (tallest, then widest) at which
    /// `chars` characters of text fit in `cols` × `rows`, and how many lines
    /// fill the height at that size. `glyph_cols` is how many columns a
    /// character takes at a size. Falls back to the terminal font.
    pub fn fit(
        cols: u16,
        rows: u16,
        chars: u16,
        glyph_cols: impl Fn(FontSize) -> f32,
    ) -> (FontSize, u8) {
        // Wrapping on word boundaries leaves roughly a word's worth of
        // space at the end of each line.
        const WRAP_SLACK: f32 = 5.0;
        let lines = |f: FontSize| f.lines_in(rows).min(LINES_MAX_FULLSCREEN);
        let capacity = |f: FontSize| {
            let per_line = (cols as f32 / glyph_cols(f)).floor() - WRAP_SLACK;
            per_line.max(0.0) * lines(f) as f32
        };
        let font = Self::all()
            .filter(|f| lines(*f) >= 1 && capacity(*f) >= chars as f32)
            .max_by_key(|f| {
                let (w, h) = f.cell_dims();
                (h, w)
            })
            .unwrap_or(FontSize(None));
        (font, lines(font).max(1) as u8)
    }

    /// (columns, rows) one glyph occupies.
    pub fn cell_dims(self) -> (u16, u16) {
        match self.raster() {
            None => (1, 1),
            Some((set, scale)) => {
                let (pw, ph) = set.pixels_per_cell();
                (4 * scale / pw, 6 * scale / ph)
            }
        }
    }
}

impl Config {
    /// The server to talk to; `None` when `server = ""` (fully offline).
    pub fn server_url(&self) -> Option<&str> {
        self.server
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// The catalogue to fetch from, `None` when it's turned off.
    pub fn catalog_source(&self) -> Option<&str> {
        match self.catalog.as_deref() {
            None => Some(crate::catalog::BUILT_IN_CATALOG),
            Some(s) if s.trim().is_empty() => None,
            Some(s) => Some(s.trim()),
        }
    }

    pub fn font_size(&self) -> FontSize {
        FontSize::from_level(self.font_size)
    }

    pub fn set_font_size(&mut self, level: u8) {
        self.font_size = level.clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1);
    }

    pub fn set_words_per_line(&mut self, n: u8) {
        self.words_per_line = n.clamp(WORDS_PER_LINE_RANGE.0, WORDS_PER_LINE_RANGE.1);
    }

    pub fn set_lines(&mut self, n: u8) {
        self.lines = n.clamp(LINES_RANGE.0, LINES_RANGE.1);
    }

    /// Characters a line should hold: the word-count target × 6.
    pub fn line_chars(&self) -> u16 {
        self.words_per_line as u16 * CHARS_PER_WORD
    }

    /// Width of the typing box in terminal columns.
    pub fn typing_width(&self) -> u16 {
        let (gw, _) = self.font_size().cell_dims();
        self.words_per_line as u16 * CHARS_PER_WORD * gw
    }

    /// Width of every other screen: at least room for the results row.
    pub fn content_width(&self) -> u16 {
        (self.words_per_line as u16 * CHARS_PER_WORD).max(80)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "default".into(),
            language: "english".into(),
            mode: Mode::Time(30),
            punctuation: false,
            numbers: false,
            font_size: DEFAULT_FONT_SIZE,
            words_per_line: 13,
            lines: DEFAULT_LINES,
            zen: false,
            fullscreen: false,
            font: String::new(),
            graphics: Graphics::Kitty,
            results: ResultsConfig::default(),
            profiles: Vec::new(),
            server: Some(BUILT_IN_SERVER.to_string()),
            github_client_id: Some(BUILT_IN_GITHUB_CLIENT_ID.to_string()),
            catalog: None,
            daily_lock: true,
            splash: true,
            update_check: true,
            pb_effect: PbEffect::Both,
            pace: Pace::Off,
            sudden_death: false,
            min_wpm: MinWpm::OFF,
            keyboard: Keyboard::Qwerty,
            hud: Hud::default(),
            trim_syntax: false,
            system_fonts: false,
            custom: String::new(),
            modules: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Load from `path`; a missing file yields the defaults.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        Self::load_with_text(path, &mut Vec::new()).map(|(c, _)| c)
    }

    /// `load`, plus whether the file exists and already names `server`
    /// (so built-in defaults can be written into it once).
    ///
    /// Values out of range are brought into range (`normalize`); each one
    /// changed is pushed onto `warnings`.
    pub fn load_with_text(
        path: &Path,
        warnings: &mut Vec<String>,
    ) -> Result<(Self, bool), ConfigError> {
        match fs::read_to_string(path) {
            Ok(text) => parse_with_unknown::<Self>(&text)
                .map(|(mut c, unknown)| {
                    // The file name, not the whole path: a notice is one line.
                    let name = path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    // Kept by `save` (see `edit::merge_toml`), but said at
                    // every start so a typo gets fixed.
                    warnings.extend(unknown.into_iter().map(|key| {
                        format!(
                            "{name}: unknown setting `{key}` (kept; a typo, or from a newer ttyp?)"
                        )
                    }));
                    warnings.extend(c.normalize().into_iter().map(|w| format!("{name}: {w}")));
                    (c, text.contains("server"))
                })
                .map_err(|source| ConfigError::Parse {
                    path: path.to_path_buf(),
                    source,
                }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Self::default(), false)),
            Err(source) => Err(ConfigError::Read {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    /// Bring every ranged setting into its range, the way the commands
    /// would have: a hand-edited `words = 0` or `font_size = 0` would
    /// otherwise crash the typing screen or the slider. Returns one line
    /// per value it changed.
    pub fn normalize(&mut self) -> Vec<String> {
        let mut changed = Vec::new();
        let value = self.mode.value();
        if value == 0 {
            self.mode = match self.mode {
                Mode::Time(_) => Mode::Time(1),
                Mode::Words(_) => Mode::Words(1),
            };
            changed.push(format!("{} 0 is too low, using 1", self.mode.kind()));
        }
        clamp_setting(
            &mut self.font_size,
            FONT_SIZE_RANGE,
            "font_size",
            &mut changed,
        );
        clamp_setting(
            &mut self.words_per_line,
            WORDS_PER_LINE_RANGE,
            "words_per_line",
            &mut changed,
        );
        clamp_setting(&mut self.lines, LINES_RANGE, "lines", &mut changed);
        // `min_wpm = 0` means off; above that it runs up to `PACE_MAX`.
        clamp_setting(&mut self.min_wpm.0, (0, PACE_MAX), "min_wpm", &mut changed);
        changed
    }

    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    /// Write the config to `path`. An existing file is edited in place
    /// (`merge_toml`): settings this version doesn't know, and comments,
    /// stay as they were.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        let old = fs::read_to_string(path).ok();
        let text = merge_toml(old.as_deref(), self)?;
        write_atomic(path, text).map_err(|source| ConfigError::Write {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Generic `:set key value` escape hatch. Returns an error message for the
    /// user on unknown keys or unparsable values.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let parse_bool = |v: &str| match v {
            "true" | "on" | "yes" | "1" => Ok(true),
            "false" | "off" | "no" | "0" => Ok(false),
            _ => Err(format!("expected on/off, got `{v}`")),
        };
        match key {
            "theme" => self.theme = value.to_string(),
            "language" | "lang" => self.language = value.to_string(),
            "punctuation" => self.punctuation = parse_bool(value)?,
            "numbers" => self.numbers = parse_bool(value)?,
            "zen" => self.zen = parse_bool(value)?,
            "daily_lock" => self.daily_lock = parse_bool(value)?,
            "splash" => self.splash = parse_bool(value)?,
            "update_check" | "updatecheck" => self.update_check = parse_bool(value)?,
            "pb_effect" | "pbeffect" | "celebrate" => self.pb_effect = PbEffect::parse(value)?,
            "pace" => self.pace = Pace::parse(value)?,
            "custom" => {
                self.custom = match value {
                    "off" | "\"\"" => String::new(),
                    v => v.to_string(),
                };
            }
            "sudden_death" | "suddendeath" => self.sudden_death = parse_bool(value)?,
            "min_wpm" | "minwpm" => self.min_wpm = MinWpm::parse(value)?,
            "keyboard" | "layout" => self.keyboard = Keyboard::parse(value)?,
            "hud" => self.hud = Hud::parse(value)?,
            "trim_syntax" | "trimsyntax" | "trim" => self.trim_syntax = parse_bool(value)?,
            "system_fonts" | "systemfonts" => self.system_fonts = parse_bool(value)?,
            "fullscreen" | "full" => self.fullscreen = parse_bool(value)?,
            "lines" => self.set_lines(parse_range(value, LINES_RANGE)?),
            "font" => self.font = value.to_string(),
            "graphics" => self.graphics = Graphics::parse(value)?,
            // Empty (`off` or `""` on the command line) means offline, and is
            // kept so the config file remembers it.
            "server" => {
                self.server = Some(match value {
                    "off" | "\"\"" => String::new(),
                    v => v.to_string(),
                });
            }
            // `off` (or `""`) is the way to type an empty value.
            "catalog" => {
                self.catalog = Some(match value {
                    "off" | "\"\"" => String::new(),
                    v => v.to_string(),
                });
            }
            "github_client_id" => {
                self.github_client_id = Some(value.to_string()).filter(|v| !v.is_empty());
            }
            "font_size" | "fontsize" => {
                self.set_font_size(parse_range(value, FONT_SIZE_RANGE)?);
            }
            "words_per_line" | "wpl" => {
                self.set_words_per_line(parse_range(value, WORDS_PER_LINE_RANGE)?);
            }
            "time" => {
                self.mode = Mode::Time(
                    value
                        .parse()
                        .map_err(|_| format!("bad seconds `{value}`"))?,
                )
            }
            "words" => {
                self.mode = Mode::Words(value.parse().map_err(|_| format!("bad count `{value}`"))?)
            }
            k if k.starts_with("results.") => {
                let section = &k["results.".len()..];
                if !self.results.set(section, parse_bool(value)?) {
                    return Err(format!("unknown results section `{section}`"));
                }
            }
            _ => return Err(format!("unknown setting `{key}`")),
        }
        Ok(())
    }
}

/// Clamp `value` into `range` (inclusive), noting the change in `changed`.
pub fn clamp_setting<T: Copy + Ord + std::fmt::Display>(
    value: &mut T,
    (lo, hi): (T, T),
    name: &str,
    changed: &mut Vec<String>,
) {
    let clamped = (*value).clamp(lo, hi);
    if clamped != *value {
        changed.push(format!(
            "{name} = {} is out of range ({lo}-{hi}), using {clamped}",
            *value
        ));
        *value = clamped;
    }
}

/// Parse an integer and check it lies in `range` (inclusive).
pub fn parse_range(value: &str, range: (u8, u8)) -> Result<u8, String> {
    let n: u8 = value
        .parse()
        .map_err(|_| format!("expected a number {}-{}, got `{value}`", range.0, range.1))?;
    if n < range.0 || n > range.1 {
        return Err(format!("must be between {} and {}", range.0, range.1));
    }
    Ok(n)
}

/// Filesystem locations. Everything lives under the XDG dirs for `ttyp`.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config_file: PathBuf,
    pub themes_dir: PathBuf,
    pub languages_dir: PathBuf,
    pub fonts_dir: PathBuf,
    pub profiles_dir: PathBuf,
    pub history_file: PathBuf,
    /// The ttyp server token from `:login` (mode 0600).
    pub token_file: PathBuf,
    /// Daily results that couldn't be submitted, retried on the next start.
    pub queue_dir: PathBuf,
    /// When each profile was last opened, to order the follow list.
    pub views_file: PathBuf,
    /// Custom word sets, one TOML file each.
    pub custom_dir: PathBuf,
    /// Words missed per language, for `:pm`.
    pub missed_words_file: PathBuf,
    /// The configs last agreed with the server, and their revision.
    pub sync_file: PathBuf,
    /// The account's personal bests from every machine, as last fetched.
    pub bests_file: PathBuf,
    /// The latest release as last checked (`crate::update`).
    pub update_file: PathBuf,
    /// Errors and warnings (`crate::errlog`).
    pub log_file: PathBuf,
    /// Catalogue fonts downloaded only to preview them on the install
    /// screen (`catalog::install_font` layout).
    pub font_previews_dir: PathBuf,
}

impl Paths {
    pub fn discover() -> Self {
        let dirs = ProjectDirs::from("", "", "ttyp");
        let (config_dir, data_dir) = match &dirs {
            Some(d) => (d.config_dir().to_path_buf(), d.data_dir().to_path_buf()),
            None => (PathBuf::from(".ttyp"), PathBuf::from(".ttyp")),
        };
        Self::from_dirs(&config_dir, &data_dir)
    }

    pub fn from_dirs(config_dir: &Path, data_dir: &Path) -> Self {
        Self {
            config_file: config_dir.join("config.toml"),
            themes_dir: config_dir.join("themes"),
            languages_dir: config_dir.join("languages"),
            fonts_dir: config_dir.join("fonts"),
            profiles_dir: config_dir.join("profiles"),
            history_file: data_dir.join("history.jsonl"),
            token_file: data_dir.join("token"),
            queue_dir: data_dir.join("queue"),
            views_file: data_dir.join("profile_views.json"),
            custom_dir: config_dir.join("custom"),
            missed_words_file: data_dir.join("missed_words.json"),
            sync_file: data_dir.join("sync.json"),
            bests_file: data_dir.join("bests.json"),
            update_file: data_dir.join("update.json"),
            log_file: data_dir.join("ttyp.log"),
            font_previews_dir: data_dir.join("font-previews"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_brings_hand_edited_values_into_range() {
        let mut c = Config::parse(
            "font_size = 0\nwords_per_line = 99\nlines = 0\nmin_wpm = 9999\n[mode]\nwords = 0",
        )
        .unwrap();
        let changed = c.normalize();
        assert_eq!(changed.len(), 5, "{changed:?}");
        assert_eq!(c.mode, Mode::Words(1));
        assert_eq!(c.font_size, FONT_SIZE_RANGE.0);
        assert_eq!(c.words_per_line, WORDS_PER_LINE_RANGE.1);
        assert_eq!(c.lines, LINES_RANGE.0);
        assert_eq!(c.min_wpm, MinWpm(PACE_MAX));
        let mut c = Config::parse("[mode]\ntime = 0").unwrap();
        assert_eq!(c.normalize().len(), 1);
        assert_eq!(c.mode, Mode::Time(1));
        assert!(Config::default().normalize().is_empty());
    }

    #[test]
    fn load_normalizes_and_warns() {
        let dir = std::env::temp_dir().join(format!("ttyp-config-norm-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, "font_size = 0\n").unwrap();
        let mut warnings = Vec::new();
        let (c, _) = Config::load_with_text(&path, &mut warnings).unwrap();
        assert_eq!(c.font_size, 1);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("font_size"), "{warnings:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unknown_settings_warn_and_survive_a_save() {
        let dir = std::env::temp_dir().join(format!("ttyp-config-unknown-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let text = "# shared between machines\ntheme = \"nord\" # dark\nfontsize = 4\ncelebrate = false\n\n[results]\nchart = false\nsparkline = true # newer ttyp\n";
        fs::write(&path, text).unwrap();
        let mut warnings = Vec::new();
        let (mut c, _) = Config::load_with_text(&path, &mut warnings).unwrap();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[0].contains("unknown setting `fontsize`") && warnings[0].contains("kept"),
            "{warnings:?}"
        );
        assert!(warnings[1].contains("`results.sparkline`"), "{warnings:?}");
        assert_eq!(c.pb_effect, PbEffect::Off);

        c.theme = "light".into();
        c.save(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        for kept in [
            "# shared between machines\n",
            "theme = \"light\" # dark\n",
            "fontsize = 4\n",
            "sparkline = true # newer ttyp\n",
            "chart = false\n",
        ] {
            assert!(saved.contains(kept), "{kept:?} in\n{saved}");
        }
        // The old name for `pb_effect` is replaced, not doubled.
        assert!(!saved.contains("celebrate"), "{saved}");
        assert!(saved.contains("pb_effect = \"off\""), "{saved}");
        let mut again = Vec::new();
        let (back, _) = Config::load_with_text(&path, &mut again).unwrap();
        assert_eq!(back, c);
        assert_eq!(again, warnings, "still there, still said");

        // A file that doesn't parse is written whole.
        fs::write(&path, "theme = ").unwrap();
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn online_defaults_are_set() {
        let c = Config::default();
        assert!(
            c.server
                .as_deref()
                .is_some_and(|s| s.starts_with("https://"))
        );
        assert!(c.github_client_id.is_some());
        let mut c = Config::default();
        c.set("server", "off").unwrap();
        assert_eq!(c.server_url(), None, "empty server means offline");
    }

    #[test]
    fn offline_survives_a_save() {
        // `server = ""` used to be dropped on the first save, and the next
        // start wrote the built-in server back in.
        let c = Config::parse("server = \"\"\n").unwrap();
        assert_eq!(c.server_url(), None);
        let saved = toml::to_string_pretty(&c).unwrap();
        assert!(saved.contains("server = \"\""), "{saved}");
        assert_eq!(Config::parse(&saved).unwrap().server_url(), None);
        assert!(Config::default().server_url().is_some());
    }

    #[test]
    fn font_size_ladder_is_gentle() {
        let rows: Vec<u16> = (1..=5)
            .map(|l| FontSize::from_level(l).cell_dims().1)
            .collect();
        assert_eq!(rows, vec![1, 2, 3, 4, 6]);
        let big: Vec<u16> = (5..=FONT_SIZE_RANGE.1)
            .map(|l| FontSize::from_level(l).cell_dims().1)
            .collect();
        assert!(big.windows(2).all(|w| w[1] > w[0]), "{big:?}");
        assert_eq!(FontSize::from_level(16).cell_dims(), (28, 28));
        assert_eq!(FontSize::from_level(2).cell_dims(), (2, 2));
        assert_eq!(FontSize::from_level(5).cell_dims(), (8, 6));
    }

    #[test]
    fn fullscreen_fit_fills_the_screen() {
        let blocks = |f: FontSize| f.cell_dims().0 as f32;
        // 160×44 with 13 words × 3 lines (234 chars): 6×6 glyphs hold only
        // 21×6 = 126, 4×4 hold 34×8 = 272 — so 4×4 across 8 lines.
        let (f, lines) = FontSize::fit(158, 43, 234, blocks);
        assert_eq!((f.cell_dims(), lines), ((4, 4), 8));
        assert!(f.box_height(lines) <= 43);
        // Less text → bigger glyphs.
        let (big, _) = FontSize::fit(158, 43, 60, blocks);
        assert!(big.cell_dims().1 > 4);
        // Nothing fits: terminal font, one line minimum.
        let (f, lines) = FontSize::fit(20, 1, 500, blocks);
        assert!(f.is_native());
        assert_eq!(lines, 1);
    }

    #[test]
    fn empty_file_is_default() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn partial_file_fills_defaults() {
        let c =
            Config::parse("theme = \"nord\"\nmode = { words = 25 }\n[results]\nchart = false\n")
                .unwrap();
        assert_eq!(c.theme, "nord");
        assert_eq!(c.mode, Mode::Words(25));
        assert!(!c.results.chart);
        assert!(c.results.raw);
        assert_eq!(c.language, "english");
    }

    #[test]
    fn graphics_defaults_to_kitty_and_reads_old_auto() {
        assert_eq!(Config::default().graphics, Graphics::Kitty);
        let c = Config::parse("graphics = \"auto\"").unwrap();
        assert_eq!(c.graphics, Graphics::Kitty);
        let c = Config::parse("graphics = \"off\"").unwrap();
        assert_eq!(c.graphics, Graphics::Off);
        assert!(
            toml::to_string(&Config::default())
                .unwrap()
                .contains("graphics = \"kitty\"")
        );
    }

    #[test]
    fn roundtrip() {
        let c = Config {
            punctuation: true,
            mode: Mode::Time(60),
            ..Default::default()
        };
        let text = toml::to_string_pretty(&c).unwrap();
        assert_eq!(Config::parse(&text).unwrap(), c);
    }

    #[test]
    fn set_generic() {
        let mut c = Config::default();
        c.set("results.chart", "off").unwrap();
        assert!(!c.results.chart);
        c.set("time", "15").unwrap();
        assert_eq!(c.mode, Mode::Time(15));
        assert!(c.set("bogus", "1").is_err());
        c.set("wpl", "10").unwrap();
        c.set("fontsize", "1").unwrap();
        assert_eq!(c.typing_width(), 60);
        c.set("fontsize", "3").unwrap();
        assert_eq!(c.typing_width(), 240);
        assert!(c.set("fontsize", "17").is_err());
        assert!(c.set("wpl", "2").is_err());
        c.set("lines", "5").unwrap();
        assert_eq!(c.lines, 5);
        assert!(c.set("lines", "0").is_err());
        c.set("fullscreen", "on").unwrap();
        assert!(c.fullscreen);
        assert!(c.set("numbers", "maybe").is_err());
        c.set("graphics", "off").unwrap();
        assert_eq!(c.graphics, Graphics::Off);
        assert!(
            c.catalog_source()
                .is_some_and(|s| s.starts_with("https://"))
        );
        c.set("catalog", "/tmp/cat").unwrap();
        assert_eq!(c.catalog_source(), Some("/tmp/cat"));
        c.set("catalog", "off").unwrap();
        assert_eq!(c.catalog_source(), None);
        assert!(Config::default().daily_lock, "on by default");
        c.set("daily_lock", "off").unwrap();
        assert!(!c.daily_lock);
        assert!(Config::default().splash, "on by default");
        c.set("splash", "off").unwrap();
        assert!(!c.splash);
        assert!(c.set("splash", "later").is_err());
        // Older config files without the key keep the landing screen.
        assert!(Config::parse("theme = \"default\"").unwrap().splash);
        assert!(c.set("graphics", "sixel").is_err());
    }

    #[test]
    fn pace_reads_words_and_numbers() {
        assert_eq!(Config::default().pace, Pace::Off);
        for (text, pace) in [
            ("pace = \"pb\"", Pace::Pb),
            ("pace = \"last\"", Pace::Last),
            ("pace = \"off\"", Pace::Off),
            ("pace = 87", Pace::Wpm(87)),
            ("pace = \"95\"", Pace::Wpm(95)),
        ] {
            let c = Config::parse(text).unwrap();
            assert_eq!(c.pace, pace, "{text}");
            // And it writes back the same way.
            let again = Config::parse(&toml::to_string(&c).unwrap()).unwrap();
            assert_eq!(again.pace, pace);
        }
        assert!(
            toml::to_string(&Config {
                pace: Pace::Wpm(87),
                ..Config::default()
            })
            .unwrap()
            .contains("pace = 87")
        );
        assert!(Config::parse("pace = \"fast\"").is_err());
        assert!(Config::parse("pace = 0").is_ok_and(|c| c.pace == Pace::Off));
        assert!(Config::parse("pace = 999").is_err());
        let mut c = Config::default();
        c.set("pace", "120").unwrap();
        assert_eq!(c.pace, Pace::Wpm(120));
        c.set("pace", "best").unwrap();
        assert_eq!(c.pace, Pace::Pb);
        assert!(c.set("pace", "-3").is_err());
        assert_eq!(Pace::parse("72wpm"), Ok(Pace::Wpm(72)));
        assert_eq!(Pace::Wpm(72).label(), "72");
    }

    #[test]
    fn pb_effect_and_keys_default_on() {
        let old = Config::parse("theme = \"default\"\n[results]\nchart = false\n").unwrap();
        assert!(
            old.pb_effect == PbEffect::Both && old.results.keys,
            "older files get them"
        );
        let off = Config::parse("celebrate = false\n").unwrap();
        assert_eq!(off.pb_effect, PbEffect::Off, "the old bool still reads");
        let on = Config::parse("celebrate = true\n").unwrap();
        assert_eq!(on.pb_effect, PbEffect::Both);
        let trophy = Config::parse("pb_effect = \"trophy\"\n").unwrap();
        assert_eq!(trophy.pb_effect, PbEffect::Trophy);
        let text = toml::to_string_pretty(&trophy).unwrap();
        assert!(text.contains("pb_effect = \"trophy\""), "{text}");
        let mut c = Config::default();
        c.set("celebrate", "off").unwrap();
        assert_eq!(c.pb_effect, PbEffect::Off);
        c.set("pb_effect", "confetti").unwrap();
        assert!(c.pb_effect.confetti() && !c.pb_effect.trophy());
        c.set("results.keys", "off").unwrap();
        assert!(!c.results.keys);
        assert_eq!(c.results.get("keys"), Some(false));
        assert!(ResultsConfig::SECTIONS.contains(&"keys"));
    }
}
