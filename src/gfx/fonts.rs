//! Turning the `font` setting into font data. Lookup order: a file path,
//! a file in the config `fonts/` dir, a bundled font, then an installed
//! family: via fontconfig (`fc-match`, Linux/BSD) where it's there, else
//! from a scan of the system font folders (`fontdb`, every platform).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const EXTENSIONS: [&str; 3] = ["ttf", "otf", "ttc"];

/// A font compiled into the binary: Regular weight, as Latin and
/// Latin Extended subsets (from Fontsource; licenses in `assets/fonts/`).
pub struct Bundled {
    pub name: &'static str,
    pub files: &'static [&'static [u8]],
}

macro_rules! bundled {
    ($name:literal, $slug:literal) => {
        Bundled {
            name: $name,
            files: &[
                include_bytes!(concat!("../../assets/fonts/", $slug, "-latin.ttf")),
                include_bytes!(concat!("../../assets/fonts/", $slug, "-latin-ext.ttf")),
            ],
        }
    };
}

pub const BUNDLED: &[Bundled] = &[
    bundled!("JetBrains Mono", "jetbrains-mono"),
    bundled!("Fira Code", "fira-code"),
    bundled!("IBM Plex Mono", "ibm-plex-mono"),
    bundled!("Cascadia Code", "cascadia-code"),
    bundled!("Courier Prime", "courier-prime"),
];

#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    Bundled(&'static str),
    /// A font file, and which face in it (a `.ttc` collection holds several).
    File(PathBuf, u32),
    /// A folder in the fonts dir (an installed catalogue font): its font
    /// files, the main one first.
    Dir(PathBuf),
}

impl Source {
    /// Each font's data and face index, the first one the main font.
    pub fn load(&self) -> Result<Vec<(Vec<u8>, u32)>, String> {
        match self {
            Source::Bundled(name) => Ok(bundled(name)
                .expect("resolved names are bundled")
                .files
                .iter()
                .map(|f| (f.to_vec(), 0))
                .collect()),
            Source::File(path, index) => std::fs::read(path)
                .map(|d| vec![(d, *index)])
                .map_err(|e| format!("{}: {e}", path.display())),
            Source::Dir(dir) => {
                let files = dir_files(dir);
                if files.is_empty() {
                    return Err(format!("{}: no font files", dir.display()));
                }
                files
                    .iter()
                    .map(|p| {
                        std::fs::read(p)
                            .map(|d| (d, 0))
                            .map_err(|e| format!("{}: {e}", p.display()))
                    })
                    .collect()
            }
        }
    }
}

/// The font files in a font folder, the main one first (`latin.ttf`
/// before `latin-ext.ttf`).
fn dir_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        })
        .collect();
    files.sort_by_key(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
        let name = name.unwrap_or_default();
        (name.len(), name)
    });
    files
}

/// The fonts in the fonts dir, by the name `:font` takes: folders
/// (installed catalogue fonts) and font files (by stem). Unchecked.
pub fn installed(fonts_dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fonts_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if name.starts_with('.') {
                return None;
            }
            if p.is_dir() {
                return (!dir_files(&p).is_empty()).then(|| name.to_string());
            }
            let ext = p.extension()?.to_str()?.to_ascii_lowercase();
            EXTENSIONS
                .contains(&ext.as_str())
                .then(|| p.file_stem()?.to_str().map(String::from))?
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Whether `name` is a bundled font (ignoring case and spacing).
pub fn is_bundled(name: &str) -> bool {
    bundled(name).is_some()
}

/// Fonts that were bundled before they moved to the catalogue: a config
/// naming one gets it installed.
pub const MOVED_TO_CATALOGUE: &[&str] = &[
    "Source Code Pro",
    "Roboto Mono",
    "Ubuntu Mono",
    "Inconsolata",
    "Fira Mono",
    "Noto Sans Mono",
    "Red Hat Mono",
    "Overpass Mono",
    "Geist Mono",
    "Atkinson Hyperlegible Mono",
    "DM Mono",
    "Space Mono",
    "Victor Mono",
    "Martian Mono",
    "Anonymous Pro",
    "PT Mono",
    "Cousine",
];

fn bundled(name: &str) -> Option<&'static Bundled> {
    let want = normalize(name);
    BUNDLED.iter().find(|b| normalize(b.name) == want)
}

/// The `:font` choice for the system's monospace font (`font = ""`).
pub const SYSTEM_MONO: &str = "monospace";

/// Where `resolve` and `list` look: the fonts dir always, installed
/// system fonts only with the `system_fonts` setting on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lookup {
    pub dir: PathBuf,
    pub system: bool,
}

impl Lookup {
    pub fn new(dir: &Path, system: bool) -> Self {
        Self {
            dir: dir.to_path_buf(),
            system,
        }
    }
}

/// The font `spec` names. Empty is the system monospace font with system
/// fonts on, else the first bundled font.
pub fn resolve(spec: &str, lookup: &Lookup) -> Result<Source, String> {
    let fonts_dir = lookup.dir.as_path();
    let spec = spec.trim();
    if spec.is_empty() || spec.eq_ignore_ascii_case(SYSTEM_MONO) {
        let system = lookup.system.then(|| fc_match("monospace")).flatten();
        return Ok(system
            .map(|m| Source::File(m.path, m.index))
            .unwrap_or(Source::Bundled(BUNDLED[0].name)));
    }
    let expanded = match spec.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(rest))
            .unwrap_or_else(|| PathBuf::from(spec)),
        None => PathBuf::from(spec),
    };
    if expanded.is_file() {
        return Ok(Source::File(expanded, 0));
    }
    if expanded.is_absolute() && expanded.is_dir() {
        return Ok(Source::Dir(expanded));
    }
    if let Some(source) = in_fonts_dir(spec, fonts_dir) {
        return Ok(source);
    }
    if let Some(b) = bundled(spec) {
        return Ok(Source::Bundled(b.name));
    }
    // A fontconfig pattern (`Family:style=Bold`) names its family first.
    let family = spec.split(':').next().unwrap_or("").trim();
    if !lookup.system {
        return Err(match system_face(family) {
            Some(_) => format!("font `{spec}` is a system font; :systemfonts on to use it"),
            None => format!("font `{spec}` not found"),
        });
    }
    let matched = fc_match(spec);
    // fc-match always answers with *something*; only accept it when it is
    // the family that was asked for.
    if let Some(m) = &matched
        && (family.is_empty() || family_matches(family, &m.families))
    {
        return Ok(Source::File(m.path.clone(), m.index));
    }
    if let Some((path, index)) = system_face(family) {
        return Ok(Source::File(path, index));
    }
    match matched {
        Some(m) => Err(format!(
            "font `{spec}` not found (the closest installed is {})",
            m.families.split(',').next().unwrap_or("another font")
        )),
        None => Err(format!("font `{spec}` not found")),
    }
}

/// The installed fonts, scanned once (the first caller waits for it).
fn system() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

/// Scan the installed fonts on a thread so `:font` doesn't wait for it.
pub fn warm() {
    std::thread::spawn(|| {
        system();
    });
}

/// An installed face of `family` (ignoring case and spacing): the
/// upright one closest to regular weight.
fn system_face(family: &str) -> Option<(PathBuf, u32)> {
    let want = normalize(family);
    if want.is_empty() {
        return None;
    }
    let face = system()
        .faces()
        .filter(|f| f.families.iter().any(|(n, _)| normalize(n) == want))
        .min_by_key(|f| {
            (
                f.style != fontdb::Style::Normal,
                f.stretch != fontdb::Stretch::Normal,
                f.weight.0.abs_diff(400),
            )
        })?;
    let path = match &face.source {
        fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) => p.clone(),
        fontdb::Source::Binary(_) => return None,
    };
    Some((path, face.index))
}

/// Whether a face has real Latin letters. Symbol fonts map the letters to
/// pictures, which shows in the glyph names where the font has them
/// (`a` is called `alpha`).
fn draws_latin(face: &ttf_parser::Face) -> bool {
    ('a'..='z').all(|c| {
        face.glyph_index(c).is_some_and(|g| {
            face.glyph_name(g)
                .is_none_or(|n| n.starts_with(c) || n.starts_with("uni") || n.starts_with("glyph"))
        })
    })
}

/// Installed families with an upright face that has the Latin letters
/// (which leaves out emoji, symbol and icon fonts).
fn system_families() -> Vec<String> {
    let db = system();
    let mut names = BTreeSet::new();
    for f in db.faces() {
        let Some((name, _)) = f.families.first() else {
            continue;
        };
        if f.style != fontdb::Style::Normal || names.contains(name) || name.starts_with('.') {
            continue;
        }
        let latin = db.with_face_data(f.id, |data, index| {
            ttf_parser::Face::parse(data, index).is_ok_and(|face| draws_latin(&face))
        });
        if latin == Some(true) {
            names.insert(name.clone());
        }
    }
    names.into_iter().collect()
}

/// A folder or file in the fonts dir named `spec`, or a file named `spec`
/// plus a font extension, ignoring case (`MyFont` finds `myfont.TTF`).
fn in_fonts_dir(spec: &str, fonts_dir: &Path) -> Option<Source> {
    let entries = std::fs::read_dir(fonts_dir).ok()?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    // An exact name first, then by extension order.
    paths.sort();
    let name_is = |p: &Path, want: &str| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(want))
    };
    paths
        .iter()
        .find(|p| name_is(p, spec))
        .or_else(|| {
            EXTENSIONS
                .iter()
                .find_map(|e| paths.iter().find(|p| name_is(p, &format!("{spec}.{e}"))))
        })
        .filter(|p| p.is_file() || p.is_dir())
        .map(|p| match p.is_dir() {
            true => Source::Dir(p.clone()),
            false => Source::File(p.clone(), 0),
        })
}

/// Names to offer in the `:font` palette: bundled fonts, files in the fonts
/// dir that can draw text, and installed families that have the Latin
/// letters. Files left out are logged.
pub fn list(lookup: &Lookup) -> Vec<String> {
    let fonts_dir = lookup.dir.as_path();
    let mut names: BTreeSet<String> = BUNDLED.iter().map(|b| b.name.to_string()).collect();
    if let Ok(entries) = std::fs::read_dir(fonts_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                match dir_files(&p).first().map(|f| usable(f)) {
                    _ if name.starts_with('.') => {}
                    Some(Ok(())) => {
                        names.insert(name.to_string());
                    }
                    Some(Err(e)) => crate::errlog::log(
                        crate::errlog::Level::Warn,
                        "font",
                        format!("not offering {}: {e}", p.display()),
                    ),
                    None => {}
                }
                continue;
            }
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            if EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            {
                match usable(&p) {
                    Ok(()) => {
                        names.insert(stem.to_string());
                    }
                    Err(e) => crate::errlog::log(
                        crate::errlog::Level::Warn,
                        "font",
                        format!("not offering {}: {e}", p.display()),
                    ),
                }
            }
        }
    }
    if !lookup.system {
        return names.into_iter().collect();
    }
    names.extend(system_families());
    std::iter::once(SYSTEM_MONO.to_string())
        .chain(names)
        .collect()
}

struct Match {
    path: PathBuf,
    index: u32,
    families: String,
}

/// Whether the font file parses and has the Latin letters (its first face).
pub fn usable(path: &Path) -> Result<(), String> {
    usable_data(&std::fs::read(path).map_err(|e| e.to_string())?)
}

/// `usable` for font data in memory.
pub fn usable_data(data: &[u8]) -> Result<(), String> {
    let face = ttf_parser::Face::parse(data, 0).map_err(|e| e.to_string())?;
    match ('a'..='z').all(|c| face.glyph_index(c).is_some()) {
        true => Ok(()),
        false => Err("no Latin letters".into()),
    }
}

fn fc_match(pattern: &str) -> Option<Match> {
    let out = run(
        "fc-match",
        &[pattern, "--format=%{file}\n%{index}\n%{family}"],
    )?;
    let mut lines = out.lines();
    let path = PathBuf::from(lines.next()?.trim());
    let index = lines
        .next()
        .and_then(|i| i.trim().parse().ok())
        .unwrap_or(0);
    let families = lines.next().unwrap_or("").to_string();
    path.is_file().then_some(Match {
        path,
        index,
        families,
    })
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn family_matches(spec: &str, families: &str) -> bool {
    let want = normalize(spec);
    families.split(',').any(|f| normalize(f) == want)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_fonts_only_when_switched_on() {
        let off = Lookup::new(Path::new("/nonexistent"), false);
        assert_eq!(resolve("", &off), Ok(Source::Bundled("JetBrains Mono")));
        let names = list(&off);
        assert!(!names.contains(&SYSTEM_MONO.to_string()));
        assert!(names.iter().all(|n| is_bundled(n)), "{names:?}");
        let on = Lookup::new(Path::new("/nonexistent"), true);
        assert_eq!(list(&on)[0], SYSTEM_MONO);
    }

    #[test]
    fn family_match_ignores_case_and_spacing() {
        let fams = "JetBrainsMono Nerd Font,JetBrainsMono NF";
        assert!(family_matches("jetbrainsmono nerd font", fams));
        assert!(family_matches("JetBrainsMono-NF", fams));
        assert!(!family_matches("Fira Code", fams));
    }

    #[test]
    fn bundled_fonts_resolve_and_parse() {
        let dir = Path::new("/nonexistent");
        assert_eq!(
            resolve("fira code", &Lookup::new(dir, false)),
            Ok(Source::Bundled("Fira Code"))
        );
        assert!(list(&Lookup::new(dir, false)).contains(&"Cascadia Code".to_string()));
        for b in BUNDLED {
            let fonts: Vec<fontdue::Font> = b
                .files
                .iter()
                .map(|d| fontdue::Font::from_bytes(*d, Default::default()).unwrap())
                .collect();
            // Between them the subsets cover plain and extended Latin.
            for ch in ['a', 'Z', '?', 'ł', 'ő'] {
                assert!(
                    fonts.iter().any(|f| f.lookup_glyph_index(ch) != 0),
                    "{} lacks {ch}",
                    b.name
                );
            }
        }
    }

    #[test]
    fn fonts_dir_files_resolve_by_stem() {
        let dir = std::env::temp_dir().join(format!("ttyp-fonts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("MyFont.otf");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            resolve("MyFont", &Lookup::new(&dir, false)),
            Ok(Source::File(file.clone(), 0))
        );
        assert_eq!(
            resolve("myfont", &Lookup::new(&dir, false)),
            Ok(Source::File(file.clone(), 0))
        );
        assert_eq!(
            resolve(file.to_str().unwrap(), &Lookup::new(&dir, false)),
            Ok(Source::File(file, 0))
        );
        assert!(
            !list(&Lookup::new(&dir, false)).contains(&"MyFont".to_string()),
            "not a font: not offered"
        );
        let real = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts/fira-code-latin.ttf"
        );
        std::fs::copy(real, dir.join("Good.ttf")).unwrap();
        let ext = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts/fira-code-latin-ext.ttf"
        );
        std::fs::copy(ext, dir.join("NoLetters.ttf")).unwrap();
        let names = list(&Lookup::new(&dir, false));
        assert!(names.contains(&"Good".to_string()));
        assert!(!names.contains(&"NoLetters".to_string()));
        let upper = dir.join("Other.TTF");
        std::fs::write(&upper, b"x").unwrap();
        assert_eq!(
            resolve("Other", &Lookup::new(&dir, false)),
            Ok(Source::File(upper, 0))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod system_tests {
    use super::*;

    #[test]
    fn installed_families_resolve() {
        let t = std::time::Instant::now();
        let fams = system_families();
        eprintln!("{} families in {:?}", fams.len(), t.elapsed());
        for f in &fams {
            assert!(system_face(f).is_some(), "{f}");
        }
        assert!(system_face("").is_none());
    }
}
