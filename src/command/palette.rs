//! Command-line editing state plus fuzzy suggestions. The palette suggests
//! command names until a space is typed, then argument values for the
//! recognised command.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use std::cell::OnceCell;

use super::{ArgKind, CommandSpec, arg_candidates, find_spec};

/// Suggestions shown at once; the rest scroll into view.
pub const MAX_SUGGESTIONS: usize = 8;

/// Live data the palette needs to complete arguments.
#[derive(Debug, Clone, Default)]
pub struct Completions {
    pub themes: Vec<String>,
    pub languages: Vec<String>,
    /// Font names, listed the first time something asks (`fonts`): that
    /// runs `fc-list`, which startup shouldn't wait on.
    pub fonts: OnceCell<Vec<String>>,
    /// Where `fonts` looks besides the bundled fonts: the fonts dir, and
    /// system fonts if they're on.
    pub font_lookup: crate::gfx::fonts::Lookup,
    pub profiles: Vec<String>,
    /// Catalogue entries not installed yet (empty until the index loads).
    pub installable: Vec<String>,
    /// Installed languages and themes that aren't built in.
    pub removable: Vec<String>,
    /// Followed players, most recently viewed first, at most
    /// `online::players::RECENT_FOLLOWS`.
    pub follows: Vec<String>,
    /// Custom sets on this machine, plus `off`.
    pub customs: Vec<String>,
}

impl Completions {
    /// Bundled fonts, the fonts dir's, and system fonts if they're on.
    pub fn fonts(&self) -> &[String] {
        self.fonts
            .get_or_init(|| crate::gfx::fonts::list(&self.font_lookup))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// Text shown in the popup (name or value).
    pub label: String,
    /// Right-hand description (usage + help for commands, empty for args).
    pub detail: String,
    /// Full command line after accepting this suggestion.
    pub completion: String,
}

/// What the palette is currently completing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Command,
    Arg(ArgKind),
}

pub struct CommandLine {
    pub input: String,
    /// Cursor position in chars.
    pub cursor: usize,
    pub selected: usize,
    /// Every match, best first; `visible` is the window shown.
    pub suggestions: Vec<Suggestion>,
    /// First suggestion shown.
    offset: usize,
    /// Message from the last executed command, shown in place of the palette.
    pub message: Option<String>,
    /// The highlight was moved with ↑/↓ since the input last changed, so
    /// Enter means that suggestion rather than the typed text.
    navigated: bool,
    stage: Stage,
    matcher: Matcher,
}

impl Default for CommandLine {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandLine {
    pub fn new() -> Self {
        Self {
            input: String::new(),
            cursor: 0,
            selected: 0,
            suggestions: Vec::new(),
            offset: 0,
            message: None,
            navigated: false,
            stage: Stage::Command,
            matcher: Matcher::new(Config::DEFAULT),
        }
    }

    pub fn open(&mut self, comps: &Completions) {
        self.input.clear();
        self.cursor = 0;
        self.message = None;
        self.refresh(comps);
    }

    pub fn clear(&mut self) {
        self.input.clear();
        self.cursor = 0;
        self.suggestions.clear();
        self.selected = 0;
        self.offset = 0;
    }

    pub fn insert(&mut self, c: char, comps: &Completions) {
        let byte = self.byte_index(self.cursor);
        self.input.insert(byte, c);
        self.cursor += 1;
        self.refresh(comps);
    }

    pub fn backspace(&mut self, comps: &Completions) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let byte = self.byte_index(self.cursor - 1);
        self.input.remove(byte);
        self.cursor -= 1;
        self.refresh(comps);
        true
    }

    pub fn delete_word(&mut self, comps: &Completions) {
        let chars: Vec<char> = self.input.chars().collect();
        let mut i = self.cursor;
        while i > 0 && chars[i - 1] == ' ' {
            i -= 1;
        }
        while i > 0 && chars[i - 1] != ' ' {
            i -= 1;
        }
        self.input = chars[..i].iter().chain(&chars[self.cursor..]).collect();
        self.cursor = i;
        self.refresh(comps);
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.input.chars().count());
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.input.chars().count();
    }

    /// Down: the next suggestion, scrolling the list; stops at the last.
    pub fn select_next(&mut self) {
        if !self.suggestions.is_empty() {
            self.selected = (self.selected + 1).min(self.suggestions.len() - 1);
            self.navigated = true;
            self.scroll_to_selected();
        }
    }

    /// Up: the previous suggestion; stops at the first.
    pub fn select_prev(&mut self) {
        if !self.suggestions.is_empty() {
            self.selected = self.selected.saturating_sub(1);
            self.navigated = true;
            self.scroll_to_selected();
        }
    }

    fn scroll_to_selected(&mut self) {
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + MAX_SUGGESTIONS {
            self.offset = self.selected + 1 - MAX_SUGGESTIONS;
        }
    }

    /// The suggestions on screen and the index of the first.
    pub fn visible(&self) -> (usize, &[Suggestion]) {
        let end = (self.offset + MAX_SUGGESTIONS).min(self.suggestions.len());
        let start = self.offset.min(end);
        (start, &self.suggestions[start..end])
    }

    /// The highlight was moved with ↑/↓ since the input last changed.
    pub fn navigated(&self) -> bool {
        self.navigated
    }

    /// Suggestions are argument values, not commands.
    pub fn completing_arg(&self) -> bool {
        matches!(self.stage, Stage::Arg(_))
    }

    pub fn selected(&self) -> Option<&Suggestion> {
        self.suggestions.get(self.selected)
    }

    /// Tab: replace the input with the selected suggestion's completion.
    /// Returns true if something changed.
    pub fn accept(&mut self, comps: &Completions) -> bool {
        let Some(s) = self.selected() else {
            return false;
        };
        if s.completion == self.input {
            return false;
        }
        self.input = s.completion.clone();
        self.cursor = self.input.chars().count();
        self.refresh(comps);
        true
    }

    /// Enter: the line to execute. If a command needing an argument is
    /// selected but no argument typed, completes instead and returns `None`.
    pub fn submit(&mut self, comps: &Completions) -> Option<String> {
        if let (Stage::Command, Some(s)) = (self.stage, self.selected()) {
            let spec = find_spec(s.label.as_str()).expect("suggestion is a spec");
            if spec.requires_arg {
                self.accept(comps);
                return None;
            }
            return Some(spec.name.to_string());
        }
        if self.input.trim().is_empty() {
            return None;
        }
        // Constrained arguments take the highlighted candidate (`theme gb` →
        // gruvbox). Free arguments run exactly as typed — presets are only
        // suggestions, and `time 3` must not become `time 30` — unless the
        // user picked a suggestion with ↑/↓ or typed no argument at all
        // (`daily ` + Enter means the highlighted mode, not the default).
        if let (Stage::Arg(kind), Some(s)) = (self.stage, self.selected()) {
            let no_arg = self
                .input
                .trim()
                .split_once(char::is_whitespace)
                .is_none_or(|(_, arg)| arg.trim().is_empty());
            if !kind.accepts_free_text() || self.navigated || no_arg {
                return Some(s.completion.clone());
            }
            // A followed player's name, started: `follow spr` is sprinter.
            let arg = self
                .input
                .trim()
                .split_once(char::is_whitespace)
                .map(|(_, a)| a.trim());
            if kind == ArgKind::Follows
                && arg.is_some_and(|a| s.label.to_lowercase().starts_with(&a.to_lowercase()))
            {
                return Some(s.completion.clone());
            }
            // A font is the one being previewed (`font azer` is Azeret
            // Mono) unless it's a path or a fontconfig pattern.
            if kind == ArgKind::Fonts
                && arg.is_some_and(|a| !a.contains(['/', '\\', ':']) && !a.starts_with('~'))
            {
                return Some(s.completion.clone());
            }
        }
        Some(self.input.trim().to_string())
    }

    /// The theme name the user is hovering in a `theme ...` completion, so the
    /// UI can preview it live.
    pub fn preview_theme(&self) -> Option<&str> {
        match self.stage {
            Stage::Arg(ArgKind::Themes) => self.selected().map(|s| s.label.as_str()),
            _ => None,
        }
    }

    /// The font the user is hovering in a `font ...` completion, so the UI
    /// can preview it live.
    pub fn preview_font(&self) -> Option<&str> {
        match self.stage {
            Stage::Arg(ArgKind::Fonts) => self.selected().map(|s| s.label.as_str()),
            _ => None,
        }
    }

    fn byte_index(&self, char_idx: usize) -> usize {
        self.input
            .char_indices()
            .nth(char_idx)
            .map(|(b, _)| b)
            .unwrap_or(self.input.len())
    }

    fn refresh(&mut self, comps: &Completions) {
        self.selected = 0;
        self.offset = 0;
        self.navigated = false;
        let input = self.input.trim_start().to_string();
        let (head, rest) = match input.split_once(char::is_whitespace) {
            Some((h, r)) => (h, Some(r.trim_start())),
            None => (input.as_str(), None),
        };

        match rest {
            None => {
                self.stage = Stage::Command;
                self.suggestions = self.rank_commands(head);
            }
            Some(arg) => {
                let Some(spec) = find_spec(head) else {
                    self.stage = Stage::Command;
                    self.suggestions.clear();
                    return;
                };
                self.stage = Stage::Arg(spec.arg);
                // Followed players keep their recency order on ties.
                let ordered = spec.arg == ArgKind::Follows;
                let name = spec.name;
                let items = arg_candidates(spec.arg, comps)
                    .into_iter()
                    .map(|v| Suggestion {
                        completion: format!("{name} {v}"),
                        label: v,
                        detail: String::new(),
                    });
                self.suggestions = self.rank(arg, items, ordered);
            }
        }
    }

    /// Commands for a typed name, best first. A command typed exactly, by
    /// name or alias, comes first (`me` is `user`, not `missed`); an alias
    /// the input starts (`prof`) counts like the name.
    fn rank_commands(&mut self, needle: &str) -> Vec<Suggestion> {
        let pattern = Pattern::parse(needle, CaseMatching::Ignore, Normalization::Smart);
        let lower = needle.to_lowercase();
        let mut buf = Vec::new();
        let mut scored: Vec<(u32, Suggestion)> = Vec::new();
        for spec in super::COMMANDS {
            let exact =
                !lower.is_empty() && (spec.name == lower || spec.aliases.contains(&lower.as_str()));
            let mut score = pattern.score(Utf32Str::new(spec.name, &mut buf), &mut self.matcher);
            if lower.chars().count() >= 2 {
                for alias in spec.aliases.iter().filter(|a| a.starts_with(&lower)) {
                    let s = pattern.score(Utf32Str::new(alias, &mut buf), &mut self.matcher);
                    score = score.max(s);
                }
            }
            let score = if exact { Some(u32::MAX) } else { score };
            if let Some(score) = score {
                scored.push((score, command_item(spec)));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
        scored.into_iter().map(|(_, s)| s).collect()
    }

    /// Fuzzy-match `items`, best first; ties go alphabetically, or keep
    /// the given order when `ordered` (which also allows a longer list).
    fn rank(
        &mut self,
        needle: &str,
        items: impl Iterator<Item = Suggestion>,
        ordered: bool,
    ) -> Vec<Suggestion> {
        let pattern = Pattern::parse(needle, CaseMatching::Ignore, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored: Vec<(u32, Suggestion)> = items
            .filter_map(|s| {
                let score = pattern.score(Utf32Str::new(&s.label, &mut buf), &mut self.matcher)?;
                Some((score, s))
            })
            .collect();
        if ordered {
            scored.sort_by_key(|s| std::cmp::Reverse(s.0));
        } else {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
        }
        scored.into_iter().map(|(_, s)| s).collect()
    }
}

fn command_item(spec: &CommandSpec) -> Suggestion {
    let detail = if spec.usage.is_empty() {
        spec.help.to_string()
    } else {
        format!("{}  {}", spec.usage, spec.help)
    };
    Suggestion {
        label: spec.name.to_string(),
        detail,
        completion: if spec.arg == ArgKind::None {
            spec.name.to_string()
        } else {
            format!("{} ", spec.name)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comps() -> Completions {
        Completions {
            themes: vec!["default".into(), "gruvbox".into(), "nord".into()],
            languages: vec!["english".into(), "english_1k".into()],
            ..Default::default()
        }
    }

    fn type_in(cl: &mut CommandLine, s: &str) {
        for c in s.chars() {
            cl.insert(c, &comps());
        }
    }

    #[test]
    fn enter_takes_the_previewed_font_unless_a_path_is_typed() {
        let comps = Completions {
            fonts: OnceCell::from(vec!["Azeret Mono".to_string(), "Lilex".to_string()]),
            ..Default::default()
        };
        let mut cl = CommandLine::new();
        cl.open(&comps);
        for c in "font azer".chars() {
            cl.insert(c, &comps);
        }
        assert_eq!(cl.preview_font(), Some("Azeret Mono"));
        assert_eq!(cl.submit(&comps).as_deref(), Some("font Azeret Mono"));
        cl.open(&comps);
        for c in "font ~/fonts/a.ttf".chars() {
            cl.insert(c, &comps);
        }
        assert_eq!(cl.submit(&comps).as_deref(), Some("font ~/fonts/a.ttf"));
    }

    #[test]
    fn down_scrolls_through_every_match_and_stops_at_the_end() {
        let mut cl = CommandLine::new();
        cl.open(&comps());
        let n = cl.suggestions.len();
        assert!(n > MAX_SUGGESTIONS);
        for _ in 0..MAX_SUGGESTIONS {
            cl.select_next();
        }
        let (first, shown) = cl.visible();
        assert_eq!((first, shown.len()), (1, MAX_SUGGESTIONS));
        assert_eq!(cl.selected, MAX_SUGGESTIONS);
        for _ in 0..n + 5 {
            cl.select_next();
        }
        assert_eq!(cl.selected, n - 1);
        assert_eq!(cl.visible().0, n - MAX_SUGGESTIONS);
        for _ in 0..n + 5 {
            cl.select_prev();
        }
        assert_eq!((cl.selected, cl.visible().0), (0, 0));
    }

    #[test]
    fn empty_lists_all_commands() {
        let mut cl = CommandLine::new();
        cl.open(&comps());
        assert_eq!(cl.visible().1.len(), MAX_SUGGESTIONS);
        assert_eq!(cl.suggestions.len(), super::super::COMMANDS.len());
        assert_eq!(cl.stage, Stage::Command);
    }

    #[test]
    fn fuzzy_command_then_arg_completion() {
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "thm");
        assert_eq!(cl.selected().unwrap().label, "theme");
        assert!(cl.accept(&comps()));
        assert_eq!(cl.input, "theme ");
        assert_eq!(cl.stage, Stage::Arg(ArgKind::Themes));
        assert_eq!(cl.suggestions.len(), 3);
        type_in(&mut cl, "gb");
        assert_eq!(cl.selected().unwrap().label, "gruvbox");
        assert_eq!(cl.preview_theme(), Some("gruvbox"));
        assert_eq!(cl.submit(&comps()), Some("theme gruvbox".into()));
    }

    #[test]
    fn enter_on_arg_command_completes_instead_of_running() {
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "time");
        assert_eq!(cl.submit(&comps()), None);
        assert_eq!(cl.input, "time ");
        type_in(&mut cl, "6");
        assert_eq!(cl.submit(&comps()), Some("time 6".into()));
        assert!(cl.accept(&comps()));
        assert_eq!(cl.submit(&comps()), Some("time 60".into()));
    }

    #[test]
    fn typed_arg_wins_over_fuzzy_match() {
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "t 3");
        assert_eq!(cl.selected().unwrap().label, "30");
        assert_eq!(cl.submit(&comps()), Some("t 3".into()));
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "theme GRUV");
        assert_eq!(cl.submit(&comps()), Some("theme gruvbox".into()));
    }

    #[test]
    fn enter_takes_the_highlighted_preset() {
        let daily = |cl: &mut CommandLine| {
            cl.open(&comps());
            type_in(cl, "daily ");
            assert_eq!(cl.stage, Stage::Arg(ArgKind::DailyModes));
        };
        // Nothing typed: the first (highlighted) mode, not today's default.
        let mut cl = CommandLine::new();
        daily(&mut cl);
        let first = cl.selected().unwrap().completion.clone();
        assert_eq!(cl.submit(&comps()), Some(first));
        // Arrowed to: that one.
        let mut cl = CommandLine::new();
        daily(&mut cl);
        cl.select_next();
        let second = cl.selected().unwrap().completion.clone();
        assert_eq!(cl.submit(&comps()), Some(second));
        // Typing after arrowing goes back to the typed text.
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "time ");
        cl.select_next();
        type_in(&mut cl, "3");
        assert_eq!(cl.submit(&comps()), Some("time 3".into()));
        // Bare `daily` still means the current mode.
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "daily");
        assert_eq!(cl.submit(&comps()), Some("daily".into()));
    }

    #[test]
    fn followed_players_keep_their_recency_order() {
        let mut comps = comps();
        comps.follows = (0..10).map(|i| format!("p{i}")).rev().collect();
        let mut cl = CommandLine::new();
        cl.open(&comps);
        for c in "follow ".chars() {
            cl.insert(c, &comps);
        }
        let labels: Vec<&str> = cl.suggestions.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels.len(), 10, "all ten, past the usual eight");
        assert_eq!(labels[..3], ["p9", "p8", "p7"]);
        // `follow ` + enter opens the most recently viewed.
        assert_eq!(cl.submit(&comps), Some("follow p9".into()));
        // A started name completes; anything else is a new name.
        for c in "P3".chars() {
            cl.insert(c, &comps);
        }
        assert_eq!(cl.submit(&comps), Some("follow p3".into()));
        cl.delete_word(&comps);
        for c in "octocat".chars() {
            cl.insert(c, &comps);
        }
        assert_eq!(cl.submit(&comps), Some("follow octocat".into()));
    }

    #[test]
    fn exact_alias_comes_first() {
        let first = |typed: &str| {
            let mut cl = CommandLine::new();
            cl.open(&comps());
            type_in(&mut cl, typed);
            cl.selected().map(|s| s.label.clone())
        };
        // `me` fuzzily matches `missed`, but it's `user`'s alias.
        assert_eq!(first("me").as_deref(), Some("user"));
        assert_eq!(first("ME").as_deref(), Some("user"));
        // Aliases that aren't fuzzy matches of the name still show.
        assert_eq!(first("whois").as_deref(), Some("user"));
        assert_eq!(first("?").as_deref(), Some("help"));
        // A started alias counts too.
        assert_eq!(first("prof").as_deref(), Some("user"));
        // Names still win normally.
        assert_eq!(first("thm").as_deref(), Some("theme"));
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "me");
        assert_eq!(cl.submit(&comps()), Some("user".into()));
    }

    #[test]
    fn enter_on_plain_command_runs() {
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "q");
        assert_eq!(cl.submit(&comps()), Some("quit".into()));
    }

    #[test]
    fn free_text_submits_verbatim() {
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "set results.chart off");
        assert!(cl.suggestions.is_empty());
        assert_eq!(cl.submit(&comps()), Some("set results.chart off".into()));
    }

    #[test]
    fn editing_keys() {
        let mut cl = CommandLine::new();
        cl.open(&comps());
        type_in(&mut cl, "theme nord");
        cl.delete_word(&comps());
        assert_eq!(cl.input, "theme ");
        cl.move_home();
        cl.insert('x', &comps());
        assert_eq!(cl.input, "xtheme ");
        assert!(cl.backspace(&comps()));
        assert_eq!(cl.input, "theme ");
        cl.move_end();
        assert_eq!(cl.cursor, 6);
    }
}
