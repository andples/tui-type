//! Real-font rendering for enlarged text via the kitty graphics protocol
//! (kitty, Ghostty, …). Every distinct glyph (character + colours) is
//! rasterized and uploaded once; each frame then only adds or removes
//! placements of those images, so a keystroke costs a few hundred bytes.
//! When images aren't available the UI falls back to block characters.

pub mod fonts;
pub mod kitty;
pub mod raster;

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::path::Path;
use std::thread::JoinHandle;

use ratatui::layout::Rect;

use crate::config::{Config, FontSize, Graphics};
use raster::Face;
pub use raster::{Glyph, LineGeom, Rgb};

/// Image ids are ours to pick; stay clear of small numbers other tools use.
const ID_BASE: u32 = 0x7474_7000;
/// Uploaded glyph images kept before starting afresh (theme previews can
/// otherwise pile up colour variants).
const MAX_IMAGES: usize = 1500;
/// Bytes of encoded glyph images kept for re-uploading.
const MAX_ENCODED_BYTES: usize = 8 << 20;

/// A request to draw one line of text over `area`.
#[derive(Debug, Clone)]
pub struct ImageLine {
    pub area: Rect,
    pub glyphs: Vec<Glyph>,
}

/// Pixel metrics the typing screen lays text out with.
#[derive(Debug, Clone, Copy)]
pub struct TextMetrics {
    pub geom: LineGeom,
    pub cell_w: u16,
    pub cell_h: u16,
}

/// Everything glyph images depend on besides the glyph itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RenderKey {
    px: u32,
    height: u32,
    cell: (u16, u16),
    generation: u64,
}

/// A glyph image ready to upload (`kitty::encode`).
struct Encoded {
    w: u32,
    h: u32,
    data: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placed {
    image: u32,
    pid: u32,
}

/// The loaded font. At startup it loads on a thread (resolving a system
/// font runs `fc-match`, and a big font takes a while to parse), so the
/// first frame doesn't wait for it unless that frame draws with it.
#[derive(Default)]
struct FaceSlot {
    face: OnceCell<Option<Face>>,
    loading: RefCell<Option<JoinHandle<Result<Loaded, String>>>>,
    /// Why the background load failed, until `Gfx::take_load_error`.
    error: RefCell<Option<String>>,
}

impl FaceSlot {
    fn ready(face: Face) -> Self {
        Self {
            face: OnceCell::from(Some(face)),
            ..Default::default()
        }
    }

    fn background(spec: String, lookup: fonts::Lookup) -> Self {
        let handle = std::thread::spawn(move || load(&spec, &lookup));
        Self {
            loading: RefCell::new(Some(handle)),
            ..Default::default()
        }
    }

    /// The face, waiting for a background load to finish if one is running.
    fn get(&self) -> Option<&Face> {
        self.face
            .get_or_init(|| {
                let handle = self.loading.borrow_mut().take()?;
                let result = handle.join().unwrap_or_else(|panic| {
                    let why = panic
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| panic.downcast_ref::<&str>().copied())
                        .unwrap_or("unknown panic");
                    Err(format!("loading the font failed: {why}"))
                });
                match result {
                    // A fallback face, with why the asked-for font isn't it.
                    Ok((face, warning)) => {
                        *self.error.borrow_mut() = warning;
                        Some(face)
                    }
                    Err(e) => {
                        *self.error.borrow_mut() = Some(e);
                        None
                    }
                }
            })
            .as_ref()
    }

    fn get_mut(&mut self) -> Option<&mut Face> {
        self.get();
        self.face.get_mut()?.as_mut()
    }

    /// No face, and none on the way.
    fn is_none(&self) -> bool {
        self.face.get().is_some_and(Option::is_none)
            || (self.face.get().is_none() && self.loading.borrow().is_none())
    }

    /// A background load is still running.
    fn is_loading(&self) -> bool {
        self.loading
            .borrow()
            .as_ref()
            .is_some_and(|h| !h.is_finished())
    }
}

/// A font shown for a look while `:font` hovers it, in place of the
/// configured one.
struct Preview {
    spec: String,
    /// The configured face and the setting it was loaded from.
    held: FaceSlot,
    held_spec: Option<String>,
}

/// Preview faces kept for going back and forth through the list.
const PREVIEW_CACHE: usize = 6;

pub struct Gfx {
    supported: bool,
    /// The `system_fonts` setting as last configured.
    system_fonts: bool,
    /// The first bundled font, which sets the word box's width whatever
    /// font draws in it (loaded on first use).
    reference: OnceCell<Option<Face>>,
    face: FaceSlot,
    /// The `font` setting `face` was loaded from (the hovered font's
    /// while previewing).
    font_spec: Option<String>,
    preview: Option<Preview>,
    /// Faces loaded for previews, most recent last.
    preview_cache: Vec<(String, Face)>,
    /// Fonts that failed to load for a preview, so they aren't retried.
    preview_failed: HashSet<String>,
    /// Bumped on every font load so old glyph images are dropped.
    generation: u64,
    /// Cell size in pixels.
    cell: Option<(u16, u16)>,
    /// What the uploaded images were rendered for.
    render_key: Option<RenderKey>,
    images: HashMap<Glyph, u32>,
    /// Every glyph rendered for `encoded_for` (px bits, height,
    /// generation), kept across purges: a resize clears the terminal's
    /// images, but they look the same and only need sending again.
    encoded: HashMap<Glyph, Encoded>,
    encoded_for: Option<(u32, u32, u64)>,
    encoded_bytes: usize,
    /// Live placements by absolute pixel position.
    placed: HashMap<(i64, u32), Placed>,
    /// Pixel width of each uploaded image, for cropping at the left edge.
    widths: HashMap<u32, u32>,
    next_image: u32,
    next_pid: u32,
}

impl Gfx {
    pub fn disabled() -> Self {
        Self {
            supported: false,
            system_fonts: false,
            reference: OnceCell::new(),
            face: FaceSlot::default(),
            font_spec: None,
            preview: None,
            preview_cache: Vec::new(),
            preview_failed: HashSet::new(),
            generation: 0,
            cell: None,
            render_key: None,
            images: HashMap::new(),
            encoded: HashMap::new(),
            encoded_for: None,
            encoded_bytes: 0,
            placed: HashMap::new(),
            widths: HashMap::new(),
            next_image: ID_BASE,
            next_pid: 1,
        }
    }

    /// Images on, with the first bundled font and `cell`-pixel cells.
    #[cfg(test)]
    pub(crate) fn for_tests(cell: (u16, u16)) -> Self {
        let mut g = Self::disabled();
        g.supported = true;
        g.cell = Some(cell);
        g.face = FaceSlot::ready(Face::from_files(fonts::BUNDLED[0].files).unwrap());
        g
    }

    /// Apply the `graphics` and `font` settings. On error (the font) images
    /// stay off and the caller should tell the user why; `blocks_reason`
    /// says when they are off for lack of a pixel size.
    pub fn configure(&mut self, config: &Config, fonts_dir: &Path) -> Result<(), String> {
        self.configure_with(config, fonts_dir, false)
    }

    /// `configure` for startup: the font loads on a thread, and a failure
    /// is reported later by `take_load_error`.
    pub fn configure_in_background(
        &mut self,
        config: &Config,
        fonts_dir: &Path,
    ) -> Result<(), String> {
        self.configure_with(config, fonts_dir, true)
    }

    fn configure_with(
        &mut self,
        config: &Config,
        fonts_dir: &Path,
        background: bool,
    ) -> Result<(), String> {
        // Choosing the hovered font keeps the face already loaded for it.
        match &self.preview {
            Some(p) if p.spec.eq_ignore_ascii_case(config.font.trim()) => {
                self.preview = None;
                self.preview_cache.clear();
                self.preview_failed.clear();
            }
            Some(_) => self.end_font_preview(),
            None => {}
        }
        self.supported = detect(config.graphics);
        self.system_fonts = config.system_fonts;
        if !self.supported {
            return Ok(());
        }
        let lookup = fonts::Lookup::new(fonts_dir, config.system_fonts);
        self.refresh_cell_size();
        if self.face.is_none() || self.font_spec.as_deref() != Some(config.font.as_str()) {
            self.face = FaceSlot::default();
            self.font_spec = None;
            self.face = if background {
                FaceSlot::background(config.font.clone(), lookup)
            } else {
                let (face, warning) = load(&config.font, &lookup)?;
                self.font_spec = Some(config.font.clone());
                self.generation += 1;
                self.face = FaceSlot::ready(face);
                // Drawn in the fallback font; the caller says why.
                return warning.map_or(Ok(()), Err);
            };
            self.font_spec = Some(config.font.clone());
            self.generation += 1;
        }
        Ok(())
    }

    /// Load the font again on the next `configure` (its files changed).
    pub fn forget_font(&mut self) {
        self.end_font_preview();
        self.font_spec = None;
    }

    /// Show text in the font `spec` names until `end_font_preview` (or in
    /// the configured font again for `None`). A font that can't be loaded
    /// is skipped and logged.
    pub fn preview_font(&mut self, spec: Option<&str>, fonts_dir: &Path) {
        if !self.supported {
            return;
        }
        let configured = match &self.preview {
            Some(p) => p.held_spec.as_deref(),
            None => self.font_spec.as_deref(),
        };
        let spec = spec
            .map(str::trim)
            .filter(|s| Some(*s) != configured && !self.preview_failed.contains(*s));
        if spec == self.preview.as_ref().map(|p| p.spec.as_str()) {
            return;
        }
        let Some(spec) = spec.map(str::to_string) else {
            self.restore_configured();
            return;
        };
        let face = match self.preview_cache.iter().position(|(s, _)| *s == spec) {
            Some(i) => self.preview_cache.remove(i).1,
            None => match load_checked(&spec, &fonts::Lookup::new(fonts_dir, self.system_fonts)) {
                Ok(face) => face,
                Err(e) => {
                    crate::errlog::log(crate::errlog::Level::Warn, "font", e);
                    self.preview_failed.insert(spec);
                    self.restore_configured();
                    return;
                }
            },
        };
        let shown = std::mem::replace(&mut self.face, FaceSlot::ready(face));
        let replaced = self.font_spec.replace(spec.clone());
        match &mut self.preview {
            Some(p) => {
                let old = std::mem::replace(&mut p.spec, spec);
                self.stash(old, shown);
            }
            None => {
                self.preview = Some(Preview {
                    spec,
                    held: shown,
                    held_spec: replaced,
                })
            }
        }
        self.generation += 1;
    }

    /// Whether text is drawn in the font `spec` names (the configured
    /// one, or a preview).
    pub fn shows(&self, spec: &str) -> bool {
        self.supported
            && self
                .font_spec
                .as_deref()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case(spec.trim()))
    }

    /// A font is being previewed.
    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Back to the configured font, forgetting the preview faces.
    pub fn end_font_preview(&mut self) {
        self.restore_configured();
        self.preview_cache.clear();
        self.preview_failed.clear();
    }

    fn restore_configured(&mut self) {
        let Some(p) = self.preview.take() else {
            return;
        };
        let shown = std::mem::replace(&mut self.face, p.held);
        self.font_spec = p.held_spec;
        self.stash(p.spec, shown);
        self.generation += 1;
    }

    fn stash(&mut self, spec: String, slot: FaceSlot) {
        if let Some(Some(face)) = slot.face.into_inner() {
            self.preview_cache.push((spec, face));
            if self.preview_cache.len() > PREVIEW_CACHE {
                self.preview_cache.remove(0);
            }
        }
    }

    /// Re-read the cell size (after a resize).
    pub fn refresh_cell_size(&mut self) {
        self.cell = crossterm::terminal::window_size().ok().and_then(|s| {
            let (cw, ch) = (
                s.width.checked_div(s.columns)?,
                s.height.checked_div(s.rows)?,
            );
            (cw > 0 && ch > 0).then_some((cw, ch))
        });
    }

    /// The startup font is still loading.
    pub fn loading(&self) -> bool {
        self.face.is_loading()
    }

    /// Why the startup font didn't load (text then uses a bundled font, or
    /// blocks if even that failed), once it has finished trying (waits for
    /// it when `wait`); reported once.
    pub fn take_load_error(&mut self, wait: bool) -> Option<String> {
        if !wait && self.face.is_loading() {
            return None;
        }
        self.face.get();
        let e = self.face.error.get_mut().take()?;
        if self.face.is_none() {
            self.font_spec = None;
        }
        Some(e)
    }

    /// The font's name and the characters drawn since the last call that
    /// it has no glyph for (each reported once per font).
    pub fn take_missing(&mut self) -> Option<(String, Vec<char>)> {
        // A previewed font's gaps are seen, not worth a notice.
        if self.preview.is_some() {
            return None;
        }
        // Never waits for a background load: nothing was drawn before it.
        let face = self.face.face.get_mut()?.as_mut()?;
        let missing = face.take_missing();
        (!missing.is_empty()).then(|| (face.name.clone(), missing))
    }

    /// Why text shows as block glyphs although the terminal has graphics.
    pub fn blocks_reason(&self) -> Option<&'static str> {
        (self.supported && self.cell.is_none())
            .then_some("terminal did not report its size in pixels; using block glyphs")
    }

    /// Whether the terminal speaks the protocol, even if no font loaded.
    pub fn supported(&self) -> bool {
        self.supported
    }

    /// Metrics for drawing `size` as images, or `None` to use cells.
    pub fn metrics(&self, size: FontSize) -> Option<TextMetrics> {
        if size.is_native() || !self.supported {
            return None;
        }
        let (face, (cell_w, cell_h)) = (self.face.get()?, self.cell?);
        let (_, rows) = size.cell_dims();
        Some(TextMetrics {
            geom: face.geom(rows as u32 * cell_h as u32),
            cell_w,
            cell_h,
        })
    }

    /// Average terminal columns a character of the reference font takes at
    /// `size`, so the word box keeps its width whichever font is chosen.
    pub fn reference_cols(&self, size: FontSize) -> Option<f32> {
        let m = self.metrics(size)?;
        let face = self
            .reference
            .get_or_init(|| Face::from_files(fonts::BUNDLED[0].files).ok())
            .as_ref()?;
        let px = face.geom(m.geom.height).px;
        Some(face.mean_advance(px) / m.cell_w as f32)
    }

    pub fn advance(&self, ch: char, px: f32) -> f32 {
        self.face.get().map_or(0.0, |f| f.advance(ch, px))
    }

    /// Measures many characters at `px` (`None` without a font).
    pub fn advancer(&self, px: f32) -> Option<raster::Advancer<'_>> {
        self.face.get().map(|f| f.advancer(px))
    }

    pub fn mean_advance(&self, px: f32) -> f32 {
        self.face.get().map_or(0.0, |f| f.mean_advance(px))
    }

    /// Make the screen show exactly `lines`, sending only the difference.
    pub fn present(&mut self, lines: &[ImageLine], out: &mut impl Write) -> io::Result<()> {
        let mut buf = Vec::new();
        let want = self.layout(lines, &mut buf);

        // Upload glyphs not seen before (with nothing to show, the font,
        // which may still be loading, isn't needed).
        if !want.is_empty()
            && let (Some(key), Some(face)) = (self.render_key, self.face.get_mut())
        {
            let geom = face.geom(key.height);
            let made_for = (key.px, key.height, key.generation);
            if self.encoded_for != Some(made_for) || self.encoded_bytes > MAX_ENCODED_BYTES {
                self.encoded.clear();
                self.encoded_bytes = 0;
                self.encoded_for = Some(made_for);
            }
            let fresh: HashSet<Glyph> = want
                .values()
                .filter(|g| !self.images.contains_key(g))
                .copied()
                .collect();
            for g in fresh {
                let bytes = &mut self.encoded_bytes;
                let img = self.encoded.entry(g).or_insert_with(|| {
                    let img = face.render_glyph(&g, geom);
                    let data = kitty::encode(&img.rgba);
                    *bytes += data.len();
                    Encoded {
                        w: img.w,
                        h: img.h,
                        data,
                    }
                });
                let id = self.next_image;
                self.next_image = self.next_image.wrapping_add(1).max(ID_BASE);
                kitty::transmit_encoded(&mut buf, id, img.w, img.h, &img.data);
                self.images.insert(g, id);
                self.widths.insert(id, img.w);
            }
        }

        // Drop placements that moved or changed, then add the new ones.
        let images = &self.images;
        self.placed.retain(|pos, p| {
            let keep = want.get(pos).and_then(|g| images.get(g)) == Some(&p.image);
            if !keep {
                kitty::delete_placement(&mut buf, p.image, p.pid);
            }
            keep
        });
        let (cw, ch) = self.cell.map_or((1, 1), |(w, h)| (w as u32, h as u32));
        let mut moved_cursor = false;
        for (pos, g) in &want {
            if self.placed.contains_key(pos) {
                continue;
            }
            let Some(&image) = self.images.get(g) else {
                continue;
            };
            if !moved_cursor {
                buf.extend_from_slice(kitty::SAVE_CURSOR);
                moved_cursor = true;
            }
            let pid = self.next_pid;
            self.next_pid = self.next_pid.wrapping_add(1).max(1);
            let (x, y) = *pos;
            // A glyph's left padding can reach past the screen edge; show
            // the part that's on screen rather than shifting it right.
            let (x, crop) = if x < 0 {
                let cut = x.unsigned_abs() as u32;
                let w = self.widths.get(&image).copied().unwrap_or(0);
                if cut >= w {
                    continue;
                }
                (0, Some((cut, w - cut)))
            } else {
                (x as u32, None)
            };
            kitty::place(&mut buf, image, pid, x / cw, y / ch, x % cw, y % ch, crop);
            self.placed.insert(*pos, Placed { image, pid });
        }
        if moved_cursor {
            buf.extend_from_slice(kitty::RESTORE_CURSOR);
        }

        if self.images.len() > MAX_IMAGES {
            self.render_key = None;
        }
        if !buf.is_empty() {
            out.write_all(&buf)?;
            out.flush()?;
        }
        Ok(())
    }

    /// Where every visible glyph goes, in absolute pixels. Purges uploaded
    /// images if they were rendered for a different size or font.
    fn layout(&mut self, lines: &[ImageLine], buf: &mut Vec<u8>) -> HashMap<(i64, u32), Glyph> {
        let mut want = HashMap::new();
        // No lines, no need for the font (which may still be loading).
        let Some(first) = lines.first() else {
            return want;
        };
        let (Some(face), Some((cw, ch))) = (self.face.get(), self.cell) else {
            return want;
        };
        let height = first.area.height as u32 * ch as u32;
        let geom = face.geom(height);
        let key = RenderKey {
            px: geom.px.to_bits(),
            height,
            cell: (cw, ch),
            generation: self.generation,
        };
        let pad = geom.pad();
        let advancer = face.advancer(geom.px);
        for line in lines {
            let (x0, y0) = (
                line.area.x as u32 * cw as u32,
                line.area.y as u32 * ch as u32,
            );
            let mut pen = 0.0f32;
            for g in &line.glyphs {
                let x = x0 as i64 + pen.round() as i64 - pad as i64;
                pen += advancer.advance(g.ch);
                if !g.is_blank() {
                    want.insert((x, y0), *g);
                }
            }
        }
        if self.render_key != Some(key) {
            self.purge(buf);
            self.render_key = Some(key);
        }
        want
    }

    /// Forget and delete every image (and so every placement).
    fn purge(&mut self, buf: &mut Vec<u8>) {
        for id in self.images.values() {
            kitty::delete(buf, *id);
        }
        self.images.clear();
        self.widths.clear();
        self.placed.clear();
    }

    /// Assume nothing on screen is current (e.g. the terminal was cleared).
    pub fn invalidate(&mut self) {
        self.render_key = None;
    }

    /// Remove every image we placed.
    pub fn clear(&mut self, out: &mut impl Write) -> io::Result<()> {
        let mut buf = Vec::new();
        self.purge(&mut buf);
        self.render_key = None;
        out.write_all(&buf)?;
        out.flush()
    }
}

/// A face to draw with, and why it isn't the one asked for.
type Loaded = (Face, Option<String>);

/// The font `spec` names, or the first bundled font when that can't be
/// used: block glyphs are only for terminals without images. Err only when
/// even the bundled font fails.
fn load(spec: &str, lookup: &fonts::Lookup) -> Result<Loaded, String> {
    let e = match load_checked(spec, lookup) {
        Ok(face) => return Ok((face, None)),
        Err(e) => e,
    };
    let fallback = fonts::BUNDLED[0].name;
    let face = load_checked(fallback, lookup).map_err(|_| e.clone())?;
    if spec.trim().is_empty() {
        // No font was asked for, so any working one will do.
        crate::errlog::log(
            crate::errlog::Level::Warn,
            "font",
            format!("{e}; using bundled {fallback}"),
        );
        return Ok((face, None));
    }
    Ok((face, Some(format!("{e}; using {fallback} instead (:font)"))))
}

/// Load the font `spec` names and check it can draw text.
fn load_checked(spec: &str, lookup: &fonts::Lookup) -> Result<Face, String> {
    let source = fonts::resolve(spec, lookup)?;
    let files = source.load()?;
    let faces: Vec<(&[u8], u32)> = files.iter().map(|(d, i)| (d.as_slice(), *i)).collect();
    let (short, name) = match &source {
        fonts::Source::Bundled(name) => (name.to_string(), format!("font `{name}`")),
        fonts::Source::Dir(dir) => (
            spec.trim().to_string(),
            format!("font `{}` ({})", spec.trim(), dir.display()),
        ),
        fonts::Source::File(path, _) => {
            let file = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            let name = if spec.trim().is_empty() {
                format!("system monospace font {}", path.display())
            } else if Path::new(spec.trim()) == path {
                format!("font {}", path.display())
            } else {
                format!("font `{}` ({})", spec.trim(), path.display())
            };
            let short = if spec.trim().is_empty() {
                file
            } else {
                spec.trim().to_string()
            };
            (short, name)
        }
    };
    let mut face = Face::from_faces(&faces).map_err(|e| format!("{name} can't be read: {e}"))?;
    // A font can parse and still have no letters (a symbols, icon or emoji
    // font, or the wrong face of a collection): every glyph would be a box.
    let missing: String = ('a'..='z')
        .chain('A'..='Z')
        .filter(|&c| !face.covers(c))
        .collect();
    match missing.len() {
        0 => {}
        26.. => {
            return Err(format!("{name} has no Latin letters (text would be boxes)"));
        }
        _ => {
            return Err(format!("{name} lacks the letters {missing}"));
        }
    }
    // Characters the font lacks come from a bundled font where it has them.
    if !matches!(source, fonts::Source::Bundled(_)) {
        for data in fonts::BUNDLED[0].files {
            face.add_fallback(data)?;
        }
    }
    face.name = short;
    Ok(face)
}

/// Terminals known to implement the kitty graphics protocol. Anything else,
/// including multiplexers (which swallow the escapes), falls back to block
/// glyphs.
fn detect(mode: Graphics) -> bool {
    match mode {
        Graphics::Off => false,
        Graphics::Kitty => {
            let var = |k: &str| std::env::var(k).unwrap_or_default();
            let term = var("TERM");
            if !var("TMUX").is_empty() || term.starts_with("screen") || term.starts_with("tmux") {
                return false;
            }
            term == "xterm-kitty"
                || term == "xterm-ghostty"
                || var("TERM_PROGRAM").eq_ignore_ascii_case("ghostty")
                || !var("KITTY_WINDOW_ID").is_empty()
                || !var("GHOSTTY_RESOURCES_DIR").is_empty()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gfx() -> Gfx {
        Gfx::for_tests((10, 20))
    }

    #[test]
    fn switching_the_previewed_font_redraws_every_glyph() {
        let mut g = gfx();
        let dir = Path::new("/nonexistent");
        let mut out = Vec::new();
        g.present(&[line("abc", 9)], &mut out).unwrap();
        for font in ["Cascadia Code", "Courier Prime", "Cascadia Code"] {
            g.preview_font(Some(font), dir);
            assert!(g.previewing());
            let mut out = Vec::new();
            g.present(&[line("abc", 9)], &mut out).unwrap();
            assert_eq!(count(&out, "a=t"), 3, "{font}: new uploads");
        }
        g.end_font_preview();
        let mut out = Vec::new();
        g.present(&[line("abc", 9)], &mut out).unwrap();
        assert_eq!(count(&out, "a=t"), 3, "configured font again");
    }

    fn line(text: &str, caret: usize) -> ImageLine {
        ImageLine {
            area: Rect::new(4, 2, 60, 2),
            glyphs: text
                .chars()
                .enumerate()
                .map(|(i, ch)| Glyph {
                    ch,
                    fg: [200, 200, 200],
                    bg: (i == caret).then_some([255, 200, 0]),
                    underline: false,
                })
                .collect(),
        }
    }

    fn count(out: &[u8], pat: &str) -> usize {
        String::from_utf8_lossy(out).matches(pat).count()
    }

    #[test]
    fn glyphs_upload_once_and_frames_send_only_changes() {
        let mut g = gfx();
        let mut out = Vec::new();
        g.present(&[line("aa bb", 0)], &mut out).unwrap();
        // Caret 'a', plain 'a', 'b': three images; four placements.
        assert_eq!(count(&out, "a=t,"), 3);
        assert_eq!(count(&out, "a=p,"), 4);

        out.clear();
        g.present(&[line("aa bb", 0)], &mut out).unwrap();
        assert!(out.is_empty(), "unchanged frame sends nothing");

        // Caret moves right: both variants already exist, so two
        // placements are swapped and nothing is uploaded.
        out.clear();
        g.present(&[line("aa bb", 1)], &mut out).unwrap();
        assert_eq!(count(&out, "a=t,"), 0);
        assert_eq!(count(&out, "d=i,"), 2);
        assert_eq!(count(&out, "a=p,"), 2);
    }

    #[test]
    fn clearing_and_size_changes_drop_images() {
        let mut g = gfx();
        let mut out = Vec::new();
        g.present(&[line("ab", 0)], &mut out).unwrap();
        out.clear();
        g.present(&[], &mut out).unwrap();
        assert_eq!(count(&out, "d=i,"), 2);

        out.clear();
        g.present(&[line("ab", 0)], &mut out).unwrap();
        let mut taller = line("ab", 0);
        taller.area.height = 3;
        out.clear();
        g.present(&[taller], &mut out).unwrap();
        assert_eq!(count(&out, "d=I,"), 2);
        assert_eq!(count(&out, "a=t,"), 2);

        out.clear();
        g.clear(&mut out).unwrap();
        assert_eq!(count(&out, "d=I,"), 2);
        assert!(g.placed.is_empty());
    }

    #[test]
    fn a_font_without_letters_is_an_error_not_boxes() {
        let dir = Path::new("/nonexistent");
        // Fontsource's Latin Extended subset has no plain a-z.
        let ext = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts/jetbrains-mono-latin-ext.ttf"
        );
        let e = load_checked(ext, &fonts::Lookup::new(dir, false))
            .err()
            .expect("an error");
        assert!(e.contains("no Latin letters"), "{e}");
        assert!(e.contains("jetbrains-mono-latin-ext.ttf"), "{e}");

        let junk = std::env::temp_dir().join(format!("ttyp-junk-{}.ttf", std::process::id()));
        std::fs::write(&junk, b"not a font").unwrap();
        let e = load_checked(junk.to_str().unwrap(), &fonts::Lookup::new(dir, false))
            .err()
            .expect("an error");
        assert!(e.contains("can't be read"), "{e}");
        std::fs::remove_file(&junk).unwrap();

        assert!(load_checked("JetBrains Mono", &fonts::Lookup::new(dir, false)).is_ok());

        // Drawn in a bundled font rather than blocks, with the reason.
        let (face, warning) = load(ext, &fonts::Lookup::new(dir, false)).unwrap();
        assert_eq!(face.name, fonts::BUNDLED[0].name);
        let warning = warning.expect("why");
        assert!(warning.contains("no Latin letters") && warning.contains("instead"));
        assert!(
            load("", &fonts::Lookup::new(dir, false))
                .unwrap()
                .1
                .is_none(),
            "nothing asked for, nothing to say"
        );
    }

    #[test]
    fn a_user_font_falls_back_to_a_bundled_one_for_what_it_lacks() {
        let dir = std::env::temp_dir().join(format!("ttyp-fallback-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Fira Code's Latin subset alone has no `ł`; JetBrains Mono's does.
        let latin = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts/fira-code-latin.ttf"
        );
        std::fs::copy(latin, dir.join("Mine.ttf")).unwrap();
        let (mut face, warning) = load("mine", &fonts::Lookup::new(&dir, false)).unwrap();
        assert_eq!(warning, None);
        assert_eq!(face.name, "mine");
        assert!(face.covers('ł'));
        assert!(!face.covers('ж'));
        let geom = face.geom(20);
        let g = raster::Glyph {
            ch: 'ж',
            fg: [0; 3],
            bg: None,
            underline: false,
        };
        face.render_glyph(&g, geom);
        assert_eq!(face.take_missing(), vec!['ж']);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn background_font_loads_on_first_use_and_reports_failure() {
        let dir = Path::new("/nonexistent");
        let mut g = gfx();
        g.face = FaceSlot::background("Fira Code".into(), fonts::Lookup::new(dir, false));
        assert!(g.metrics(FontSize::from_level(5)).is_some());
        assert_eq!(g.take_load_error(true), None);

        g.face = FaceSlot::background(
            "no such font, surely".into(),
            fonts::Lookup::new(dir, false),
        );
        g.font_spec = Some("no such font, surely".into());
        // Nothing to draw: the font isn't waited for.
        let mut out = Vec::new();
        g.present(&[], &mut out).unwrap();
        let e = g.take_load_error(true).expect("an error");
        assert!(e.contains("not found") && e.contains("instead"), "{e}");
        assert!(
            g.metrics(FontSize::from_level(5)).is_some(),
            "real text in the bundled font, not blocks"
        );
        assert_eq!(g.take_load_error(true), None, "reported once");
    }

    #[test]
    fn a_resize_sends_the_same_images_again_without_redrawing_them() {
        let mut g = gfx();
        let mut first = Vec::new();
        g.present(&[line("ab", 0)], &mut first).unwrap();
        assert_eq!(g.encoded.len(), 2);
        // The terminal cleared (a resize): everything goes again.
        g.invalidate();
        let mut again = Vec::new();
        g.present(&[line("ab", 0)], &mut again).unwrap();
        assert_eq!(count(&again, "a=t,"), 2);
        let payloads = |out: &[u8]| {
            let mut p: Vec<String> = String::from_utf8_lossy(out)
                .split("\x1b_G")
                .filter(|seg| seg.starts_with("a=t,"))
                .map(|seg| {
                    let data = seg.split_once(';').unwrap().1;
                    data.split_once("\x1b\\").unwrap().0.to_string()
                })
                .collect();
            p.sort();
            p
        };
        assert_eq!(payloads(&first), payloads(&again));
        // A different size is drawn afresh.
        let mut taller = line("ab", 0);
        taller.area.height = 3;
        g.present(&[taller], &mut Vec::new()).unwrap();
        assert_eq!(g.encoded_for.map(|k| k.1), Some(60));
        assert_eq!(g.encoded.len(), 2);
    }

    #[test]
    fn placements_use_cell_plus_pixel_offset() {
        let mut g = gfx();
        let mut out = Vec::new();
        g.present(&[line("x", usize::MAX)], &mut out).unwrap();
        let (&(x, y), _) = g.placed.iter().next().unwrap();
        let pad = g.face.get().unwrap().geom(40).pad();
        assert_eq!((x, y), (40 - pad as i64, 40));
        let s = String::from_utf8_lossy(&out);
        assert!(
            s.contains(&format!("\x1b[3;{}H", (40 - pad) / 10 + 1)),
            "{s:?}"
        );
        assert!(s.contains(&format!("X={},Y=0", (40 - pad) % 10)));
    }

    #[test]
    fn glyphs_at_the_left_edge_are_cropped_not_shifted() {
        let mut g = gfx();
        let mut out = Vec::new();
        let mut l = line("x", usize::MAX);
        l.area.x = 0;
        g.present(&[l], &mut out).unwrap();
        let pad = g.face.get().unwrap().geom(40).pad();
        assert_eq!(g.placed.keys().next().unwrap().0, -(pad as i64));
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains(&format!("x={pad},w=")), "{s:?}");
        assert!(s.contains("\x1b[3;1H"), "{s:?}");
    }
}
