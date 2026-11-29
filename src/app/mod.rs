//! Application state and event loop.

pub mod action;
#[cfg(test)]
mod bench;
mod board;
mod catalog;
pub mod celebrate;
mod custom;
mod difficulty;
mod hud;
pub mod idle;
pub mod input;
pub mod misses;
mod modules;
mod online;
pub mod pace;
mod players;
pub mod practice;
mod profiles;
pub mod splash;
mod sync;
#[cfg(test)]
mod tests;
mod update;
mod user;
#[cfg(target_os = "macos")]
mod utheme;

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::DefaultTerminal;
use ratatui::layout::Rect;

use crate::catalog::module_menu::ModuleMenu;
use crate::catalog::{CatalogMenu, Fetcher, ModuleRegistry};
use crate::command::{self, Command, CommandLine, Completions, PracticeArg};
use crate::config::{Config, HudItem, Pace, Paths};
use crate::config::{FONT_SIZE_RANGE, FontSize, LINES_RANGE, WORDS_PER_LINE_RANGE};
use crate::custom::CustomStore;
use crate::custom::menu::{CustomEditor, CustomMenu};
use crate::errlog;
use crate::gfx::{self, Gfx};
use crate::language::LanguageRegistry;
use crate::online::{BoardView, Follows, Online, PlayersTab, PlayersView, UserView};
use crate::profile::{ProfileMenu, ProfileRegistry};
use crate::stats::{Activity, LocalJsonlStore, StatsStore, Summary, TestRecord};
use crate::test::{Metrics, Mode, Modifiers, RandomGenerator, Status, TestEngine};
use crate::theme::{Theme, ThemeRegistry};
use crate::ui;
use crate::ui::style::content_column;
use crate::ui::widgets::Selection;
use action::{Action, ListMove};
use celebrate::Celebration;
use idle::Screensaver;
use input::InputContext;
use misses::{MissedRange, Misses};
use splash::Splash;
use ttyp_core::api::{Daily, ResultDetail, SubmitResponse};

/// The error log's file name, for notices that point at it.
fn log_name() -> String {
    let Some(path) = errlog::path() else {
        return "ttyp.log".into();
    };
    // `~/…` keeps the notice short.
    match std::env::var_os("HOME").and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// How long a transient notice stays on the bottom line.
const NOTICE_TTL: Duration = Duration::from_millis(2500);
/// Redraw cadence while a timed test is running.
const TIMER_TICK: Duration = Duration::from_millis(100);
/// How often the event loop checks for network replies while one is due.
const REMOTE_POLL: Duration = Duration::from_millis(50);
/// Input events handled before drawing, at most, when they arrive faster
/// than frames: a flood still shows progress.
const MAX_EVENTS_PER_FRAME: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Typing,
    Results,
    Stats,
    /// `:missed`: missed keys across the history.
    Missed,
    Help,
    Profiles,
    /// `:install`: languages and themes from the catalogue.
    Catalog,
    Login,
    Leaderboard,
    /// One run's chart, opened from the leaderboard or a profile.
    Graph,
    /// A player's profile.
    User,
    /// `:search` and `:follow`: finding players and the ones you follow.
    Players,
    /// The landing screen played on start (`splash = true`).
    Splash,
    /// A language's modules as a checklist (download or mix in).
    Modules,
    /// `:hud`: the live readouts above the words.
    Hud,
    /// Custom word sets: yours and shared ones (the install screen's
    /// custom tab).
    Custom,
    /// Making or changing a custom set.
    CustomEdit,
}

/// Which config value a slider edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderTarget {
    FontSize,
    WordsPerLine,
    Lines,
}

impl SliderTarget {
    pub fn label(self) -> &'static str {
        match self {
            SliderTarget::FontSize => "font size",
            SliderTarget::WordsPerLine => "words per line",
            SliderTarget::Lines => "lines",
        }
    }

    pub fn range(self) -> (u8, u8) {
        match self {
            SliderTarget::FontSize => FONT_SIZE_RANGE,
            SliderTarget::WordsPerLine => WORDS_PER_LINE_RANGE,
            SliderTarget::Lines => LINES_RANGE,
        }
    }
}

/// An open bottom-line slider. Changes apply live; Esc restores `original`.
#[derive(Debug, Clone, Copy)]
pub struct Slider {
    pub target: SliderTarget,
    pub value: u8,
    pub original: u8,
}

impl Slider {
    pub fn min(&self) -> u8 {
        self.target.range().0
    }
    pub fn max(&self) -> u8 {
        self.target.range().1
    }
}

/// Everything the results screen needs about the last finished test.
pub struct Outcome {
    pub metrics: Metrics,
    pub record: TestRecord,
    pub is_pb: bool,
    /// Set when the run was a daily: how the submission is going.
    pub daily: Option<DailyOutcome>,
    /// The keys this run went wrong on, for the keyboard heatmap.
    pub misses: Misses,
    /// The new-best confetti (`pb_effect` both or confetti), while it plays.
    pub celebration: Option<Celebration>,
}

impl Outcome {
    /// The confetti is still in the air at `now`.
    pub fn celebrating_at(&self, now: Instant) -> bool {
        self.celebration
            .as_ref()
            .is_some_and(|c| !c.is_done_at(now))
    }
}

pub struct DailyOutcome {
    pub daily_id: i64,
    pub status: DailyStatus,
}

/// Whether the server knows the current daily run has begun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DailyStart {
    /// Not begun, or begun without a login.
    None,
    Pending {
        daily_id: i64,
    },
    Started {
        daily_id: i64,
        start_id: i64,
    },
}

pub enum DailyStatus {
    Submitting,
    Ranked(SubmitResponse),
    /// Saved in the data dir, retried on the next start.
    Queued,
    Failed(String),
}

pub struct App {
    pub config: Config,
    pub paths: Paths,
    pub themes: ThemeRegistry,
    pub languages: LanguageRegistry,
    pub profiles: ProfileRegistry,
    pub profile_menu: ProfileMenu,
    pub catalog_menu: CatalogMenu,
    /// Installed language modules (`catalog::modules`).
    pub modules: ModuleRegistry,
    /// A newer release, for the landing screen's notice.
    pub update: Option<crate::update::Update>,
    /// How this install upgrades (`update::how_to_upgrade`).
    pub upgrade_hint: &'static str,
    update_checker: Option<crate::update::Checker>,
    /// The cursor on the `:hud` screen.
    pub hud_selection: Selection,
    /// The modules checklist (`Screen::Modules`).
    pub module_menu: ModuleMenu,
    /// Module downloads in flight: (language, module).
    module_downloads: Vec<(String, String)>,
    /// A language being installed from the modules checklist: switching to
    /// it once it's in doesn't ask again.
    modules_chosen_for: Option<String>,
    /// Catalogue files being refetched because they changed upstream
    /// (`language` or `language/module`), so they say "updated".
    catalog_updates: Vec<String>,
    /// Fonts fetched (or being fetched, or that failed) for a preview on
    /// the install screen, so each is asked for once a run.
    font_previews: std::collections::HashSet<String>,
    /// Present unless `catalog` is turned off in the config.
    fetcher: Option<Fetcher>,
    pub engine: TestEngine,
    pub outcome: Option<Outcome>,
    pub stats: Box<dyn StatsStore>,
    /// Totals for the stats screen (built when it opens).
    pub summary: Summary,
    /// Calendar, streaks and trend for the stats screen (built when it opens).
    pub activity: Activity,
    /// How far back the missed-keys screen looks.
    pub missed_range: MissedRange,
    /// The misses in `missed_range` (added up when the screen opens or the
    /// range changes; drawn on whichever keyboard is configured).
    pub missed: Misses,
    pub screen: Screen,
    pub cmdline: CommandLine,
    pub cmd_open: bool,
    pub slider: Option<Slider>,
    pub completions: Completions,
    pub notice: Option<(String, Instant)>,
    pub scroll: usize,
    /// The selected run on the history screen (newest first).
    pub history: Selection,
    /// The landing screen's intro, while it's showing.
    pub splash: Option<Splash>,
    /// The landing screen's screensaver.
    pub idle: Screensaver,
    /// The last key anywhere, for the go-home timeout (`idle::HOME_AFTER`).
    last_input: Instant,
    pub should_quit: bool,
    pub gfx: Gfx,
    /// Present only when `server` is configured.
    pub online: Option<Online>,
    /// The GitHub device code and URL to show while `:login` waits.
    pub login_prompt: Option<(String, String)>,
    /// The daily being typed, if the current test is one.
    pub daily: Option<Daily>,
    /// `:daily` waiting for today's list: (language, mode).
    pending_daily: Option<(String, Mode)>,
    /// The server's record that the current daily run began.
    daily_start: DailyStart,
    /// A finished daily run waiting for its start to be confirmed:
    /// (request, date).
    held_submission: Option<(ttyp_core::api::SubmitRequest, String)>,
    /// The leaderboard screen, while open.
    pub board: Option<BoardView>,
    /// The run shown on the graph screen.
    pub graph: Option<ResultDetail>,
    /// Where the graph was opened from.
    graph_from: Screen,
    /// The profile screen, while open.
    pub user: Option<UserView>,
    /// Where the profile was opened from.
    user_from: Screen,
    /// `:user` with no name: show ours once the account says who we are.
    own_profile_pending: bool,
    /// The players screen, while open.
    pub players: Option<PlayersView>,
    /// Where the players screen was opened from.
    players_from: Screen,
    /// Who we follow (when logged in), most recently viewed first.
    pub follows: Follows,
    /// The leaderboard was last switched to only the players we follow.
    board_following: bool,
    /// The configs last agreed with the account (`None` before the first
    /// sync, or logged out).
    synced: Option<crate::online::sync::Synced>,
    /// Fetched configs waiting for the test to end before they apply.
    pending_configs: Option<ttyp_core::sync::ConfigSync>,
    /// A config fetch or push is out.
    config_sync_busy: bool,
    last_config_pull: Option<Instant>,
    /// The account's bests from every machine.
    pub bests: crate::online::sync::Bests,
    /// Custom word sets on this machine.
    pub customs: CustomStore,
    pub custom_menu: CustomMenu,
    /// The custom set editor, while open.
    pub custom_editor: Option<CustomEditor>,
    /// Words missed per language (`:pm` practises them).
    pub missed_words: crate::stats::missed_words::MissedWords,
    /// This test's missed words, (language, word), not yet saved.
    missed_now: Vec<(String, String)>,
    /// `:pm`: practising the top this-many missed words.
    pub practice: Option<usize>,
    /// Why the test being finished failed (sudden death, minimum speed).
    failed: Option<crate::stats::validity::Invalid>,
    /// `enter` on a row: waiting for the run to arrive.
    graph_loading: bool,
    /// Screen to return to from stats/help.
    previous_screen: Screen,
    /// A notice was raised while handling the current action.
    fresh_notice: bool,
    /// What the clock had put on screen when the last frame was drawn.
    drawn_clock: Option<ClockView>,
    /// `pace_target`'s last answer and what it was worked out from.
    pace_memo: std::cell::RefCell<Option<(PaceInputs, Option<f64>)>>,
    dirty: bool,
    /// Following utheme live (`theme = "utheme"`, macOS).
    #[cfg(target_os = "macos")]
    utheme: utheme::Live,
}

#[derive(Debug, PartialEq)]
struct PaceInputs {
    pace: Pace,
    mode: Mode,
    language: String,
    records: usize,
    synced: Option<u64>,
}

/// What time alone changes on screen: a tick that leaves it as it was
/// drawn needs no new frame.
#[derive(Debug, PartialEq)]
enum ClockView {
    /// Nothing on screen moves by itself.
    Still,
    /// The screensaver's ghost, between its keystrokes.
    Ghost(idle::GhostFrame),
    /// The typing screen's live parts.
    Typing {
        status: Status,
        hud: Vec<String>,
        pace: Option<(usize, usize)>,
    },
}

impl App {
    pub fn new(paths: Paths, theme_override: Option<String>) -> Result<Self> {
        let mut warnings = Vec::new();
        let (mut config, names_server) = Config::load_with_text(&paths.config_file, &mut warnings)
            .with_context(|| format!("loading {}", paths.config_file.display()))?;
        // `server = ""` opts out of the built-in server. It stays in the
        // config as written (see `Config::server_url`), so saving keeps it.
        config.github_client_id = config.github_client_id.take().filter(|s| !s.is_empty());
        // The built-in server is written into the config on first run, so
        // it's visible and editable rather than invisible.
        if !names_server
            && config.server.is_some()
            && let Err(e) = config.save(&paths.config_file)
        {
            warnings.push(format!("could not save config: {e}"));
        }
        let themes = ThemeRegistry::load(&paths.themes_dir, |w| warnings.push(w));
        let languages = LanguageRegistry::load(&paths.languages_dir, |w| warnings.push(w));
        let modules = ModuleRegistry::load(&paths.languages_dir, |w| warnings.push(w));
        let profiles = ProfileRegistry::load(&paths.profiles_dir, |w| warnings.push(w));
        // Profiles deleted or edited outside ttyp no longer describe the
        // config; deselect them before anything else reads the list.
        let dropped = profiles.reconcile(&mut config);
        if !dropped.is_empty() {
            warnings.push(format!(
                "config {} no longer matches your settings, deselected",
                dropped.join(", ")
            ));
            if let Err(e) = config.save(&paths.config_file) {
                warnings.push(format!("could not save config: {e}"));
            }
        }
        if let Some(t) = theme_override {
            config.theme = t;
        }
        let (store, skipped) = LocalJsonlStore::open(&paths.history_file)
            .with_context(|| format!("loading {}", paths.history_file.display()))?;
        if skipped > 0 {
            warnings.push(format!("skipped {skipped} corrupt history line(s)"));
        }
        // utheme says itself when it can't be followed (`utheme_apply`).
        #[cfg(target_os = "macos")]
        let theme_missing =
            themes.get(&config.theme).is_none() && config.theme != crate::utheme_client::THEME;
        #[cfg(not(target_os = "macos"))]
        let theme_missing = themes.get(&config.theme).is_none();
        if theme_missing {
            warnings.push(format!(
                "theme `{}` isn't installed, using default (:install)",
                config.theme
            ));
        }
        if languages.get(&config.language).is_none() {
            warnings.push(format!(
                "language `{}` isn't installed, using english (:install)",
                config.language
            ));
        }

        if config.system_fonts {
            crate::gfx::fonts::warm();
        }
        let installed_fonts = crate::gfx::fonts::installed(&paths.fonts_dir);
        let mut gfx = Gfx::disabled();
        if let Err(e) = gfx.configure_in_background(&config, &paths.fonts_dir) {
            warnings.push(e);
        }
        if let Some(why) = gfx.blocks_reason() {
            warnings.push(why.to_string());
        }
        let completions = Completions {
            themes: themes.names().map(str::to_string).collect(),
            languages: languages.names().map(str::to_string).collect(),
            font_lookup: crate::gfx::fonts::Lookup::new(&paths.fonts_dir, config.system_fonts),
            profiles: profiles.names().map(str::to_string).collect(),
            ..Default::default()
        };
        let missed_words =
            crate::stats::missed_words::MissedWords::load(&paths.missed_words_file, |w| {
                warnings.push(w)
            });
        let customs = CustomStore::load(&paths.custom_dir, |w| warnings.push(w));
        let (engine, engine_warning) = Self::build_engine(&config, &languages, &modules, &customs);
        warnings.extend(engine_warning);
        let online = Self::connect(&config, &paths, |w| warnings.push(w));
        let follows = Follows::load(&paths.views_file);
        let synced = crate::online::sync::Synced::load(&paths.sync_file);
        let bests = crate::online::sync::Bests::load(&paths.bests_file);
        let fetcher = Self::catalog_fetcher(&config);
        let splash = config.splash.then(|| Splash::new(Instant::now()));
        let mut app = Self {
            config,
            paths,
            themes,
            languages,
            profiles,
            profile_menu: ProfileMenu::default(),
            catalog_menu: CatalogMenu::with_fonts(installed_fonts),
            modules,
            module_menu: ModuleMenu::default(),
            hud_selection: Selection::wrapping(crate::config::HudItem::ALL.len()),
            update: None,
            upgrade_hint: std::env::current_exe()
                .and_then(|p| p.canonicalize())
                .map_or("", |p| crate::update::how_to_upgrade(&p)),
            update_checker: None,
            module_downloads: Vec::new(),
            modules_chosen_for: None,
            catalog_updates: Vec::new(),
            font_previews: Default::default(),
            fetcher,
            engine,
            outcome: None,
            stats: Box::new(store),
            summary: Summary::default(),
            activity: Activity::default(),
            missed_range: MissedRange::default(),
            missed: Misses::default(),
            screen: if splash.is_some() {
                Screen::Splash
            } else {
                Screen::Typing
            },
            cmdline: CommandLine::new(),
            cmd_open: false,
            slider: None,
            completions,
            notice: None,
            scroll: 0,
            history: Selection::clamped(0),
            splash,
            idle: Screensaver::new(Instant::now()),
            last_input: Instant::now(),
            should_quit: false,
            gfx,
            online,
            login_prompt: None,
            daily: None,
            pending_daily: None,
            daily_start: DailyStart::None,
            held_submission: None,
            board: None,
            graph: None,
            graph_from: Screen::Leaderboard,
            user: None,
            user_from: Screen::Typing,
            own_profile_pending: false,
            players: None,
            players_from: Screen::Typing,
            follows,
            board_following: false,
            synced,
            pending_configs: None,
            config_sync_busy: false,
            last_config_pull: None,
            bests,
            failed: None,
            customs,
            missed_words,
            missed_now: Vec::new(),
            practice: None,
            custom_menu: CustomMenu::default(),
            custom_editor: None,
            graph_loading: false,
            previous_screen: Screen::Typing,
            fresh_notice: false,
            drawn_clock: None,
            pace_memo: Default::default(),
            dirty: true,
            #[cfg(target_os = "macos")]
            utheme: Default::default(),
        };
        app.refresh_catalog_lists();
        app.refresh_custom_names();
        for w in &warnings {
            errlog::warn("startup", w.as_str());
        }
        match warnings.len() {
            0 => {}
            1 => app.notify(warnings[0].clone()),
            n => app.notify(format!(
                "{} (+{} more in {})",
                warnings[0],
                n - 1,
                log_name()
            )),
        }
        // Read before the first frame, so it never shows another theme first.
        #[cfg(target_os = "macos")]
        app.utheme_tick();
        app.install_missing();
        app.check_catalog_updates();
        app.retry_queued_submissions();
        app.fetch_follows();
        app.start_sync();
        app.start_update_check();
        Ok(app)
    }

    /// The test the config asks for. A custom set or language left with no
    /// words to type (blank words, or all of them cut by `trim_syntax`)
    /// falls back to english, with a warning to show.
    fn build_engine(
        config: &Config,
        languages: &LanguageRegistry,
        modules: &ModuleRegistry,
        customs: &CustomStore,
    ) -> (TestEngine, Option<String>) {
        let mods = Modifiers {
            punctuation: config.punctuation,
            numbers: config.numbers,
        };
        let engine = |words: Vec<String>| {
            TestEngine::new(config.mode, Box::new(RandomGenerator::new(words, mods)))
        };
        let mut warning = None;
        // A custom set replaces the language (and its modules).
        // A set with no words at all (still being written) quietly falls
        // back to the language, as it always has.
        if let Some(set) = customs.get(&config.custom).filter(|s| !s.words.is_empty()) {
            let words: Vec<String> = set
                .words
                .iter()
                .filter(|w| !w.trim().is_empty())
                .cloned()
                .collect();
            if !words.is_empty() {
                return (engine(words), None);
            }
            warning = Some(format!(
                "custom set `{}` has only blank words, using english",
                set.name
            ));
        }
        let lang = languages.get_or_default(&config.language);
        let wanted = config
            .modules
            .get(&lang.name)
            .map_or(&[][..], Vec::as_slice);
        let mixed = modules.selected(&lang.name, wanted);
        let pool = crate::catalog::modules::word_pool(lang, &mixed, config.trim_syntax);
        if warning.is_none() && !pool.is_empty() {
            return (engine(pool), None);
        }
        if warning.is_none() {
            warning = Some(format!(
                "language `{}` has no words to type{}, using english",
                lang.name,
                if config.trim_syntax {
                    " with trim_syntax on"
                } else {
                    ""
                }
            ));
        }
        let english = languages.get_or_default("english");
        let pool = crate::catalog::modules::word_pool(english, &[], false);
        (engine(pool), warning)
    }

    /// The theme to render with: a live palette preview wins over config.
    pub fn theme(&self) -> &Theme {
        if let (Screen::Profiles, ProfileMenu::Edit(e)) = (self.screen, &self.profile_menu)
            && let Some(t) = e.preview_theme().and_then(|n| self.themes.get(n))
        {
            return t;
        }
        if self.screen == Screen::Catalog
            && !self.cmd_open
            && let Some(t) = self
                .catalog_menu
                .preview_theme(&self.themes, &self.languages)
        {
            return t;
        }
        if self.cmd_open
            && let Some(name) = self.cmdline.preview_theme()
            && let Some(t) = self.themes.get(name)
        {
            return t;
        }
        #[cfg(target_os = "macos")]
        if let Some(t) = self.utheme_theme() {
            return t;
        }
        self.themes.get_or_default(&self.config.theme)
    }

    /// Whether `name` can be chosen. On macOS `utheme` always can: it
    /// follows utheme live, falling back if utheme isn't there.
    fn theme_installed(&self, name: &str) -> bool {
        #[cfg(target_os = "macos")]
        if name == crate::utheme_client::THEME {
            return true;
        }
        self.themes.get(name).is_some()
    }

    /// Max width of the content column for the screen being shown.
    pub fn screen_width(&self) -> u16 {
        match self.screen {
            // Fullscreen spans the terminal; the notice line uses the
            // regular gutter.
            Screen::Typing if self.config.fullscreen => u16::MAX,
            Screen::Typing => self.typing_width(),
            _ => self.config.content_width(),
        }
    }

    /// Width of the word box in columns. With a real font it's what the
    /// bundled reference font needs, so changing font doesn't resize the
    /// box; the words wrap to it.
    pub fn typing_width(&self) -> u16 {
        let size = self.config.font_size();
        let per_char = self
            .gfx
            .reference_cols(size)
            .unwrap_or_else(|| self.glyph_cols(size));
        let cols = self.config.line_chars() as f32 * per_char;
        cols.ceil() as u16
    }

    /// Average terminal columns one character of the typing text takes.
    pub fn glyph_cols(&self, font: FontSize) -> f32 {
        match self.gfx.metrics(font) {
            Some(m) => self.gfx.mean_advance(m.geom.px) / m.cell_w as f32,
            None => font.cell_dims().0 as f32,
        }
    }

    /// Font size, word-box column and line count for the typing screen in
    /// `area` (the screen minus the bottom line). Fullscreen leaves one
    /// column of margin each side, picks the largest size at which
    /// `words_per_line` × `lines` words still fit, and fills the height
    /// with as many lines as fit at that size.
    pub fn typing_frame(&self, area: Rect) -> (FontSize, Rect, u8) {
        if !self.config.fullscreen {
            let font = self.config.font_size();
            let col = content_column(area, self.typing_width());
            return (font, col, self.config.lines);
        }
        let col = Rect::new(
            area.x + 1,
            area.y,
            area.width.saturating_sub(2).max(1),
            area.height,
        );
        let chars = self.config.line_chars() * self.config.lines as u16;
        let (font, lines) = FontSize::fit(col.width, col.height, chars, |f| self.glyph_cols(f));
        (font, col, lines)
    }

    pub fn notify(&mut self, msg: impl Into<String>) {
        self.notice = Some((msg.into(), Instant::now()));
        self.fresh_notice = true;
        self.dirty = true;
    }

    /// Show an error as a notice and write it to the error log
    /// (`crate::errlog`) under `context`, a short tag like `font`.
    pub fn report(&mut self, context: &str, msg: impl Into<String>) {
        let msg = errlog::error(context, msg);
        self.notify(msg);
    }

    /// Add to a notice raised by the same action rather than replacing it.
    fn notify_more(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        match self.notice.as_ref().filter(|_| self.fresh_notice) {
            Some((current, _)) => self.notify(format!("{current} · {msg}")),
            None => self.notify(msg),
        }
    }

    /// Current notice text, if it hasn't expired.
    pub fn notice_text(&self) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|(_, at)| at.elapsed() < NOTICE_TTL)
            .map(|(m, _)| m.as_str())
    }

    pub fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        // The intro's clock starts with the first frame, not with loading.
        if let Some(s) = &mut self.splash {
            *s = Splash::new(Instant::now());
        }
        let result = self.event_loop(terminal);
        #[cfg(target_os = "macos")]
        self.utheme_stop();
        self.flush_missed_words();
        self.gfx.clear(terminal.backend_mut())?;
        result
    }

    fn event_loop(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        while !self.should_quit {
            self.drain_remote();
            self.drain_catalog();
            self.drain_update();
            self.sync_tick();
            #[cfg(target_os = "macos")]
            self.utheme_tick();
            self.report_font_problems();
            if self.dirty {
                self.draw(terminal)?;
                self.dirty = false;
                // Drawing may have waited for the font and found it broken;
                // the notice redraws on the next pass.
                self.report_font_problems();
            }
            let timeout = self.poll_timeout();
            // Following utheme wakes up to look for a switch; that's not a `Tick`.
            #[cfg(target_os = "macos")]
            let (timeout, utheme_wake) = self.utheme_wait(timeout);
            #[cfg(not(target_os = "macos"))]
            let utheme_wake = false;
            let ready = match timeout {
                Some(t) => event::poll(t)?,
                None => true,
            };
            if ready {
                self.handle_event(event::read()?);
                // Take whatever else is already waiting (key repeat, a
                // paste, a burst of resizes) before drawing again: one
                // frame shows them all.
                let mut taken = 1;
                while taken < MAX_EVENTS_PER_FRAME
                    && !self.should_quit
                    && event::poll(Duration::ZERO)?
                {
                    self.handle_event(event::read()?);
                    taken += 1;
                }
            } else if !utheme_wake {
                self.dispatch(Action::Tick);
            }
        }
        Ok(())
    }

    fn handle_event(&mut self, event: Event) {
        let action = match event {
            Event::Key(k) => input::map_key(k, self.input_context()),
            Event::Resize(_, _) => {
                // The terminal clears on resize, taking images with it.
                self.gfx.refresh_cell_size();
                self.gfx.invalidate();
                Action::Redraw
            }
            _ => Action::Nop,
        };
        self.dispatch(action);
    }

    /// Report a startup font that failed to load, and once each, drawn
    /// characters the font has no glyph for (they came out as boxes).
    fn report_font_problems(&mut self) {
        if let Some(e) = self.gfx.take_load_error(false) {
            self.report("font", e);
        }
        let Some((font, missing)) = self.gfx.take_missing() else {
            return;
        };
        let shown: String = missing.iter().take(12).collect();
        let more = if missing.len() > 12 { "…" } else { "" };
        self.report(
            "font",
            format!("{font} has no glyph for {shown}{more} (shown as boxes); try :font"),
        );
    }

    /// Text first, then images over it, painted as one synchronized update.
    fn draw(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        let sync = self.gfx.supported();
        if sync {
            terminal.backend_mut().write_all(gfx::kitty::SYNC_BEGIN)?;
        }
        // Taken before rendering, so a second turning over meanwhile
        // costs at most one extra frame, never a missed one.
        self.drawn_clock = self.clock_view(Instant::now());
        self.sync_font_preview();
        let mut images = Vec::new();
        terminal.draw(|f| images = ui::render(f, self))?;
        self.gfx.present(&images, terminal.backend_mut())?;
        if sync {
            let out = terminal.backend_mut();
            out.write_all(gfx::kitty::SYNC_END)?;
            out.flush()?;
        }
        Ok(())
    }

    /// Draw in the font the `:font` palette hovers, the configured one
    /// once it closes.
    /// The install screen's fonts tab previews the highlighted font the
    /// same way, fetching one that isn't installed first.
    pub(crate) fn sync_font_preview(&mut self) {
        if let Some(name) = self.font_tab_fetch() {
            self.font_previews.insert(name.clone());
            if let Some(f) = &mut self.fetcher {
                f.fetch_font_preview(name);
            }
        }
        let browsing = self.font_tab_spec();
        let hovered = self.cmdline.preview_font().filter(|_| self.cmd_open);
        match hovered.map(str::to_string).or(browsing) {
            Some(spec) => self.gfx.preview_font(Some(&spec), &self.paths.fonts_dir),
            None if self.gfx.previewing() => self.gfx.end_font_preview(),
            None => {}
        }
    }

    /// The font the install screen's fonts tab highlights, as a `font`
    /// setting: its name once installed, or its preview download's folder.
    pub fn font_tab_spec(&self) -> Option<String> {
        if self.screen != Screen::Catalog
            || self.cmd_open
            || self.catalog_menu.tab != crate::catalog::Kind::Font
        {
            return None;
        }
        let item = self.catalog_menu.selected(&self.themes, &self.languages)?;
        if item.status.is_installed() {
            return Some(item.name);
        }
        let dir = crate::catalog::font_dir(&self.paths.font_previews_dir, &item.name)?;
        dir.is_dir().then(|| dir.to_string_lossy().into_owned())
    }

    /// A highlighted catalogue font with no preview yet, not asked for.
    fn font_tab_fetch(&self) -> Option<String> {
        if self.screen != Screen::Catalog || self.cmd_open || self.fetcher.is_none() {
            return None;
        }
        let item = self.catalog_menu.selected(&self.themes, &self.languages)?;
        let wanted = self.catalog_menu.tab == crate::catalog::Kind::Font
            && item.status == crate::catalog::ItemStatus::Available
            && !self.font_previews.contains(&item.name);
        let dir = crate::catalog::font_dir(&self.paths.font_previews_dir, &item.name)?;
        (wanted && !dir.is_dir()).then_some(item.name)
    }

    /// Only wake up on a timer when something on screen is time-dependent
    /// or a network reply is expected.
    fn poll_timeout(&self) -> Option<Duration> {
        let rest = match (self.poll_timeout_rest(), self.pace_wake()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let rest = if self.home_allowed() {
            let home = idle::HOME_AFTER
                .saturating_sub(self.last_input.elapsed())
                .max(Duration::from_millis(1));
            Some(rest.map_or(home, |r| r.min(home)))
        } else {
            rest
        };
        if !self.idle_allowed() {
            return rest;
        }
        let idle = self.idle.next_change_at(Instant::now());
        Some(rest.map_or(idle, |r| r.min(idle)))
    }

    /// What time alone changes on screen at `now`; `None` while
    /// something animates, so every tick redraws.
    fn clock_view(&self, now: Instant) -> Option<ClockView> {
        match self.screen {
            Screen::Typing => {}
            Screen::Splash if !self.splash_frame().done => return None,
            Screen::Splash => {
                return match self.idle.view_at(now) {
                    None => Some(ClockView::Still),
                    Some(idle::IdleView::Typing(frame)) => Some(ClockView::Ghost(frame)),
                    // Falling letters move every frame.
                    Some(idle::IdleView::Crumbling { .. }) => None,
                };
            }
            Screen::Results if self.outcome.as_ref().is_some_and(|o| o.celebrating_at(now)) => {
                return None;
            }
            _ => return Some(ClockView::Still),
        }
        let hud = if self.config.zen || self.config.fullscreen {
            Vec::new()
        } else {
            let items = self.config.hud.items();
            items
                .iter()
                .map(|i| ui::typing::hud_text(self, *i, now))
                .collect()
        };
        Some(ClockView::Typing {
            status: self.engine.status(),
            hud,
            pace: self.pace_position_at(now),
        })
    }

    /// The landing screen is up, done with its intro and not covered by
    /// the command line: the screensaver may run.
    fn idle_allowed(&self) -> bool {
        self.screen == Screen::Splash && !self.cmd_open && self.splash_frame().done
    }

    fn poll_timeout_rest(&self) -> Option<Duration> {
        match (self.clock_wake(Instant::now()), self.poll_timeout_screen()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// When a test running on the typing screen next needs the clock. A
    /// minimum speed is checked between keys too, and live wpm falls
    /// while you pause, so those tick every `TIMER_TICK`; otherwise only
    /// a timed test's clock matters, and it turns over (and the test
    /// ends) on a whole second.
    fn clock_wake(&self, now: Instant) -> Option<Duration> {
        if self.engine.status() != Status::Running || self.screen != Screen::Typing {
            return None;
        }
        // The timer turns over once a second (below); other items that
        // move between keys (live and raw wpm) need the finer tick.
        let fine = self
            .config
            .hud
            .items()
            .iter()
            .any(|i| i.ticks() && *i != HudItem::Timer);
        if self.min_wpm_applies() || fine {
            return Some(TIMER_TICK);
        }
        if !matches!(self.engine.mode(), Mode::Time(_)) {
            return None;
        }
        let into = self.engine.elapsed_at(now).subsec_nanos();
        // Just past the second, so the clock has turned when we look.
        Some(Duration::from_nanos(u64::from(1_000_000_000 - into)) + Duration::from_millis(1))
    }

    fn poll_timeout_screen(&self) -> Option<Duration> {
        // The intro wakes for its next frame and stops once it's done.
        if self.screen == Screen::Splash
            && let Some(next) = self.splash.and_then(|s| s.next_change_at(Instant::now()))
        {
            return Some(next.max(Duration::from_millis(1)));
        }
        // So does the new-best confetti.
        if self.screen == Screen::Results
            && let Some(next) = self
                .outcome
                .as_ref()
                .and_then(|o| o.celebration.as_ref())
                .and_then(|c| c.next_change_at(Instant::now()))
        {
            return Some(next.max(Duration::from_millis(1)));
        }
        if self.online.as_ref().is_some_and(Online::busy)
            || self.fetcher.as_ref().is_some_and(Fetcher::busy)
            || self.update_checker.is_some()
            || self.gfx.loading()
        {
            return Some(REMOTE_POLL);
        }
        self.notice.as_ref().map(|(_, at)| {
            NOTICE_TTL
                .saturating_sub(at.elapsed())
                .max(Duration::from_millis(50))
        })
    }

    /// The pace caret's speed for the test on screen, if it has one.
    /// Asked for on every frame and wake-up while a test runs, so the
    /// answer is kept until its inputs change (the history only grows).
    pub fn pace_target(&self) -> Option<f64> {
        if self.config.pace == Pace::Off {
            return None;
        }
        let key = self.language_key();
        let language = match &self.daily {
            Some(d) => d.language.as_str(),
            None => key.as_str(),
        };
        let synced = self.bests.get(self.engine.mode(), language);
        let inputs = PaceInputs {
            pace: self.config.pace,
            mode: self.engine.mode(),
            language: language.to_string(),
            records: self.stats.all().len(),
            synced: synced.map(f64::to_bits),
        };
        if let Some((cached, wpm)) = &*self.pace_memo.borrow()
            && *cached == inputs
        {
            return *wpm;
        }
        let wpm = pace::target_wpm(
            self.config.pace,
            self.stats.all(),
            synced,
            self.engine.mode(),
            language,
        );
        *self.pace_memo.borrow_mut() = Some((inputs, wpm));
        wpm
    }

    /// Where the pace caret is at `now`: (word index, character offset).
    /// Only while a test is running on the typing screen.
    pub fn pace_position_at(&self, now: Instant) -> Option<(usize, usize)> {
        if self.screen != Screen::Typing || self.engine.status() != Status::Running {
            return None;
        }
        let wpm = self.pace_target()?;
        let lengths: Vec<usize> = self.engine.words().iter().map(|w| w.target.len()).collect();
        pace::position(&lengths, self.engine.elapsed_at(now), wpm)
    }

    /// When the pace caret next moves, while it's racing.
    fn pace_wake(&self) -> Option<Duration> {
        if self.screen != Screen::Typing || self.engine.status() != Status::Running {
            return None;
        }
        let wpm = self.pace_target()?;
        pace::next_move_in(self.engine.elapsed_at(Instant::now()), wpm)
    }

    fn input_context(&self) -> InputContext {
        InputContext {
            screen: self.screen,
            command_line_open: self.cmd_open,
            slider_open: self.slider.is_some(),
            test_status: self.engine.status(),
            profile_menu: self.profile_input(),
            catalog_confirm: self.catalog_menu.confirm_remove,
            catalog_searching: !self.catalog_menu.query.is_empty(),
            splash_playing: !self.splash_frame().done,
            splash_idle: self.screen == Screen::Splash && self.idle.typing(),
            splash_menu: self.splash_menu(),
            celebrating: self.screen == Screen::Results
                && self
                    .outcome
                    .as_ref()
                    .is_some_and(|o| o.celebrating_at(Instant::now())),
            custom: self.custom_input(),
            practicing: self.practice.is_some() && self.daily.is_none(),
            players_editing: self.screen == Screen::Players
                && self.players.as_ref().is_some_and(|v| v.editing),
        }
    }

    pub fn dispatch(&mut self, action: Action) {
        self.fresh_notice = false;
        if !matches!(
            action,
            Action::Tick | Action::Nop | Action::Redraw | Action::IdleWake
        ) {
            self.last_input = Instant::now();
        }
        // Any key on the landing screen starts its quiet time over.
        if self.screen == Screen::Splash
            && !matches!(
                action,
                Action::Tick | Action::Nop | Action::Redraw | Action::IdleWake
            )
        {
            self.idle.touch(Instant::now());
        }
        if self.screen == Screen::Splash && splash::leaves_splash(&action) {
            self.close_splash();
        }
        // Any key on the results screen ends the confetti.
        if self.screen == Screen::Results
            && !matches!(action, Action::Tick | Action::Nop | Action::Redraw)
            && let Some(c) = self.outcome.as_mut().and_then(|o| o.celebration.as_mut())
        {
            c.stop();
        }
        match action {
            Action::Nop => return,
            Action::Tick => {
                let now = Instant::now();
                let (screen, had_notice) = (self.screen, self.notice.is_some());
                if self.home_allowed()
                    && now.saturating_duration_since(self.last_input) >= idle::HOME_AFTER
                {
                    self.go_home(now);
                }
                if self.idle_allowed() {
                    let lang = self.languages.get_or_default(&self.config.language);
                    self.idle.tick(now, || &lang.words);
                }
                if self.check_difficulty(now) {
                    // Failed and finished.
                } else if self.engine.tick(now) {
                    self.finish_test();
                }
                if let Some((_, at)) = self.notice
                    && at.elapsed() >= NOTICE_TTL
                {
                    self.notice = None;
                }
                // Most ticks change nothing on screen: the timer turns once
                // a second, and a network poll or a notice's or the go-home
                // timer's wake-up shows nothing new by itself.
                if self.screen == screen
                    && self.notice.is_some() == had_notice
                    && !self.fresh_notice
                    && self.drawn_clock.is_some()
                    && self.clock_view(Instant::now()) == self.drawn_clock
                {
                    return;
                }
            }
            Action::Redraw => {}
            Action::IdleWake => self.idle.wake(Instant::now()),
            Action::EndCelebration => {}
            Action::SkipIntro => {
                if let Some(s) = &mut self.splash {
                    s.skip();
                }
            }
            Action::CloseSplash => {}
            Action::SplashMove(d) => {
                let len = self.splash_menu().items().len();
                if let Some(s) = &mut self.splash {
                    s.move_by(d as isize, len);
                }
            }
            Action::SplashChoose => {
                let action = self.splash_choice();
                self.dispatch(action);
                return;
            }
            Action::FontBigger => self.execute(Command::FontSize(Some(
                self.config.font_size.saturating_add(1),
            ))),
            Action::FontSmaller => self.execute(Command::FontSize(Some(
                self.config.font_size.saturating_sub(1),
            ))),

            Action::SliderDec => self.slide(|s| s.value.saturating_sub(1).max(s.min())),
            Action::SliderInc => self.slide(|s| s.value.saturating_add(1).min(s.max())),
            Action::SliderMin => self.slide(|s| s.min()),
            Action::SliderMax => self.slide(|s| s.max()),
            Action::SliderConfirm => {
                if let Some(s) = self.slider.take() {
                    self.apply_slider(s.target, s.value);
                    self.notify(format!("{} {}", s.target.label(), s.value));
                    self.save_config();
                }
            }
            Action::SliderCancel => {
                if let Some(s) = self.slider.take() {
                    self.apply_slider(s.target, s.original);
                }
            }
            Action::Quit => self.should_quit = true,

            Action::TypeChar(c) => {
                let was_finished = self.engine.is_finished();
                let was_idle = self.engine.status() == Status::Idle;
                let (word, keys) = (self.engine.current_index(), self.engine.keystrokes().len());
                self.engine.type_char(c);
                self.note_miss(word, keys);
                if was_idle && self.engine.status() != Status::Idle {
                    self.daily_began();
                }
                if self.engine.is_finished() && !was_finished {
                    self.finish_test();
                } else {
                    self.check_difficulty(Instant::now());
                }
            }
            Action::PracticeStep(by) => self.practice_step(by),
            Action::Backspace => self.engine.backspace(),
            Action::DeleteWord => self.engine.delete_word(),
            Action::Restart => self.restart(),

            Action::OpenCommandLine => {
                self.cmd_open = true;
                self.cmdline.open(&self.completions);
            }
            Action::CloseCommandLine => self.close_command_line(),
            // After ↑/↓, space picks the highlighted suggestion like Tab
            // (a command) or Enter (an argument) would.
            Action::CmdInsert(' ') if self.cmdline.navigated() => {
                if self.cmdline.completing_arg() {
                    self.dispatch(Action::CmdSubmit);
                } else if !self.cmdline.accept(&self.completions) {
                    self.cmdline.insert(' ', &self.completions);
                }
            }
            Action::CmdInsert(c) => self.cmdline.insert(c, &self.completions),
            Action::CmdBackspace => {
                if !self.cmdline.backspace(&self.completions) {
                    self.close_command_line();
                }
            }
            Action::CmdDeleteWord => self.cmdline.delete_word(&self.completions),
            Action::CmdLeft => self.cmdline.move_left(),
            Action::CmdRight => self.cmdline.move_right(),
            Action::CmdHome => self.cmdline.move_home(),
            Action::CmdEnd => self.cmdline.move_end(),
            Action::CmdSelectNext => self.cmdline.select_next(),
            Action::CmdSelectPrev => self.cmdline.select_prev(),
            Action::CmdAccept => {
                self.cmdline.accept(&self.completions);
            }
            Action::CmdSubmit => {
                if let Some(line) = self.cmdline.submit(&self.completions) {
                    self.close_command_line();
                    self.execute_line(&line);
                }
            }

            Action::Back => {
                self.screen = self.previous_screen;
                self.scroll = 0;
            }
            Action::ShowStats => {
                self.refresh_bests();
                self.summary =
                    Summary::from_records(self.stats.all()).with_bests(self.bests.by_mode());
                self.activity = Activity::from_records(
                    self.stats.all(),
                    &chrono::Local,
                    chrono::Local::now().date_naive(),
                );
                self.history = Selection::clamped(self.stats.all().len());
                self.push_screen(Screen::Stats);
            }
            Action::ShowMissed(range) => {
                if let Some(r) = range {
                    self.missed_range = r;
                }
                self.missed = Misses::from_records(
                    self.missed_range.runs(self.stats.all(), chrono::Utc::now()),
                );
                if self.screen != Screen::Missed {
                    self.push_screen(Screen::Missed);
                }
            }
            Action::MissedStep(by) => {
                self.dispatch(Action::ShowMissed(Some(self.missed_range.step(by))));
            }
            Action::ShowHelp => self.push_screen(Screen::Help),
            Action::ShowProfiles => self.open_profiles(),
            Action::Profile(a) => self.profile_action(a),
            Action::ShowCatalog => self.open_catalog(),
            Action::Catalog(a) => self.catalog_action(a),
            Action::Modules(a) => self.module_action(a),
            Action::Hud(a) => self.hud_action(a),
            Action::ShowCustom => self.open_custom(),
            Action::Custom(a) => self.custom_action(a),
            Action::CustomEdit(a) => self.custom_edit_action(a),
            Action::CatalogFetched(ev) => self.catalog_event(*ev),
            Action::Login => self.login(),
            Action::CancelLogin => self.cancel_login(),
            Action::Logout => self.logout(),
            Action::ShowLeaderboard => self.open_leaderboard(),
            // From the landing menu: list the modes rather than guess one.
            Action::Daily => {
                self.cmd_open = true;
                self.cmdline.open(&self.completions);
                for c in "daily ".chars() {
                    self.cmdline.insert(c, &self.completions);
                }
            }
            Action::Board(a) => self.board_action(a),
            Action::User(a) => self.user_action(a),
            Action::Players(a) => self.players_action(a),
            Action::Remote(ev) => self.remote_event(ev),
            Action::ScrollDown => self.scroll += 1,
            Action::ScrollUp => self.scroll = self.scroll.saturating_sub(1),
            Action::History(m) => match m {
                ListMove::By(n) => self.history.move_by(n),
                ListMove::Page(n) => self.history.page(n),
                ListMove::Home => self.history.home(),
                ListMove::End => self.history.end(),
            },
        }
        self.dirty = true;
    }

    /// Open an overlay screen, remembering where to come back to.
    fn push_screen(&mut self, screen: Screen) {
        if matches!(self.screen, Screen::Typing | Screen::Results) {
            self.previous_screen = self.screen;
        }
        self.screen = screen;
        self.scroll = 0;
    }

    fn open_slider(&mut self, target: SliderTarget) {
        let current = match target {
            SliderTarget::FontSize => self.config.font_size,
            SliderTarget::WordsPerLine => self.config.words_per_line,
            SliderTarget::Lines => self.config.lines,
        };
        let (lo, hi) = target.range();
        self.slider = Some(Slider {
            target,
            value: current.clamp(lo, hi),
            original: current,
        });
    }

    /// Update the open slider's value and apply it live.
    fn slide(&mut self, next: impl FnOnce(&Slider) -> u8) {
        if let Some(mut s) = self.slider {
            s.value = next(&s);
            self.slider = Some(s);
            self.apply_slider(s.target, s.value);
        }
    }

    fn apply_slider(&mut self, target: SliderTarget, value: u8) {
        match target {
            SliderTarget::FontSize => self.config.set_font_size(value),
            SliderTarget::WordsPerLine => self.config.set_words_per_line(value),
            SliderTarget::Lines => self.config.set_lines(value),
        }
    }

    fn close_command_line(&mut self) {
        self.cmd_open = false;
        self.cmdline.clear();
    }

    /// A daily run is under way and `daily_lock` keeps it from being thrown
    /// away. (Abandoning still counts as an attempt on the server; this
    /// guards against doing it by accident.)
    fn daily_locked(&self) -> bool {
        self.config.daily_lock && self.daily.is_some() && self.engine.status() == Status::Running
    }

    /// Refuse, with a notice, when a daily run is locked.
    fn refuse_if_daily_locked(&mut self) -> bool {
        if self.daily_locked() {
            self.notify("daily in progress: finish it first (daily_lock is on)");
            return true;
        }
        false
    }

    /// A fresh random test; leaves any daily in progress.
    fn restart(&mut self) {
        if self.refuse_if_daily_locked() {
            return;
        }
        self.daily = None;
        self.daily_start = DailyStart::None;
        self.flush_missed_words();
        self.engine = self.fresh_engine();
        self.outcome = None;
        self.screen = Screen::Typing;
        self.previous_screen = Screen::Typing;
        self.scroll = 0;
    }

    /// Start a fresh test after a test setting changed. From the profile
    /// and install screens the new test waits underneath instead of taking
    /// over.
    fn rebuild_test(&mut self) {
        if self.daily_locked() {
            self.notify_more("applies after the daily");
            return;
        }
        if matches!(
            self.screen,
            Screen::Profiles
                | Screen::Catalog
                | Screen::Modules
                | Screen::Custom
                | Screen::CustomEdit
        ) {
            self.daily = None;
            self.daily_start = DailyStart::None;
            self.flush_missed_words();
            self.engine = self.fresh_engine();
            self.outcome = None;
            self.previous_screen = Screen::Typing;
        } else {
            self.restart();
        }
    }

    fn finish_test(&mut self) {
        let metrics = Metrics::from_engine(&self.engine);
        let daily = self.daily.take();
        let (language, punctuation, numbers) = match &daily {
            Some(d) => (d.language.clone(), false, false),
            None => (
                self.language_key(),
                self.config.punctuation,
                self.config.numbers,
            ),
        };
        self.flush_missed_words();
        let mut record = TestRecord::new(
            &metrics,
            self.engine.mode(),
            &language,
            punctuation,
            numbers,
        );
        record.daily_id = daily.as_ref().map(|d| d.id);
        if let Some(why) = self.failed.take() {
            record.invalid = Some(why);
        }
        let misses = Misses::from_words(self.engine.words());
        record.missed_chars = misses.chars.clone();
        record.typed_chars = misses.typed.clone();
        let prev_best = self.best(record.mode, &record.language);
        let is_pb = record.counts() && prev_best.is_none_or(|b| record.wpm > b) && record.wpm > 0.0;
        if let Err(e) = self.stats.append(&record) {
            self.report("history", format!("could not save result: {e}"));
        }
        if is_pb {
            self.push_best(record.mode, &record.language, record.wpm);
        }
        let daily = daily.map(|d| self.submit_daily(&d));
        let celebration = (is_pb && self.config.pb_effect.confetti()).then(|| {
            let seed = record.ts.timestamp_nanos_opt().unwrap_or_default() as u64;
            Celebration::new(Instant::now(), seed)
        });
        self.outcome = Some(Outcome {
            metrics,
            record,
            is_pb,
            daily,
            misses,
            celebration,
        });
        self.screen = Screen::Results;
    }

    fn execute_line(&mut self, line: &str) {
        match command::parse(line) {
            Ok(cmd) => self.execute(cmd),
            Err(msg) if msg.is_empty() => {}
            Err(msg) => self.notify(msg),
        }
    }

    pub fn execute(&mut self, cmd: Command) {
        let mut changed_test = false;
        match cmd {
            Command::Time(s) => {
                self.practice = None;
                self.config.mode = Mode::Time(s);
                changed_test = true;
            }
            Command::Words(n) => {
                self.practice = None;
                self.config.mode = Mode::Words(n);
                changed_test = true;
            }
            Command::Language(name) => {
                if self.languages.get(&name).is_none() {
                    self.notify(format!("language `{name}` isn't installed (:install)"));
                    return;
                }
                self.config.language = name.clone();
                // A language means leaving the custom set.
                self.config.custom.clear();
                changed_test = true;
                self.offer_modules(&name);
            }
            Command::Modules => {
                self.show_modules();
                return;
            }
            Command::Hud(None) => {
                self.open_hud();
                return;
            }
            Command::Hud(Some((item, on))) => self.set_hud_item(item, on),
            Command::SystemFonts(v) => {
                self.config.system_fonts = v.unwrap_or(!self.config.system_fonts);
                if self.config.system_fonts {
                    crate::gfx::fonts::warm();
                }
                self.completions.font_lookup =
                    crate::gfx::fonts::Lookup::new(&self.paths.fonts_dir, self.config.system_fonts);
                self.completions.fonts = std::cell::OnceCell::new();
                // An empty font, or a system one, means something else now.
                self.gfx.forget_font();
                if let Err(e) = self.apply_graphics() {
                    self.report("font", e);
                }
                self.notify(format!("system fonts {}", on_off(self.config.system_fonts)));
            }
            Command::TrimSyntax(v) => {
                self.config.trim_syntax = v.unwrap_or(!self.config.trim_syntax);
                self.notify(format!("trim syntax {}", on_off(self.config.trim_syntax)));
                changed_test = true;
            }
            Command::Theme(name) => {
                if !self.theme_installed(&name) {
                    self.notify(format!("theme `{name}` isn't installed (:install)"));
                    return;
                }
                self.config.theme = name;
            }
            Command::Punctuation(v) => {
                self.config.punctuation = v.unwrap_or(!self.config.punctuation);
                self.notify(format!("punctuation {}", on_off(self.config.punctuation)));
                changed_test = true;
            }
            Command::Numbers(v) => {
                self.config.numbers = v.unwrap_or(!self.config.numbers);
                self.notify(format!("numbers {}", on_off(self.config.numbers)));
                changed_test = true;
            }
            Command::FontSize(None) => {
                self.open_slider(SliderTarget::FontSize);
                return;
            }
            Command::FontSize(Some(n)) => {
                self.config.set_font_size(n);
                if self.config.fullscreen {
                    self.notify(format!(
                        "font size {} · fullscreen picks the size while on",
                        self.config.font_size
                    ));
                } else {
                    self.notify(format!("font size {}", self.config.font_size));
                }
            }
            Command::WordsPerLine(None) => {
                self.open_slider(SliderTarget::WordsPerLine);
                return;
            }
            Command::WordsPerLine(Some(n)) => {
                self.config.set_words_per_line(n);
                self.notify(format!("words per line {}", self.config.words_per_line));
            }
            Command::Font(spec) => {
                let old = std::mem::replace(&mut self.config.font, spec);
                if let Err(e) = self.apply_graphics() {
                    self.config.font = old;
                    errlog::quiet("font", self.apply_graphics());
                    self.report("font", e);
                    return;
                }
                if !self.gfx.supported() {
                    self.notify(
                        "font saved; this terminal has no kitty graphics, so it shows block glyphs",
                    );
                } else if let Some(why) = self.gfx.blocks_reason() {
                    self.notify(format!("font saved; {why}"));
                } else {
                    let name = if self.config.font.is_empty() {
                        "system monospace"
                    } else {
                        &self.config.font
                    };
                    self.notify(format!("font {name}"));
                }
            }
            Command::Lines(None) => {
                self.open_slider(SliderTarget::Lines);
                return;
            }
            Command::Lines(Some(n)) => {
                self.config.set_lines(n);
                self.notify(format!("lines {}", self.config.lines));
            }
            Command::Fullscreen(v) => {
                self.config.fullscreen = v.unwrap_or(!self.config.fullscreen);
                self.notify(format!("fullscreen {}", on_off(self.config.fullscreen)));
            }
            Command::Zen(v) => {
                self.config.zen = v.unwrap_or(!self.config.zen);
                self.notify(format!("zen {}", on_off(self.config.zen)));
            }
            Command::PbEffect(e) => {
                self.config.pb_effect = e;
                self.notify(format!("pb effect {}", e.label()));
            }
            Command::Keyboard(kb) => {
                self.config.keyboard = kb;
                self.notify(format!("keyboard {}", kb.label()));
            }
            Command::Pace(pace) => {
                self.config.pace = pace;
                let target = self.pace_target();
                self.notify(match (pace, target) {
                    (Pace::Off, _) => "pace off".to_string(),
                    (Pace::Wpm(n), _) => format!("pace {n} wpm"),
                    (_, Some(w)) => format!("pace {} · {w:.0} wpm", pace.label()),
                    (_, None) => format!(
                        "pace {} · no {} for {} yet",
                        pace.label(),
                        if pace == Pace::Pb { "best" } else { "run" },
                        self.engine.mode().label()
                    ),
                });
            }
            Command::SuddenDeath(on) => {
                self.config.sudden_death = on.unwrap_or(!self.config.sudden_death);
                self.notify(if self.config.sudden_death {
                    "sudden death on · one wrong key ends the test"
                } else {
                    "sudden death off"
                });
            }
            Command::MinWpm(min) => {
                self.config.min_wpm = min;
                self.notify(if min.is_on() {
                    format!(
                        "min speed {} wpm · checked from {} s in",
                        min.0,
                        crate::config::MinWpm::GRACE_SECS
                    )
                } else {
                    "min speed off".to_string()
                });
            }
            Command::ConfigProfile(None) => {
                self.open_profiles();
                return;
            }
            Command::ConfigProfile(Some(name)) => {
                self.activate_profile(&name);
                return;
            }
            Command::Install(None) => {
                self.dispatch(Action::ShowCatalog);
                return;
            }
            Command::Install(Some(name)) => {
                self.install(None, &name, true);
                return;
            }
            Command::Practice(arg) => {
                match arg {
                    PracticeArg::Off => self.stop_practice(),
                    PracticeArg::Top(n) => self.start_practice(n),
                }
                return;
            }
            Command::Custom(None) => {
                self.open_custom();
                return;
            }
            Command::Custom(Some(name)) => {
                match name.as_str() {
                    "off" => self.set_custom(""),
                    n => self.use_custom(n),
                }
                return;
            }
            Command::Uninstall(name) => {
                self.uninstall(None, &name);
                return;
            }
            Command::Restart => self.restart(),
            Command::Stats => self.dispatch(Action::ShowStats),
            // From the command line it's the last week unless asked.
            Command::Missed(range) => {
                self.dispatch(Action::ShowMissed(Some(range.unwrap_or(MissedRange::Week))))
            }
            Command::Help => self.dispatch(Action::ShowHelp),
            Command::Daily(mode) => {
                self.open_daily(mode);
                return;
            }
            Command::Leaderboard => self.dispatch(Action::ShowLeaderboard),
            Command::Login => self.dispatch(Action::Login),
            Command::Logout => self.dispatch(Action::Logout),
            Command::Account(public) => {
                self.account(public);
                return;
            }
            Command::User(login) => {
                self.open_user(login);
                return;
            }
            Command::Search(query) => {
                self.open_players(PlayersTab::Search, query);
                return;
            }
            Command::Follow(None) => {
                self.open_players(PlayersTab::Following, None);
                return;
            }
            Command::Follow(Some(login)) => {
                self.follow_command(login);
                return;
            }
            Command::Unfollow(login) => {
                self.set_follow(login, false);
                return;
            }
            Command::Quit => self.quit_or_back(),
            Command::Results { section, value } => {
                let current = self.config.results.get(&section).unwrap_or(true);
                let new = value.unwrap_or(!current);
                self.config.results.set(&section, new);
                self.notify(format!("results {section} {}", on_off(new)));
            }
            Command::Set { key, value } => {
                let before = self.config.clone();
                if let Err(e) = self.config.set(&key, &value) {
                    self.notify(e);
                    return;
                }
                if !self.theme_installed(&self.config.theme) {
                    self.notify(format!("unknown theme `{}`", self.config.theme));
                }
                if matches!(key.as_str(), "font" | "graphics")
                    && let Err(e) = self.apply_graphics()
                {
                    // Like `:font`: keep the setting that worked.
                    self.config = before;
                    errlog::quiet("font", self.apply_graphics());
                    self.report("font", e);
                    return;
                }
                // Reconnect so `:set server …` works without a restart.
                if key == "catalog" {
                    self.fetcher = Self::catalog_fetcher(&self.config);
                    self.catalog_menu.index = Default::default();
                    self.refresh_catalog_lists();
                    self.notify(match &self.fetcher {
                        Some(_) => "catalogue set",
                        None => "catalogue off",
                    });
                }
                if matches!(key.as_str(), "server" | "github_client_id") {
                    let mut warning = None;
                    self.online = Self::connect(&self.config, &self.paths, |w| warning = Some(w));
                    self.notify(match &self.online {
                        Some(_) => "online: server set",
                        None => "offline: server unset",
                    });
                    if let Some(w) = warning {
                        self.report("online", w);
                    }
                }
                changed_test = !matches!(
                    key.as_str(),
                    "theme"
                        | "zen"
                        | "font_size"
                        | "fontsize"
                        | "words_per_line"
                        | "wpl"
                        | "lines"
                        | "fullscreen"
                        | "full"
                        | "font"
                        | "graphics"
                        | "server"
                        | "github_client_id"
                        | "catalog"
                        | "daily_lock"
                        | "splash"
                        | "celebrate"
                        | "pb_effect"
                        | "pbeffect"
                        | "pace"
                        | "keyboard"
                        | "layout"
                ) && !key.starts_with("results.");
            }
        }
        if changed_test {
            self.rebuild_test();
        }
        self.save_config();
    }

    /// `:q`: quit from the typing and landing screens; anywhere else it
    /// backs out one step, like `esc` there (results go back to the words).
    fn quit_or_back(&mut self) {
        match self.screen {
            Screen::Typing | Screen::Splash => self.should_quit = true,
            Screen::Results => self.restart(),
            _ => {
                let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
                let action = input::map_key(esc, self.input_context());
                self.dispatch(action);
            }
        }
    }

    fn apply_graphics(&mut self) -> Result<(), String> {
        self.gfx.configure(&self.config, &self.paths.fonts_dir)
    }

    /// Persist the config. Active profiles whose settings were just changed
    /// by hand are deselected first, so the list never claims a profile
    /// that isn't in effect.
    fn save_config(&mut self) {
        let dropped = self.profiles.reconcile(&mut self.config);
        if !dropped.is_empty() {
            self.notify_more(format!("config {} off", dropped.join(", ")));
        }
        if let Err(e) = self.config.save(&self.paths.config_file) {
            self.report("config", format!("could not save config: {e}"));
        }
        self.configs_changed();
    }
}

fn on_off(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}
