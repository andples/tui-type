//! The catalogue: languages and themes that aren't built in, installed on
//! demand into the config dir. Only `english`, `english_1k` and the
//! `default` theme ship in the binary; everything else lives under
//! `catalog/` in the repository and is fetched from `Config::catalog`
//! (an `https://` base URL, or a local directory for development).
//!
//! `catalog/index.toml` lists what's available: each language's name,
//! label and word count, and every theme in full so the menu can preview a
//! theme before it's installed. Files are `languages/<name>.toml` and
//! `themes/<name>.toml` next to it. Installing writes the file into the
//! matching config dir, where the registries pick it up like any user file.
//!
//! Fonts are folders, `fonts/<slug>/` holding the font's files (the
//! first one listed is the main font), its license and a `font.toml`
//! with its `display` name; installing writes
//! them into `fonts/<Display Name>/` in the config dir, where `:font`
//! finds them by that name.
//!
//! A language can offer modules (`modules.rs`): extra word lists in
//! `languages/<language>/<module>.toml`, listed under the language's index
//! entry.

pub mod menu;
pub mod module_menu;
pub mod modules;
pub mod worker;

pub use menu::{CatalogMenu, Item, ItemStatus};
pub use modules::ModuleRegistry;
pub use worker::{CatalogEvent, Fetcher, Payload};

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::language::Language;
use crate::theme::Theme;

/// Where every build fetches the catalogue from. Override per build with
/// `TTYP_DEFAULT_CATALOG`; users override with `catalog` in the config.
pub const BUILT_IN_CATALOG: &str = match option_env!("TTYP_DEFAULT_CATALOG") {
    Some(s) => s,
    None => "https://raw.githubusercontent.com/andples/tui-type/main/catalog",
};

const NOT_FOUND: &str = "not in the catalogue";

/// Largest file the catalogue will hand over (big word lists are ~1 MB).
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Language,
    Theme,
    Font,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Language, Kind::Theme, Kind::Font];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Language => "language",
            Kind::Theme => "theme",
            Kind::Font => "font",
        }
    }

    /// Directory name, both in the catalogue and in the config dir.
    pub fn dir(self) -> &'static str {
        match self {
            Kind::Language => "languages",
            Kind::Theme => "themes",
            Kind::Font => "fonts",
        }
    }

    /// The next tab on the install screen.
    pub fn next(self) -> Kind {
        match self {
            Kind::Language => Kind::Theme,
            Kind::Theme => Kind::Font,
            Kind::Font => Kind::Language,
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A language as the index describes it (the words stay in its own file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageEntry {
    pub name: String,
    pub display: String,
    /// Number of words in the list.
    pub words: usize,
    /// Optional add-on word lists (`modules.rs`), by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<ModuleEntry>,
    /// `checksum` of the file, so installed copies can be brought up to
    /// date (absent in indexes from before 2.0.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
    /// A few of its words (`sample`), for the install screen's demo before
    /// it's installed (absent in indexes from before 2.6.1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample: Vec<String>,
}

/// A font as the index describes it. Its name is the folder's (a slug);
/// `display` is what `:font` calls it once installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontEntry {
    pub name: String,
    pub display: String,
    /// The font files in `fonts/<name>/`, the main font first.
    pub files: Vec<String>,
}

/// The license file that goes with every catalogue font.
pub const FONT_LICENSE: &str = "LICENSE";

/// How many words the index samples from each language.
pub const SAMPLE_WORDS: usize = 16;

/// `n` words spread evenly through `words`, in order: the install
/// screen's demo, the same before and after a language is installed.
pub fn sample(words: &[String], n: usize) -> Vec<String> {
    if words.len() <= n {
        return words.to_vec();
    }
    (0..n).map(|i| words[i * words.len() / n].clone()).collect()
}

/// A language module as the index describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleEntry {
    pub name: String,
    pub display: String,
    pub words: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
}

/// A stable fingerprint of a catalogue file (64-bit FNV-1a, hex), to tell
/// whether an installed copy is the catalogue's current one.
pub fn checksum(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// `catalog/index.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Index {
    pub languages: Vec<LanguageEntry>,
    pub themes: Vec<Theme>,
    /// Absent in indexes from before fonts were in the catalogue.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<FontEntry>,
}

impl Index {
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| format!("bad catalogue index: {e}"))
    }

    pub fn names(&self, kind: Kind) -> Vec<&str> {
        match kind {
            Kind::Language => self.languages.iter().map(|l| l.name.as_str()).collect(),
            Kind::Theme => self.themes.iter().map(|t| t.name.as_str()).collect(),
            Kind::Font => self.fonts.iter().map(|f| f.display.as_str()).collect(),
        }
    }

    pub fn contains(&self, kind: Kind, name: &str) -> bool {
        self.names(kind).contains(&name)
    }

    /// Which list `name` is in, languages first.
    pub fn kind_of(&self, name: &str) -> Option<Kind> {
        Kind::ALL
            .into_iter()
            .find(|k| self.contains(*k, name))
            .or_else(|| self.font(name).map(|_| Kind::Font))
    }

    pub fn theme(&self, name: &str) -> Option<&Theme> {
        self.themes.iter().find(|t| t.name == name)
    }

    pub fn language(&self, name: &str) -> Option<&LanguageEntry> {
        self.languages.iter().find(|l| l.name == name)
    }

    /// A font by its display name, ignoring case.
    pub fn font(&self, display: &str) -> Option<&FontEntry> {
        self.fonts
            .iter()
            .find(|f| f.display.eq_ignore_ascii_case(display.trim()))
    }
}

/// Catalogue names double as file names, so keep them to a safe alphabet.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Check that `text` is a valid `kind` file for `name`.
pub fn validate(kind: Kind, name: &str, text: &str) -> Result<(), String> {
    let found = match kind {
        Kind::Language => Language::parse(text)
            .map(|l| l.name)
            .map_err(|e| e.to_string()),
        Kind::Theme => Theme::parse(text)
            .map(|t| t.name)
            .map_err(|e| e.to_string()),
        Kind::Font => return Err(format!("font {name}: not a text file")),
    }
    .map_err(|e| format!("{kind} {name}: {e}"))?;
    if found != name {
        return Err(format!("{kind} {name}: file is named `{found}`"));
    }
    Ok(())
}

/// Write a fetched file into `dir` (the config dir for its kind). Goes
/// through a temporary file so a half-written file never gets loaded.
pub fn install(dir: &Path, name: &str, text: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err(format!("bad name `{name}`"));
    }
    let path = dir.join(format!("{name}.toml"));
    crate::config::write_atomic(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// A font's folder in the config fonts dir: its display name, made safe
/// for a file name.
pub fn font_dir(fonts_dir: &Path, display: &str) -> Option<PathBuf> {
    let display = display.trim();
    let safe = !display.is_empty()
        && display.len() <= 64
        && !display.starts_with('.')
        && display
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " -_".contains(c));
    safe.then(|| fonts_dir.join(display))
}

/// Write a fetched font's files into its folder in `fonts_dir`, replacing
/// what was there. Staged in a sibling folder so a half-written font is
/// never picked up.
pub fn install_font(
    fonts_dir: &Path,
    display: &str,
    files: &[(String, Vec<u8>)],
) -> Result<PathBuf, String> {
    let dir = font_dir(fonts_dir, display).ok_or_else(|| format!("bad font name `{display}`"))?;
    let stage = fonts_dir.join(format!(".{display}.part"));
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| err(&stage, e))?;
    for (name, data) in files {
        if !valid_file_name(name) {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(format!("bad file name `{name}`"));
        }
        let path = stage.join(name);
        std::fs::write(&path, data).map_err(|e| err(&path, e))?;
    }
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| err(&dir, e))?;
    }
    std::fs::rename(&stage, &dir).map_err(|e| err(&dir, e))?;
    Ok(dir)
}

/// Remove an installed font's folder. Whether there was one.
pub fn uninstall_font(fonts_dir: &Path, display: &str) -> Result<bool, String> {
    let Some(dir) = font_dir(fonts_dir, display).filter(|d| d.is_dir()) else {
        return Ok(false);
    };
    std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(true)
}

/// A plain file name (`latin.ttf`), no path.
fn valid_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// Remove every file in `dir` that defines `name` (whatever the file is
/// called). Returns how many were removed.
pub fn uninstall(dir: &Path, name: &str) -> Result<usize, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut removed = 0;
    for path in entries.flatten().map(|e| e.path()) {
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) => {
                // Can't tell what it defines; leave it, but say so.
                crate::errlog::warn(
                    "catalog",
                    format!("uninstall {name}: skipped {}: {e}", path.display()),
                );
                continue;
            }
        };
        if defines(&text) != Some(name) {
            continue;
        }
        std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        removed += 1;
    }
    Ok(removed)
}

/// The `name = "…"` a language or theme file declares, without parsing
/// the rest (a word list can be large).
fn defines(text: &str) -> Option<&str> {
    text.lines().find_map(|l| {
        let rest = l
            .trim()
            .strip_prefix("name")?
            .trim_start()
            .strip_prefix('=')?;
        rest.trim().strip_prefix('"')?.strip_suffix('"')
    })
}

/// Where catalogue files come from.
#[derive(Clone)]
pub struct Source {
    base: String,
    agent: Option<ureq::Agent>,
}

impl Source {
    /// An `http(s)://` base URL, or a local directory.
    pub fn new(base: &str) -> Self {
        let base = base.trim_end_matches('/').to_string();
        let agent = base.starts_with("http").then(|| {
            ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(20)))
                .user_agent(concat!("ttyp/", env!("CARGO_PKG_VERSION")))
                .build()
                .new_agent()
        });
        Self { base, agent }
    }

    fn get(&self, rel: &str) -> Result<String, String> {
        String::from_utf8(self.get_bytes(rel)?)
            .map_err(|_| format!("couldn't read the catalogue ({rel}: not text)"))
    }

    fn get_bytes(&self, rel: &str) -> Result<Vec<u8>, String> {
        let Some(agent) = &self.agent else {
            let path = Path::new(&self.base).join(rel);
            return std::fs::read(&path).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    NOT_FOUND.to_string()
                } else {
                    format!("couldn't read the catalogue ({}: {e})", path.display())
                }
            });
        };
        let url = format!("{}/{rel}", self.base);
        let mut resp = agent.get(&url).call().map_err(|e| match e {
            ureq::Error::StatusCode(404) => NOT_FOUND.to_string(),
            e => crate::online::net::explain(&e, crate::online::net::host_of(&self.base)),
        })?;
        resp.body_mut()
            .with_config()
            .limit(MAX_BYTES)
            .read_to_vec()
            .map_err(|e| format!("couldn't read the catalogue ({url}: {e})"))
    }

    /// A font's files and license, the main font checked to draw Latin
    /// letters.
    pub fn fetch_font(&self, font: &FontEntry) -> Result<Vec<(String, Vec<u8>)>, String> {
        if !valid_name(&font.name) {
            return Err(format!("bad name `{}`", font.name));
        }
        let mut out = Vec::new();
        for file in font.files.iter().map(String::as_str).chain([FONT_LICENSE]) {
            if !valid_file_name(file) {
                return Err(format!("font {}: bad file name `{file}`", font.display));
            }
            let data = self
                .get_bytes(&format!("{}/{}/{file}", Kind::Font.dir(), font.name))
                .map_err(|e| format!("font {}: {e}", font.display))?;
            out.push((file.to_string(), data));
        }
        let main = &out.first().ok_or("font with no files")?.1;
        crate::gfx::fonts::usable_data(main).map_err(|e| format!("font {}: {e}", font.display))?;
        Ok(out)
    }

    pub fn index(&self) -> Result<Index, String> {
        let text = self.get("index.toml").map_err(|e| {
            if e == NOT_FOUND {
                "no catalogue found".to_string()
            } else {
                e
            }
        })?;
        Index::parse(&text)
    }

    /// A language module's file, checked to be a word list named `module`.
    pub fn fetch_module(&self, language: &str, module: &str) -> Result<String, String> {
        if !valid_name(language) || !valid_name(module) {
            return Err(format!("bad name `{language}/{module}`"));
        }
        let text = self
            .get(&format!(
                "{}/{language}/{module}.toml",
                Kind::Language.dir()
            ))
            .map_err(|e| format!("module {language}/{module}: {e}"))?;
        validate(Kind::Language, module, &text)?;
        Ok(text)
    }

    /// A catalogue file, checked to be a valid `kind` named `name`.
    pub fn fetch(&self, kind: Kind, name: &str) -> Result<String, String> {
        if !valid_name(name) {
            return Err(format!("bad name `{name}`"));
        }
        let text = self
            .get(&format!("{}/{name}.toml", kind.dir()))
            .map_err(|e| format!("{kind} {name}: {e}"))?;
        validate(kind, name, &text)?;
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ttyp-catalog-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const NORD: &str = "name = \"nord\"\n[colors]\nbg=\"#2e3440\"\nfg=\"#d8dee9\"\nsub=\"#616e88\"\nmain=\"#88c0d0\"\ncorrect=\"#d8dee9\"\nerror=\"#bf616a\"\nerror_extra=\"#d08770\"\n";

    #[test]
    fn names_are_file_safe() {
        assert!(valid_name("english_1k"));
        assert!(valid_name("catppuccin-mocha"));
        for bad in ["", "../x", "a/b", "Nord", "x.toml", "a b"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn validate_checks_kind_and_name() {
        assert!(validate(Kind::Theme, "nord", NORD).is_ok());
        assert!(validate(Kind::Theme, "gruvbox", NORD).is_err());
        assert!(validate(Kind::Language, "nord", NORD).is_err());
        let lang = "name = \"x\"\nwords = [\"a\", \"b\"]";
        assert!(validate(Kind::Language, "x", lang).is_ok());
        assert!(validate(Kind::Language, "x", "name = \"x\"\nwords = []").is_err());
    }

    #[test]
    fn install_then_uninstall() {
        let dir = temp_dir("install");
        let path = install(&dir, "nord", NORD).unwrap();
        assert_eq!(path, dir.join("nord.toml"));
        // A hand-written copy under another file name goes too.
        std::fs::write(dir.join("my-nord.toml"), NORD).unwrap();
        std::fs::write(dir.join("other.toml"), NORD.replace("nord", "other")).unwrap();
        assert_eq!(uninstall(&dir, "nord").unwrap(), 2);
        assert!(dir.join("other.toml").exists());
        assert_eq!(uninstall(&dir, "nord").unwrap(), 0);
        assert!(install(&dir, "../evil", NORD).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn install_then_uninstall_a_font() {
        let dir = temp_dir("font");
        let files = vec![("latin.ttf".to_string(), b"x".to_vec())];
        let path = install_font(&dir, "My Mono", &files).unwrap();
        assert_eq!(path, dir.join("My Mono"));
        assert!(path.join("latin.ttf").is_file());
        // Reinstalling replaces it.
        install_font(&dir, "My Mono", &files).unwrap();
        assert!(install_font(&dir, "../x", &files).is_err());
        let bad = vec![("../x.ttf".to_string(), Vec::new())];
        assert!(install_font(&dir, "Bad", &bad).is_err());
        assert!(!dir.join("Bad").exists());
        assert!(uninstall_font(&dir, "My Mono").unwrap());
        assert!(!uninstall_font(&dir, "My Mono").unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn local_source() {
        let dir = temp_dir("source");
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        std::fs::write(dir.join("themes/nord.toml"), NORD).unwrap();
        std::fs::write(
            dir.join("index.toml"),
            "[[languages]]\nname = \"x\"\ndisplay = \"X\"\nwords = 2\n",
        )
        .unwrap();
        let src = Source::new(dir.to_str().unwrap());
        let index = src.index().unwrap();
        assert_eq!(index.kind_of("x"), Some(Kind::Language));
        assert_eq!(index.kind_of("nord"), None);
        assert!(src.fetch(Kind::Theme, "nord").is_ok());
        let missing = src.fetch(Kind::Theme, "gruvbox").unwrap_err();
        assert!(missing.contains("not in the catalogue"), "{missing}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `catalog/index.toml` must describe exactly the files next to it.
    /// Regenerate it with `TTYP_BLESS=1 cargo test catalog_index`.
    #[test]
    fn catalog_index_is_current() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("catalog");
        if !root.exists() {
            return; // packaged crate: the catalogue isn't shipped
        }
        let src = Source::new(root.to_str().unwrap());
        let mut expected = Index::default();
        for kind in [Kind::Language, Kind::Theme] {
            let mut names: Vec<String> = std::fs::read_dir(root.join(kind.dir()))
                .unwrap()
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    (p.extension()? == "toml").then(|| p.file_stem()?.to_str().map(String::from))?
                })
                .collect();
            names.sort();
            for name in names {
                let text = src.fetch(kind, &name).unwrap();
                match kind {
                    Kind::Language => {
                        let l = Language::parse(&text).unwrap();
                        let mut modules: Vec<ModuleEntry> =
                            std::fs::read_dir(root.join(kind.dir()).join(&name))
                                .into_iter()
                                .flatten()
                                .flatten()
                                .filter_map(|e| {
                                    let p = e.path();
                                    (p.extension()? == "toml")
                                        .then(|| p.file_stem()?.to_str().map(String::from))?
                                })
                                .map(|m| {
                                    let text = src.fetch_module(&name, &m).unwrap();
                                    let m = Language::parse(&text).unwrap();
                                    ModuleEntry {
                                        name: m.name,
                                        display: m.display,
                                        words: m.words.len(),
                                        checksum: Some(checksum(&text)),
                                    }
                                })
                                .collect();
                        modules.sort_by(|a, b| a.name.cmp(&b.name));
                        expected.languages.push(LanguageEntry {
                            name: l.name,
                            display: l.display,
                            words: l.words.len(),
                            modules,
                            checksum: Some(checksum(&text)),
                            sample: sample(&l.words, SAMPLE_WORDS),
                        });
                    }
                    Kind::Theme => expected.themes.push(Theme::parse(&text).unwrap()),
                    Kind::Font => unreachable!(),
                }
            }
        }
        let mut fonts: Vec<String> = std::fs::read_dir(root.join(Kind::Font.dir()))
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .collect();
        fonts.sort();
        for name in fonts {
            let dir = root.join(Kind::Font.dir()).join(&name);
            let mut files: Vec<String> = std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(String::from))
                .filter(|f| f.ends_with(".ttf") || f.ends_with(".otf"))
                .collect();
            // `latin.ttf` before `latin-ext.ttf`: the main font first.
            files.sort_by_key(|f| (f.len(), f.clone()));
            assert!(dir.join(FONT_LICENSE).is_file(), "{name} has no LICENSE");
            // `font.toml` names it (variable fonts' own names carry a weight).
            #[derive(Deserialize)]
            struct Meta {
                display: String,
            }
            let meta = std::fs::read_to_string(dir.join("font.toml")).unwrap();
            let display = toml::from_str::<Meta>(&meta).unwrap().display;
            let entry = FontEntry {
                name,
                display,
                files,
            };
            src.fetch_font(&entry).unwrap();
            expected.fonts.push(entry);
        }
        let text = format!(
            "# Generated from the files in this directory: TTYP_BLESS=1 cargo test catalog_index\n\n{}",
            toml::to_string_pretty(&expected).unwrap()
        );
        if std::env::var_os("TTYP_BLESS").is_some() {
            std::fs::write(root.join("index.toml"), &text).unwrap();
        }
        let current = src.index().expect("catalog/index.toml parses");
        assert_eq!(
            current, expected,
            "catalog/index.toml is stale; run TTYP_BLESS=1 cargo test catalog_index"
        );
        // No catalogue entry may shadow a built-in.
        for l in &expected.languages {
            assert!(
                crate::language::LanguageRegistry::builtin()
                    .get(&l.name)
                    .is_none(),
                "{} is built in",
                l.name
            );
        }
        for t in &expected.themes {
            assert!(
                crate::theme::ThemeRegistry::builtin()
                    .get(&t.name)
                    .is_none(),
                "{} is built in",
                t.name
            );
        }
        for f in &expected.fonts {
            assert!(
                !crate::gfx::fonts::is_bundled(&f.display),
                "{} is bundled",
                f.display
            );
        }
    }
}
