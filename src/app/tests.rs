//! App-level tests over a scratch config and data dir.

use std::time::{Duration, Instant};

use super::{Action, App, Screen, TIMER_TICK};
use crate::config::Paths;

/// Paths in a fresh temp dir holding `config` and `history` copies of
/// one history line.
pub(super) fn scratch(name: &str, config: &str, history: usize) -> Paths {
    let dir = std::env::temp_dir().join(format!("ttyp-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (c, d) = (dir.join("config"), dir.join("data"));
    std::fs::create_dir_all(&c).unwrap();
    std::fs::create_dir_all(&d).unwrap();
    // Tests don't depend on the terminal they run in.
    let config = match config.contains("graphics") {
        true => config.to_string(),
        false => format!("graphics = \"off\"\n{config}"),
    };
    std::fs::write(c.join("config.toml"), config).unwrap();
    let line = r#"{"schema":4,"ts":"2026-09-18T12:19:41Z","mode":{"time":60},"language":"english","punctuation":false,"numbers":false,"wpm":78.3,"raw":96.3,"acc":96.6,"consistency":58.0,"chars":{"correct":177,"incorrect":8,"extra":1,"missed":3},"duration_s":60.0,"missed_chars":{"a":2,"e":1},"typed_chars":{"a":20,"e":30,"t":12}}"#;
    let lines: String = (0..history).map(|_| format!("{line}\n")).collect();
    std::fs::write(d.join("history.jsonl"), lines).unwrap();
    Paths::from_dirs(&c, &d)
}

/// An offline app on the typing screen, with `extra` config lines.
fn app(name: &str, extra: &str) -> App {
    app_with_history(name, extra, 0)
}

/// Starts on the typing screen unless `extra` turns the splash on.
fn app_with_history(name: &str, extra: &str, history: usize) -> App {
    let splash = if extra.contains("splash") {
        ""
    } else {
        "splash = false\n"
    };
    let config = format!("server = \"\"\nupdate_check = false\n{splash}{extra}\n");
    App::new(scratch(name, &config, history), None).unwrap()
}

/// As if a frame had just been drawn.
fn drawn(app: &mut App) {
    app.drawn_clock = app.clock_view(Instant::now());
    app.dirty = false;
}

#[test]
fn a_timed_test_wakes_on_the_second_unless_live_readouts_need_more() {
    let mut a = app("wake", "[mode]\ntime = 30");
    assert_eq!(a.clock_wake(Instant::now()), None, "not running");
    a.dispatch(Action::TypeChar('x'));
    let wake = a.clock_wake(Instant::now()).unwrap();
    assert!(wake > Duration::from_millis(1) && wake <= Duration::from_millis(1001));

    let mut a = app("wake-wpm", "hud = [\"timer\", \"wpm\"]\n[mode]\ntime = 30");
    a.dispatch(Action::TypeChar('x'));
    assert_eq!(a.clock_wake(Instant::now()), Some(TIMER_TICK));

    let mut a = app("wake-raw", "hud = [\"raw\"]\n[mode]\nwords = 10");
    a.dispatch(Action::TypeChar('x'));
    assert_eq!(
        a.clock_wake(Instant::now()),
        Some(TIMER_TICK),
        "raw wpm falls too"
    );

    // Accuracy and errors only change on keys.
    let mut a = app(
        "wake-acc",
        "hud = [\"acc\", \"errors\"]\n[mode]\nwords = 10",
    );
    a.dispatch(Action::TypeChar('x'));
    assert_eq!(a.clock_wake(Instant::now()), None);
    let mut a = app(
        "wake-acc-time",
        "hud = [\"acc\", \"errors\"]\n[mode]\ntime = 30",
    );
    a.dispatch(Action::TypeChar('x'));
    let wake = a.clock_wake(Instant::now()).unwrap();
    assert!(wake > TIMER_TICK, "a timed test still ends on its second");

    let mut a = app("wake-words", "[mode]\nwords = 10");
    a.dispatch(Action::TypeChar('x'));
    assert_eq!(
        a.clock_wake(Instant::now()),
        None,
        "words mode has no clock"
    );
}

#[test]
fn ticks_that_change_nothing_on_screen_draw_nothing() {
    let mut a = app("tick", "[mode]\ntime = 30");
    a.dispatch(Action::TypeChar('x'));
    drawn(&mut a);
    a.dispatch(Action::Tick);
    assert!(!a.dirty, "the timer hasn't turned");

    // The drawn timer is out of date: redraw.
    if let Some(super::ClockView::Typing { hud, .. }) = &mut a.drawn_clock {
        hud[0] = "31".into();
    }
    a.dispatch(Action::Tick);
    assert!(a.dirty);

    // A notice running out redraws too.
    drawn(&mut a);
    a.notice = Some(("hi".into(), Instant::now() - Duration::from_secs(60)));
    a.dispatch(Action::Tick);
    assert!(a.dirty && a.notice.is_none());

    // Keys always draw.
    drawn(&mut a);
    a.dispatch(Action::TypeChar('y'));
    assert!(a.dirty);
}

#[test]
fn the_pace_target_follows_new_runs() {
    let mut a = app_with_history("pace", "pace = \"pb\"\n[mode]\ntime = 60", 3);
    assert_eq!(a.pace_target(), Some(78.3));
    assert_eq!(a.pace_target(), Some(78.3), "from the memo");
    let mut faster = a.stats.all()[0].clone();
    faster.wpm = 101.0;
    a.stats.append(&faster).unwrap();
    assert_eq!(a.pace_target(), Some(101.0));
    a.config.pace = crate::config::Pace::Wpm(50);
    assert_eq!(a.pace_target(), Some(50.0));
}

#[test]
fn other_screens_redraw_on_ticks_only_while_they_animate() {
    let mut a = app("still", "[mode]\ntime = 30");
    a.dispatch(Action::ShowStats);
    drawn(&mut a);
    a.dispatch(Action::Tick);
    assert!(!a.dirty, "the stats screen doesn't move");

    let mut a = app("splash", "splash = true");
    assert_eq!(a.screen, Screen::Splash);
    drawn(&mut a);
    assert_eq!(a.drawn_clock, None, "the intro plays");
    a.dispatch(Action::Tick);
    assert!(a.dirty);
    a.dispatch(Action::SkipIntro);
    drawn(&mut a);
    a.dispatch(Action::Tick);
    assert!(!a.dirty, "the landing screen waits");
}

#[test]
fn out_of_range_config_values_are_clamped_not_fatal() {
    let mut a = app("clamp", "font_size = 0\n[mode]\nwords = 0");
    assert_eq!(a.config.mode, crate::test::mode::Mode::Words(1));
    assert_eq!(a.config.font_size, 1);
    let notice = a.notice_text().unwrap().to_string();
    assert!(
        notice.contains("words 0") || notice.contains("font_size"),
        "{notice}"
    );
    // The first key used to index an empty word list.
    a.dispatch(Action::TypeChar('x'));
    // And the slider subtracted below its minimum.
    a.open_slider(super::SliderTarget::FontSize);
    assert_eq!(a.slider.unwrap().value, 1);
}

#[test]
fn a_language_left_with_no_words_falls_back_to_english() {
    let paths = scratch(
        "empty-pool",
        "server = \"\"\nupdate_check = false\nsplash = false\nlanguage = \"x\"\ntrim_syntax = true\n",
        0,
    );
    std::fs::create_dir_all(&paths.languages_dir).unwrap();
    std::fs::write(
        paths.languages_dir.join("x.toml"),
        "name = \"x\"\nwords = [\"()\"]\ntrim = [\"()\"]\n",
    )
    .unwrap();
    let mut a = App::new(paths, None).unwrap();
    let english = a.languages.get("english").unwrap().words.clone();
    assert!(a.engine.words().iter().all(|w| {
        let t: String = w.target.iter().collect();
        english.contains(&t)
    }));
    assert!(
        a.notice_text().unwrap().contains("no words"),
        "{:?}",
        a.notice_text()
    );
    a.dispatch(Action::TypeChar('x'));
}

#[test]
fn a_custom_set_of_blank_words_falls_back_to_english() {
    let paths = scratch(
        "blank-custom",
        "server = \"\"\nupdate_check = false\nsplash = false\ncustom = \"blank\"\n",
        0,
    );
    std::fs::create_dir_all(&paths.custom_dir).unwrap();
    std::fs::write(
        paths.custom_dir.join("blank.toml"),
        "name = \"blank\"\nwords = [\"\", \" \"]\n",
    )
    .unwrap();
    let mut a = App::new(paths, None).unwrap();
    assert!(a.notice_text().unwrap().contains("blank words"));
    assert!(!a.engine.words().is_empty());
    a.dispatch(Action::TypeChar('x'));
}

#[test]
fn a_queued_daily_the_server_turns_down_leaves_the_queue() {
    use crate::online::{OnlineError, queue};
    use ttyp_core::api::SubmitRequest;

    let mut a = app("queue-rejected", "");
    let dir = a.paths.queue_dir.clone();
    let body = SubmitRequest {
        daily_id: 7,
        keylog: vec![],
        start_id: None,
    };
    let date = "2026-10-18".to_string();
    let path = queue::save(
        &dir,
        &queue::Queued {
            date: date.clone(),
            request: body.clone(),
        },
    )
    .unwrap();

    // Offline again, or the server is down: it stays for the next start.
    let down = OnlineError::Unreachable("offline".into());
    a.submitted(body.clone(), date.clone(), Some(&path), Err(down));
    let bad_gateway = OnlineError::Server {
        status: 502,
        message: "http 502".into(),
    };
    a.submitted(body.clone(), date.clone(), Some(&path), Err(bad_gateway));
    assert!(path.exists());

    // Refused: removed, and the reason shown.
    let refused = OnlineError::Server {
        status: 409,
        message: "already submitted".into(),
    };
    a.submitted(body, date, Some(&path), Err(refused));
    assert!(!path.exists());
    assert!(queue::load(&dir).is_empty());
    let notice = a.notice_text().unwrap_or_default();
    assert!(
        notice.contains("rejected") && notice.contains("already submitted"),
        "{notice}"
    );
}

/// `app` as if logged in, with `base` as the state last agreed with the
/// server. Nothing reaches a server: a push only marks the sync busy.
fn synced_app(name: &str, base: ttyp_core::sync::Configs) -> App {
    use crate::online::{Client, Online};
    let mut a = app(name, "");
    a.online = Some(Online::new(
        Client::new("http://127.0.0.1:9", Some("token".into())),
        None,
    ));
    a.synced = Some(crate::online::sync::Synced {
        rev: 1,
        configs: base,
    });
    a
}

fn remote(files: &[(&str, &str)], active: &[&str]) -> ttyp_core::sync::ConfigSync {
    ttyp_core::sync::ConfigSync {
        rev: 2,
        configs: ttyp_core::sync::Configs {
            files: files
                .iter()
                .map(|(n, t)| (n.to_string(), t.to_string()))
                .collect(),
            active: active.iter().map(|n| n.to_string()).collect(),
        },
    }
}

#[test]
fn a_synced_config_with_a_newer_setting_stays_on() {
    // A newer ttyp synced `dark` with a setting this one doesn't know.
    let text = "theme = \"nord\"\nsparkle = \"gold\" # newer ttyp\n";
    let mut a = synced_app("sync-unknown", Default::default());
    let server = remote(&[("dark", text)], &["dark"]);
    a.configs_reply(None, Ok(server.clone()));

    assert_eq!(a.config.profiles, ["dark"]);
    assert_eq!(a.config.theme, "nord", "what it knows is applied");
    let on_disk = std::fs::read_to_string(a.paths.profiles_dir.join("dark.toml")).unwrap();
    assert_eq!(on_disk, text);
    // This machine now agrees with the server: nothing to push, so no
    // deactivation goes back to the newer machine.
    assert_eq!(
        crate::online::sync::local_configs(&a.paths.profiles_dir, &a.config.profiles).unwrap(),
        server.configs
    );
    assert!(!a.config_sync_busy, "nothing was pushed");

    // An unrelated change and a restart keep it on.
    a.config.zen = true;
    a.save_config();
    assert_eq!(a.config.profiles, ["dark"]);
    assert!(!a.config_sync_busy);
    let again = App::new(a.paths.clone(), None).unwrap();
    assert_eq!(again.config.profiles, ["dark"]);
}

#[test]
fn a_synced_config_that_does_not_load_is_reported_not_switched_off() {
    let mut a = synced_app("sync-broken", Default::default());
    let server = remote(
        &[("odd", "theme = 3\n"), ("fast", "zen = true\n")],
        &["odd", "fast"],
    );
    a.configs_reply(None, Ok(server.clone()));

    assert_eq!(a.config.profiles, ["odd", "fast"]);
    assert!(a.config.zen);
    let notice = a.notice_text().unwrap_or_default();
    assert!(notice.contains("odd"), "{notice}");
    assert_eq!(
        crate::online::sync::local_configs(&a.paths.profiles_dir, &a.config.profiles).unwrap(),
        server.configs
    );
    assert!(!a.config_sync_busy, "nothing was pushed");
}

/// Draws a frame the way `App::draw` does; returns the real-font lines.
fn frame_images(a: &mut App) -> Vec<crate::gfx::ImageLine> {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    a.sync_font_preview();
    let mut images = Vec::new();
    term.draw(|f| images = crate::ui::render(f, a)).unwrap();
    a.gfx.present(&images, &mut Vec::new()).unwrap();
    images
}

#[test]
fn the_font_palette_previews_the_highlighted_font() {
    let mut a = app("font-preview", "font_size = 1");
    a.gfx = crate::gfx::Gfx::for_tests((10, 22));
    assert!(frame_images(&mut a).is_empty(), "terminal font: no images");

    a.dispatch(Action::OpenCommandLine);
    for c in "font cascadia".chars() {
        a.dispatch(Action::CmdInsert(c));
    }
    let images = frame_images(&mut a);
    assert!(a.gfx.previewing());
    let sample: String = images
        .iter()
        .flat_map(|l| &l.glyphs)
        .map(|g| g.ch)
        .collect();
    assert!(sample.starts_with("the quick brown fox"), "{sample}");

    // Moving the highlight previews the next font.
    a.dispatch(Action::CmdSelectNext);
    frame_images(&mut a);
    assert!(a.gfx.previewing());

    // Leaving puts the configured font back.
    a.dispatch(Action::CloseCommandLine);
    assert!(frame_images(&mut a).is_empty());
    assert!(!a.gfx.previewing());
    assert_eq!(a.config.font, "");
}

#[test]
fn choosing_a_previewed_font_keeps_it() {
    let mut a = app("font-choose", "font_size = 1");
    a.gfx = crate::gfx::Gfx::for_tests((10, 22));
    a.dispatch(Action::OpenCommandLine);
    for c in "font cascadia".chars() {
        a.dispatch(Action::CmdInsert(c));
    }
    frame_images(&mut a);
    a.dispatch(Action::CmdSubmit);
    frame_images(&mut a);
    assert_eq!(a.config.font, "Cascadia Code");
    assert!(!a.gfx.previewing());
}

#[test]
fn the_word_box_keeps_its_width_whatever_the_font() {
    let mut a = app("font-width", "font_size = 3");
    a.gfx = crate::gfx::Gfx::for_tests((10, 22));
    let width = a.typing_width();
    let dir = a.paths.fonts_dir.clone();
    a.gfx.preview_font(Some("Courier Prime"), &dir);
    assert!(a.gfx.previewing());
    let own = a.glyph_cols(a.config.font_size()) * a.config.line_chars() as f32;
    assert_ne!(own.ceil() as u16, width, "the fonts differ in width");
    assert_eq!(a.typing_width(), width);
}

/// Apply catalogue downloads until none are left.
fn finish_downloads(a: &mut App) {
    let start = Instant::now();
    while a.fetcher.as_ref().is_some_and(|f| f.busy()) {
        assert!(start.elapsed() < Duration::from_secs(10), "download hung");
        std::thread::yield_now();
        a.drain_catalog();
    }
}

#[test]
fn fonts_install_from_the_catalogue_and_come_off_again() {
    let catalog = concat!(env!("CARGO_MANIFEST_DIR"), "/catalog");
    let mut a = app("font-install", &format!("catalog = \"{catalog}\""));
    a.execute(crate::command::Command::Install(Some("victor mono".into())));
    finish_downloads(&mut a);
    let dir = a.paths.fonts_dir.join("Victor Mono");
    assert!(dir.join("latin.ttf").is_file(), "{:?}", a.notice_text());
    assert!(dir.join("LICENSE").is_file());
    assert_eq!(a.config.font, "Victor Mono", "installed and used");
    assert!(a.completions.fonts().contains(&"Victor Mono".to_string()));
    assert!(
        crate::gfx::fonts::resolve(
            "Victor Mono",
            &crate::gfx::fonts::Lookup::new(&a.paths.fonts_dir, false)
        )
        .is_ok()
    );

    a.execute(crate::command::Command::Uninstall("Victor Mono".into()));
    assert!(!dir.exists());
    assert_eq!(a.config.font, "", "back to the system monospace");
    assert!(!a.completions.fonts().contains(&"Victor Mono".to_string()));
}

#[test]
fn a_config_naming_a_font_that_moved_to_the_catalogue_gets_it_installed() {
    let catalog = concat!(env!("CARGO_MANIFEST_DIR"), "/catalog");
    let paths = scratch(
        "font-moved",
        &format!(
            "server = \"http://127.0.0.1:9\"\nupdate_check = false\nsplash = false\ncatalog = \"{catalog}\"\nfont = \"Geist Mono\"\n"
        ),
        0,
    );
    let mut a = App::new(paths, None).unwrap();
    assert!(a.install_missing());
    finish_downloads(&mut a);
    assert!(a.paths.fonts_dir.join("Geist Mono").is_dir());
    assert_eq!(a.config.font, "Geist Mono");
}

#[test]
fn the_fonts_tab_previews_fonts_before_they_are_installed() {
    let catalog = concat!(env!("CARGO_MANIFEST_DIR"), "/catalog");
    let mut a = app("font-tab", &format!("catalog = \"{catalog}\""));
    a.dispatch(Action::ShowCatalog);
    finish_downloads(&mut a);
    a.catalog_menu.tab = crate::catalog::Kind::Font;
    // The first row is a catalogue font: fetched for its preview only.
    a.dispatch(Action::Catalog(super::action::CatalogAction::Top));
    let first = a.catalog_menu.selected(&a.themes, &a.languages).unwrap();
    assert_eq!(first.status, crate::catalog::ItemStatus::Available);
    assert_eq!(a.font_tab_spec(), None);
    a.sync_font_preview();
    finish_downloads(&mut a);
    let spec = a.font_tab_spec().expect("downloaded for the preview");
    assert!(spec.starts_with(a.paths.font_previews_dir.to_str().unwrap()));
    assert!(
        !a.paths.fonts_dir.join(&first.name).exists(),
        "not installed"
    );
    assert!(crate::gfx::fonts::resolve(&spec, &crate::gfx::fonts::Lookup::default()).is_ok());
}

#[test]
fn space_picks_what_enter_would_where_it_isnt_text() {
    // The palette: after ↑/↓, space takes the highlighted command, then
    // the highlighted value.
    let mut a = app("space-palette", "");
    a.dispatch(Action::OpenCommandLine);
    for c in "fonts".chars() {
        a.dispatch(Action::CmdInsert(c));
    }
    a.dispatch(Action::CmdInsert(' '));
    assert_eq!(a.cmdline.input, "fonts ", "not arrowed: just a space");
    a.dispatch(Action::CloseCommandLine);
    a.dispatch(Action::OpenCommandLine);
    for c in "font".chars() {
        a.dispatch(Action::CmdInsert(c));
    }
    a.dispatch(Action::CmdSelectNext);
    a.dispatch(Action::CmdSelectPrev);
    a.dispatch(Action::CmdInsert(' '));
    assert_eq!(a.cmdline.input, "font ");
    a.dispatch(Action::CmdSelectNext);
    let want = a.cmdline.selected().unwrap().label.clone();
    a.dispatch(Action::CmdInsert(' '));
    assert!(!a.cmd_open);
    assert_eq!(a.config.font, want);
}
