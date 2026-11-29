//! Key event → Action mapping, per screen.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::Screen;
use super::action::{
    Action, BoardAction, CatalogAction, CustomAction, EditAction, HudAction, ListMove,
    ModuleAction, PlayersAction, ProfileAction, UserAction,
};
use super::misses::MissedRange;
use super::splash::SplashMenu;
use crate::test::Status;

/// Context needed to interpret a key.
#[derive(Debug, Clone, Copy)]
pub struct InputContext {
    pub screen: Screen,
    pub command_line_open: bool,
    pub slider_open: bool,
    pub test_status: Status,
    pub profile_menu: ProfileInput,
    /// The install screen is asking whether to remove something.
    pub catalog_confirm: bool,
    /// Something is typed in the install screen's search (space is text).
    pub catalog_searching: bool,
    /// The landing screen's intro is still being typed out.
    pub splash_playing: bool,
    /// What the landing screen offers.
    pub splash_menu: SplashMenu,
    /// The landing screen's screensaver is typing.
    pub splash_idle: bool,
    /// The results screen's new-best confetti is playing.
    pub celebrating: bool,
    /// The players screen's search has the keyboard.
    pub players_editing: bool,
    /// What the custom page and editor are doing with keys.
    pub custom: CustomInput,
    /// `:pm` is on (←/→ change how many words).
    pub practicing: bool,
}

/// Which part of the custom page or editor has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CustomInput {
    #[default]
    List,
    Searching,
    /// Asking y/n (remove, unpublish, or add the typed words).
    Confirm,
    /// Editor: typing the name or words.
    Typing,
    /// Editor: moving through the words.
    Words,
}

/// Which part of the profile screen has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileInput {
    List,
    ConfirmDelete,
    EditName,
    EditSettings,
}

pub fn map_key(key: KeyEvent, ctx: InputContext) -> Action {
    if key.kind == KeyEventKind::Release {
        return Action::Nop;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    // Global
    if ctrl && key.code == KeyCode::Char('c') {
        return Action::Quit;
    }
    if ctrl && key.code == KeyCode::Char('l') {
        return Action::Redraw;
    }
    if ctrl && matches!(key.code, KeyCode::Char('=') | KeyCode::Char('+')) {
        return Action::FontBigger;
    }
    if ctrl && matches!(key.code, KeyCode::Char('-') | KeyCode::Char('_')) {
        return Action::FontSmaller;
    }

    if ctx.slider_open {
        return map_slider(key);
    }
    if ctx.command_line_open {
        return map_command_line(key, ctrl, alt);
    }

    match ctx.screen {
        Screen::Typing
            if ctx.practicing
                && ctx.test_status == Status::Idle
                && matches!(key.code, KeyCode::Left | KeyCode::Right) =>
        {
            Action::PracticeStep(if key.code == KeyCode::Left { -1 } else { 1 })
        }
        Screen::Typing => map_typing(key, ctrl, alt, ctx.test_status),
        Screen::Splash if ctx.splash_idle => Action::IdleWake,
        Screen::Splash => map_splash(key, ctrl || alt, ctx.splash_playing, ctx.splash_menu),
        Screen::Results => match key.code {
            KeyCode::Tab | KeyCode::Enter => Action::Restart,
            KeyCode::Esc | KeyCode::Char(':') => Action::OpenCommandLine,
            KeyCode::Char('s') => Action::ShowStats,
            // The test just finished.
            KeyCode::Char('m') => Action::ShowMissed(Some(MissedRange::Last)),
            KeyCode::Char('?') => Action::ShowHelp,
            // Back to the words, like `:q` here; quitting is from there.
            KeyCode::Char('q') => Action::Restart,
            // Any other key just ends the confetti.
            _ if ctx.celebrating => Action::EndCelebration,
            _ => Action::Nop,
        },
        Screen::Profiles => map_profiles(key, ctx.profile_menu),
        Screen::Catalog => {
            map_catalog(key, ctrl || alt, ctx.catalog_confirm, ctx.catalog_searching)
        }
        Screen::Modules => map_modules(key),
        Screen::Hud => map_hud(key),
        Screen::Login => match key.code {
            KeyCode::Esc | KeyCode::Char('q') => Action::CancelLogin,
            KeyCode::Char(':') => Action::OpenCommandLine,
            _ => Action::Nop,
        },
        Screen::Leaderboard => map_leaderboard(key, ctrl),
        Screen::User => {
            use UserAction as U;
            let u = |a| Action::User(a);
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => u(U::Up),
                KeyCode::Down | KeyCode::Char('j') => u(U::Down),
                KeyCode::Home | KeyCode::Char('g') => u(U::Top),
                KeyCode::End | KeyCode::Char('G') => u(U::Bottom),
                KeyCode::Enter | KeyCode::Char(' ') => u(U::Open),
                KeyCode::Char('f') => u(U::Follow),
                KeyCode::Esc | KeyCode::Char('q') => u(U::Close),
                KeyCode::Char(':') => Action::OpenCommandLine,
                KeyCode::Char('?') => Action::ShowHelp,
                _ => Action::Nop,
            }
        }
        Screen::Players => map_players(key, ctrl || alt, ctx.players_editing),
        Screen::Custom => map_custom(key, ctrl || alt, ctx.custom),
        Screen::CustomEdit => map_custom_edit(key, ctrl || alt, ctx.custom),
        Screen::Graph => match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter | KeyCode::Char(' ') => {
                Action::Board(BoardAction::CloseGraph)
            }
            KeyCode::Char(':') => Action::OpenCommandLine,
            _ => Action::Nop,
        },
        Screen::Stats => match key.code {
            KeyCode::Esc
            | KeyCode::Char('q')
            | KeyCode::Tab
            | KeyCode::Enter
            | KeyCode::Char(' ') => Action::Back,
            KeyCode::Char(':') => Action::OpenCommandLine,
            KeyCode::Down | KeyCode::Char('j') => Action::History(ListMove::By(1)),
            KeyCode::Up | KeyCode::Char('k') => Action::History(ListMove::By(-1)),
            KeyCode::PageDown => Action::History(ListMove::Page(1)),
            KeyCode::PageUp => Action::History(ListMove::Page(-1)),
            KeyCode::Char('d') if ctrl => Action::History(ListMove::Page(1)),
            KeyCode::Char('u') if ctrl => Action::History(ListMove::Page(-1)),
            KeyCode::Home | KeyCode::Char('g') => Action::History(ListMove::Home),
            KeyCode::End | KeyCode::Char('G') => Action::History(ListMove::End),
            KeyCode::Char('m') => Action::ShowMissed(None),
            KeyCode::Char('?') => Action::ShowHelp,
            _ => Action::Nop,
        },
        Screen::Missed => match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter | KeyCode::Char(' ') => Action::Back,
            KeyCode::Char(':') => Action::OpenCommandLine,
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Tab => Action::MissedStep(1),
            KeyCode::Left | KeyCode::Char('h') | KeyCode::BackTab => Action::MissedStep(-1),
            KeyCode::Char(c @ '1'..='5') => {
                Action::ShowMissed(Some(MissedRange::ALL[c as usize - '1' as usize]))
            }
            KeyCode::Char('s') => Action::ShowStats,
            KeyCode::Char('?') => Action::ShowHelp,
            _ => Action::Nop,
        },
        Screen::Help => match key.code {
            KeyCode::Esc
            | KeyCode::Char('q')
            | KeyCode::Tab
            | KeyCode::Enter
            | KeyCode::Char(' ') => Action::Back,
            KeyCode::Char(':') => Action::OpenCommandLine,
            KeyCode::Down | KeyCode::Char('j') => Action::ScrollDown,
            KeyCode::Up | KeyCode::Char('k') => Action::ScrollUp,
            KeyCode::Char('?') => Action::ShowHelp,
            _ => Action::Nop,
        },
    }
}

fn map_typing(key: KeyEvent, ctrl: bool, alt: bool, status: Status) -> Action {
    match key.code {
        KeyCode::Esc => Action::OpenCommandLine,
        KeyCode::Tab => Action::Restart,
        // Backspace with ctrl/alt, ctrl+w and ctrl+h all delete a word —
        // terminals disagree on which one they send.
        KeyCode::Backspace if ctrl || alt => Action::DeleteWord,
        KeyCode::Char('w') | KeyCode::Char('h') if ctrl => Action::DeleteWord,
        KeyCode::Backspace => Action::Backspace,
        // `:` opens the command line only when it can't be test input.
        KeyCode::Char(':') if status != Status::Running => Action::OpenCommandLine,
        KeyCode::Char('?') if status != Status::Running => Action::ShowHelp,
        KeyCode::Char(c) if !ctrl && !alt => Action::TypeChar(c),
        _ => Action::Nop,
    }
}

/// The landing screen. While the intro plays the keys aren't on screen
/// yet, so a character is the start of a test; once they show, their
/// letters are taken and every other character still starts the test.
/// Other keys finish the intro first.
fn map_splash(key: KeyEvent, modified: bool, playing: bool, menu: SplashMenu) -> Action {
    if modified {
        return Action::Nop;
    }
    match key.code {
        KeyCode::Tab => return Action::CloseSplash,
        KeyCode::Char(':') => return Action::OpenCommandLine,
        KeyCode::Char('?') => return Action::ShowHelp,
        // Any letter just takes you to the words; it isn't typed.
        KeyCode::Char(c) if playing && c != ' ' => return Action::CloseSplash,
        _ if playing => return Action::SkipIntro,
        _ => {}
    }
    match (key.code, menu) {
        (KeyCode::Up, _) => Action::SplashMove(-1),
        (KeyCode::Down, _) => Action::SplashMove(1),
        // Enter runs whichever row is highlighted.
        (KeyCode::Enter, _) => Action::SplashChoose,
        (KeyCode::Char('l'), SplashMenu::LoggedOut) => Action::Login,
        (KeyCode::Char('d'), SplashMenu::LoggedIn) => Action::Daily,
        (KeyCode::Char('b'), SplashMenu::LoggedIn) => Action::ShowLeaderboard,
        (KeyCode::Esc | KeyCode::Char(' '), _) => Action::CloseSplash,
        (KeyCode::Char(_), _) => Action::CloseSplash,
        _ => Action::Nop,
    }
}

fn map_leaderboard(key: KeyEvent, ctrl: bool) -> Action {
    use BoardAction as B;
    let b = |a| Action::Board(a);
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => b(B::Up),
        KeyCode::Down | KeyCode::Char('j') => b(B::Down),
        KeyCode::Char('g') | KeyCode::Home => b(B::Top),
        KeyCode::Char('G') | KeyCode::End => b(B::Bottom),
        KeyCode::PageUp => b(B::PageUp),
        KeyCode::PageDown => b(B::PageDown),
        KeyCode::Char('u') if ctrl => b(B::PageUp),
        KeyCode::Char('d') if ctrl => b(B::PageDown),
        KeyCode::Tab | KeyCode::BackTab => b(B::SwitchBoard),
        KeyCode::Left => b(B::PrevMode),
        KeyCode::Right => b(B::NextMode),
        KeyCode::Char('l') => b(B::NextLanguage),
        KeyCode::Char('a') => b(B::NextPeriod),
        KeyCode::Char('[') => b(B::PrevDay),
        KeyCode::Char(']') => b(B::NextDay),
        KeyCode::Enter | KeyCode::Char(' ') => b(B::Open),
        KeyCode::Char('p') => b(B::Profile),
        KeyCode::Char('f') => b(B::ToggleFollowing),
        KeyCode::Esc | KeyCode::Char('q') => Action::Back,
        KeyCode::Char(':') => Action::OpenCommandLine,
        KeyCode::Char('?') => Action::ShowHelp,
        _ => Action::Nop,
    }
}

/// While the search is being typed, letters go to it and only arrows,
/// enter, tab and esc are keys; otherwise letters are shortcuts.
fn map_players(key: KeyEvent, modified: bool, editing: bool) -> Action {
    use PlayersAction as P;
    let p = Action::Players;
    match key.code {
        KeyCode::Up => return p(P::Up),
        KeyCode::Down => return p(P::Down),
        KeyCode::PageUp => return p(P::PageUp),
        KeyCode::PageDown => return p(P::PageDown),
        KeyCode::Enter => return p(P::Open),
        KeyCode::Tab | KeyCode::BackTab => return p(P::SwitchTab),
        KeyCode::Char('u') if modified && !editing => return p(P::PageUp),
        KeyCode::Char('d') if modified && !editing => return p(P::PageDown),
        _ => {}
    }
    if editing {
        return match key.code {
            KeyCode::Esc => p(P::StopEditing),
            KeyCode::Char('n') if modified => p(P::Down),
            KeyCode::Char('p') if modified => p(P::Up),
            KeyCode::Char('w') | KeyCode::Char('h') | KeyCode::Char('u') if modified => {
                p(P::SearchDeleteWord)
            }
            KeyCode::Backspace if modified => p(P::SearchDeleteWord),
            KeyCode::Backspace => p(P::SearchBackspace),
            KeyCode::Char(c) if !modified => p(P::SearchChar(c)),
            _ => Action::Nop,
        };
    }
    match key.code {
        KeyCode::Char('k') => p(P::Up),
        KeyCode::Char('j') => p(P::Down),
        KeyCode::Home | KeyCode::Char('g') => p(P::Top),
        KeyCode::End | KeyCode::Char('G') => p(P::Bottom),
        KeyCode::Char('p') | KeyCode::Char(' ') => p(P::Open),
        KeyCode::Char('f') => p(P::Follow),
        KeyCode::Char('/') | KeyCode::Char('s') => p(P::Edit),
        KeyCode::Left | KeyCode::Right | KeyCode::Char('h') | KeyCode::Char('l') => p(P::SwitchTab),
        KeyCode::Esc | KeyCode::Char('q') => p(P::Close),
        KeyCode::Char(':') => Action::OpenCommandLine,
        KeyCode::Char('?') => Action::ShowHelp,
        _ => Action::Nop,
    }
}

fn map_custom(key: KeyEvent, modified: bool, mode: CustomInput) -> Action {
    use CustomAction as C;
    let c = Action::Custom;
    match mode {
        CustomInput::Confirm => {
            return match key.code {
                KeyCode::Char('y') => c(C::Yes),
                _ => c(C::No),
            };
        }
        CustomInput::Searching => {
            return match key.code {
                KeyCode::Enter | KeyCode::Esc => c(C::StopSearch),
                KeyCode::Up => c(C::Up),
                KeyCode::Down => c(C::Down),
                KeyCode::Backspace => c(C::SearchBackspace),
                KeyCode::Char(ch) if !modified => c(C::SearchChar(ch)),
                _ => Action::Nop,
            };
        }
        _ => {}
    }
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => c(C::Up),
        KeyCode::Down | KeyCode::Char('j') => c(C::Down),
        KeyCode::Home | KeyCode::Char('g') => c(C::Top),
        KeyCode::End | KeyCode::Char('G') => c(C::Bottom),
        KeyCode::Enter | KeyCode::Char(' ') => c(C::Use),
        KeyCode::Char('n') | KeyCode::Char('a') => c(C::New),
        KeyCode::Char('e') => c(C::Edit),
        KeyCode::Char('x') | KeyCode::Char('d') | KeyCode::Delete => c(C::Remove),
        KeyCode::Char('p') => c(C::Publish),
        KeyCode::Char('u') => c(C::Unpublish),
        KeyCode::Char('/') | KeyCode::Char('s') => c(C::Search),
        KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => c(C::SwitchTab),
        KeyCode::Esc | KeyCode::Char('q') => c(C::Close),
        KeyCode::Char(':') => Action::OpenCommandLine,
        KeyCode::Char('?') => Action::ShowHelp,
        _ => Action::Nop,
    }
}

fn map_custom_edit(key: KeyEvent, modified: bool, mode: CustomInput) -> Action {
    use EditAction as E;
    let e = Action::CustomEdit;
    match mode {
        CustomInput::Confirm => match key.code {
            KeyCode::Char('y') | KeyCode::Enter => e(E::Yes),
            _ => e(E::No),
        },
        CustomInput::Words => match key.code {
            KeyCode::Up | KeyCode::Char('k') => e(E::Up),
            KeyCode::Down | KeyCode::Char('j') => e(E::Down),
            KeyCode::Char('x') | KeyCode::Char('d') | KeyCode::Delete | KeyCode::Backspace => {
                e(E::Remove)
            }
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('i') => e(E::ToggleFocus),
            KeyCode::Esc | KeyCode::Char('q') => e(E::Escape),
            _ => Action::Nop,
        },
        _ => match key.code {
            KeyCode::Enter => e(E::Enter),
            KeyCode::Esc => e(E::Escape),
            KeyCode::Tab | KeyCode::BackTab => e(E::ToggleFocus),
            KeyCode::Backspace if modified => e(E::DeleteWord),
            KeyCode::Char('w') | KeyCode::Char('h') | KeyCode::Char('u') if modified => {
                e(E::DeleteWord)
            }
            KeyCode::Backspace => e(E::Backspace),
            KeyCode::Char(ch) if !modified => e(E::Char(ch)),
            _ => Action::Nop,
        },
    }
}

/// The HUD is one line, so ←/→ move the highlighted item along it
/// (shift+↑/↓ and K/J too, for a list-minded hand).
fn map_hud(key: KeyEvent) -> Action {
    use HudAction as H;
    let h = Action::Hud;
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Up if shift => h(H::Shift(-1)),
        KeyCode::Down if shift => h(H::Shift(1)),
        KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('K') => h(H::Shift(-1)),
        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('J') => h(H::Shift(1)),
        KeyCode::Up | KeyCode::Char('k') => h(H::Move(-1)),
        KeyCode::Down | KeyCode::Char('j') => h(H::Move(1)),
        KeyCode::Home | KeyCode::Char('g') => h(H::Top),
        KeyCode::End | KeyCode::Char('G') => h(H::Bottom),
        KeyCode::Char(' ') | KeyCode::Char('x') | KeyCode::Enter => h(H::Toggle),
        KeyCode::Esc | KeyCode::Char('q') => Action::Back,
        KeyCode::Char(':') => Action::OpenCommandLine,
        KeyCode::Char('?') => Action::ShowHelp,
        _ => Action::Nop,
    }
}

/// Letters go to the search, so the other actions sit on arrows, enter
/// and ctrl.
fn map_modules(key: KeyEvent) -> Action {
    use ModuleAction as M;
    let m = Action::Modules;
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => m(M::Move(-1)),
        KeyCode::Down | KeyCode::Char('j') => m(M::Move(1)),
        KeyCode::Home | KeyCode::Char('g') => m(M::Top),
        KeyCode::End | KeyCode::Char('G') => m(M::Bottom),
        KeyCode::Char(' ') | KeyCode::Char('x') => m(M::Toggle),
        KeyCode::Char('a') => m(M::ToggleAll),
        KeyCode::Enter => m(M::Apply),
        KeyCode::Esc | KeyCode::Char('q') => m(M::Cancel),
        KeyCode::Char(':') => Action::OpenCommandLine,
        _ => Action::Nop,
    }
}

fn map_catalog(key: KeyEvent, modified: bool, confirm: bool, searching: bool) -> Action {
    use CatalogAction as C;
    let c = |a| Action::Catalog(a);
    if confirm {
        return match key.code {
            KeyCode::Char('y') => c(C::ConfirmRemove),
            _ => c(C::CancelRemove),
        };
    }
    match key.code {
        KeyCode::Char('s') if modified => c(C::Install),
        KeyCode::Char('d') if modified => c(C::Remove),
        KeyCode::Char('r') if modified => c(C::Refresh),
        KeyCode::Char('w') | KeyCode::Char('h') if modified => c(C::SearchDeleteWord),
        KeyCode::Backspace if modified => c(C::SearchDeleteWord),
        KeyCode::Char('n') if modified => c(C::Down),
        KeyCode::Char('p') if modified => c(C::Up),
        KeyCode::Up => c(C::Up),
        KeyCode::Down => c(C::Down),
        KeyCode::Home => c(C::Top),
        KeyCode::End => c(C::Bottom),
        KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => c(C::SwitchTab),
        KeyCode::Enter => c(C::Use),
        // Space is a selection key until a search is being typed.
        KeyCode::Char(' ') if !searching => c(C::Use),
        KeyCode::Delete => c(C::Remove),
        KeyCode::Backspace => c(C::SearchBackspace),
        KeyCode::Esc => c(C::Escape),
        KeyCode::Char(':') => Action::OpenCommandLine,
        KeyCode::Char('?') => Action::ShowHelp,
        KeyCode::Char(ch) if !modified => c(C::SearchChar(ch)),
        _ => Action::Nop,
    }
}

fn map_profiles(key: KeyEvent, mode: ProfileInput) -> Action {
    use ProfileAction as P;
    let p = |a| Action::Profile(a);
    // Arrows move everywhere; the editor's name row takes letters as text.
    match key.code {
        KeyCode::Up | KeyCode::BackTab => return p(P::Up),
        KeyCode::Down | KeyCode::Tab => return p(P::Down),
        _ => {}
    }
    match mode {
        ProfileInput::List => match key.code {
            KeyCode::Char('k') => p(P::Up),
            KeyCode::Char('j') => p(P::Down),
            KeyCode::Enter | KeyCode::Char(' ') => p(P::Toggle),
            KeyCode::Char('n') | KeyCode::Char('a') => p(P::New),
            KeyCode::Char('e') => p(P::Edit),
            KeyCode::Char('d') | KeyCode::Char('x') | KeyCode::Delete => p(P::Delete),
            KeyCode::Esc | KeyCode::Char('q') => Action::Back,
            KeyCode::Char(':') => Action::OpenCommandLine,
            KeyCode::Char('?') => Action::ShowHelp,
            _ => Action::Nop,
        },
        ProfileInput::ConfirmDelete => match key.code {
            KeyCode::Char('y') => p(P::ConfirmDelete),
            _ => p(P::CancelDelete),
        },
        ProfileInput::EditName => match key.code {
            KeyCode::Enter => p(P::Save),
            KeyCode::Esc => p(P::Cancel),
            KeyCode::Backspace => p(P::Backspace),
            KeyCode::Char(c) => p(P::Insert(c)),
            _ => Action::Nop,
        },
        ProfileInput::EditSettings => match key.code {
            KeyCode::Char('k') => p(P::Up),
            KeyCode::Char('j') => p(P::Down),
            KeyCode::Char(' ') | KeyCode::Char('x') => p(P::Check),
            KeyCode::Left | KeyCode::Char('h') => p(P::Cycle(-1)),
            KeyCode::Right | KeyCode::Char('l') => p(P::Cycle(1)),
            KeyCode::Char('u') => p(P::Capture),
            KeyCode::Char('A') => p(P::CaptureAll),
            KeyCode::Enter => p(P::Save),
            KeyCode::Esc | KeyCode::Char('q') => p(P::Cancel),
            _ => Action::Nop,
        },
    }
}

fn map_slider(key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Left
        | KeyCode::Down
        | KeyCode::Char('h')
        | KeyCode::Char('j')
        | KeyCode::Char('-') => Action::SliderDec,
        KeyCode::Right
        | KeyCode::Up
        | KeyCode::Char('l')
        | KeyCode::Char('k')
        | KeyCode::Char('+')
        | KeyCode::Char('=') => Action::SliderInc,
        KeyCode::Home | KeyCode::Char('0') => Action::SliderMin,
        KeyCode::End | KeyCode::Char('$') => Action::SliderMax,
        KeyCode::Enter | KeyCode::Char(' ') => Action::SliderConfirm,
        KeyCode::Esc | KeyCode::Char('q') => Action::SliderCancel,
        _ => Action::Nop,
    }
}

fn map_command_line(key: KeyEvent, ctrl: bool, alt: bool) -> Action {
    match key.code {
        KeyCode::Esc => Action::CloseCommandLine,
        KeyCode::Enter => Action::CmdSubmit,
        KeyCode::Tab => Action::CmdAccept,
        KeyCode::BackTab => Action::CmdSelectPrev,
        KeyCode::Down => Action::CmdSelectNext,
        KeyCode::Up => Action::CmdSelectPrev,
        KeyCode::Char('n') | KeyCode::Char('j') if ctrl => Action::CmdSelectNext,
        KeyCode::Char('p') | KeyCode::Char('k') if ctrl => Action::CmdSelectPrev,
        KeyCode::Backspace if ctrl || alt => Action::CmdDeleteWord,
        KeyCode::Char('w') | KeyCode::Char('h') if ctrl => Action::CmdDeleteWord,
        KeyCode::Char('u') if ctrl => Action::CmdDeleteWord,
        KeyCode::Backspace => Action::CmdBackspace,
        KeyCode::Left => Action::CmdLeft,
        KeyCode::Right => Action::CmdRight,
        KeyCode::Home => Action::CmdHome,
        KeyCode::End => Action::CmdEnd,
        KeyCode::Char('a') if ctrl => Action::CmdHome,
        KeyCode::Char('e') if ctrl => Action::CmdEnd,
        KeyCode::Char(c) if !ctrl && !alt => Action::CmdInsert(c),
        _ => Action::Nop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    fn ctx(screen: Screen, open: bool, status: Status) -> InputContext {
        InputContext {
            screen,
            command_line_open: open,
            slider_open: false,
            test_status: status,
            profile_menu: ProfileInput::List,
            catalog_confirm: false,
            catalog_searching: false,
            splash_playing: false,
            splash_menu: SplashMenu::Offline,
            splash_idle: false,
            celebrating: false,
            players_editing: false,
            custom: CustomInput::List,
            practicing: false,
        }
    }

    #[test]
    fn space_selects_on_lists_but_is_text_in_searches() {
        let space = key(KeyCode::Char(' '), KeyModifiers::NONE);
        let mut c = ctx(Screen::Catalog, false, Status::Idle);
        assert_eq!(map_key(space, c), Action::Catalog(CatalogAction::Use));
        c.catalog_searching = true;
        assert_eq!(
            map_key(space, c),
            Action::Catalog(CatalogAction::SearchChar(' '))
        );
        let c = ctx(Screen::Leaderboard, false, Status::Idle);
        assert_eq!(map_key(space, c), Action::Board(BoardAction::Open));
        let mut c = ctx(Screen::Players, false, Status::Idle);
        assert_eq!(map_key(space, c), Action::Players(PlayersAction::Open));
        c.players_editing = true;
        assert_eq!(
            map_key(space, c),
            Action::Players(PlayersAction::SearchChar(' '))
        );
        let c = ctx(Screen::Custom, false, Status::Idle);
        assert_eq!(map_key(space, c), Action::Custom(CustomAction::Use));
        let c = ctx(Screen::Typing, false, Status::Idle);
        assert_eq!(map_key(space, c), Action::TypeChar(' '));
    }

    #[test]
    fn arrows_resize_practice_only_before_typing() {
        let mut c = ctx(Screen::Typing, false, Status::Idle);
        let right = key(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(map_key(right, c), Action::Nop);
        c.practicing = true;
        assert_eq!(map_key(right, c), Action::PracticeStep(1));
        c.test_status = Status::Running;
        assert_eq!(map_key(right, c), Action::Nop);
    }

    #[test]
    fn the_custom_editor_types_words_and_asks() {
        let mut c = ctx(Screen::CustomEdit, false, Status::Idle);
        let k = |code| key(code, KeyModifiers::NONE);
        let e = Action::CustomEdit;
        c.custom = CustomInput::Typing;
        assert_eq!(map_key(k(KeyCode::Char('x')), c), e(EditAction::Char('x')));
        assert_eq!(map_key(k(KeyCode::Char(' ')), c), e(EditAction::Char(' ')));
        assert_eq!(map_key(k(KeyCode::Enter), c), e(EditAction::Enter));
        c.custom = CustomInput::Confirm;
        assert_eq!(map_key(k(KeyCode::Char('y')), c), e(EditAction::Yes));
        assert_eq!(map_key(k(KeyCode::Char('n')), c), e(EditAction::No));
        c.custom = CustomInput::Words;
        assert_eq!(map_key(k(KeyCode::Char('x')), c), e(EditAction::Remove));
        c.screen = Screen::Custom;
        c.custom = CustomInput::List;
        assert_eq!(
            map_key(k(KeyCode::Char('n')), c),
            Action::Custom(CustomAction::New)
        );
    }

    #[test]
    fn players_keys_depend_on_the_search_having_the_keyboard() {
        let mut c = ctx(Screen::Players, false, Status::Idle);
        let k = |code| key(code, KeyModifiers::NONE);
        let p = Action::Players;
        assert_eq!(map_key(k(KeyCode::Char('p')), c), p(PlayersAction::Open));
        assert_eq!(map_key(k(KeyCode::Enter), c), p(PlayersAction::Open));
        assert_eq!(map_key(k(KeyCode::Char('f')), c), p(PlayersAction::Follow));
        assert_eq!(map_key(k(KeyCode::Char('/')), c), p(PlayersAction::Edit));
        assert_eq!(map_key(k(KeyCode::Esc), c), p(PlayersAction::Close));
        c.players_editing = true;
        assert_eq!(
            map_key(k(KeyCode::Char('p')), c),
            p(PlayersAction::SearchChar('p'))
        );
        assert_eq!(map_key(k(KeyCode::Enter), c), p(PlayersAction::Open));
        assert_eq!(map_key(k(KeyCode::Down), c), p(PlayersAction::Down));
        assert_eq!(map_key(k(KeyCode::Esc), c), p(PlayersAction::StopEditing));
    }

    #[test]
    fn keys_end_the_confetti_and_still_work() {
        let mut c = ctx(Screen::Results, false, Status::Finished);
        let none = KeyModifiers::NONE;
        assert_eq!(map_key(key(KeyCode::Char('x'), none), c), Action::Nop);
        c.celebrating = true;
        assert_eq!(
            map_key(key(KeyCode::Char('x'), none), c),
            Action::EndCelebration
        );
        assert_eq!(
            map_key(key(KeyCode::Char(' '), none), c),
            Action::EndCelebration
        );
        assert_eq!(map_key(key(KeyCode::Tab, none), c), Action::Restart);
        assert_eq!(map_key(key(KeyCode::Char('s'), none), c), Action::ShowStats);
    }

    #[test]
    fn any_key_wakes_the_screensaver() {
        let mut c = ctx(Screen::Splash, false, Status::Idle);
        c.splash_idle = true;
        for code in [
            KeyCode::Char('d'),
            KeyCode::Tab,
            KeyCode::Enter,
            KeyCode::Esc,
        ] {
            assert_eq!(map_key(key(code, KeyModifiers::NONE), c), Action::IdleWake);
        }
    }

    fn splash(playing: bool, menu: SplashMenu, code: KeyCode) -> Action {
        let mut c = ctx(Screen::Splash, false, Status::Idle);
        c.splash_playing = playing;
        c.splash_menu = menu;
        map_key(key(code, KeyModifiers::NONE), c)
    }

    #[test]
    fn splash_intro_letters_go_to_the_words() {
        use SplashMenu as M;
        // The menu isn't showing yet: any letter, menu letters included,
        // just moves to the typing screen without being typed.
        for (menu, c) in [(M::LoggedOut, 'l'), (M::LoggedIn, 'd'), (M::Offline, 'x')] {
            assert_eq!(splash(true, menu, KeyCode::Char(c)), Action::CloseSplash);
        }
        for code in [
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Char(' '),
            KeyCode::Up,
        ] {
            assert_eq!(splash(true, M::LoggedOut, code), Action::SkipIntro);
        }
        assert_eq!(splash(true, M::Offline, KeyCode::Tab), Action::CloseSplash);
        assert_eq!(
            splash(true, M::Offline, KeyCode::Char(':')),
            Action::OpenCommandLine
        );
    }

    #[test]
    fn splash_menu_keys_follow_login_state() {
        use SplashMenu as M;
        let ch = KeyCode::Char;
        assert_eq!(
            splash(false, M::LoggedOut, KeyCode::Enter),
            Action::SplashChoose
        );
        assert_eq!(
            splash(false, M::LoggedIn, KeyCode::Down),
            Action::SplashMove(1)
        );
        assert_eq!(
            splash(false, M::LoggedIn, KeyCode::Up),
            Action::SplashMove(-1)
        );
        assert_eq!(splash(false, M::LoggedOut, ch('l')), Action::Login);
        // A letter that isn't a menu key moves to the words, untyped.
        assert_eq!(splash(false, M::LoggedOut, ch('d')), Action::CloseSplash);
        assert_eq!(splash(false, M::LoggedIn, ch('d')), Action::Daily);
        assert_eq!(splash(false, M::LoggedIn, ch('b')), Action::ShowLeaderboard);
        assert_eq!(splash(false, M::LoggedIn, ch('l')), Action::CloseSplash);
        assert_eq!(
            splash(false, M::Offline, KeyCode::Enter),
            Action::SplashChoose
        );
        assert_eq!(splash(false, M::Offline, ch('l')), Action::CloseSplash);
        assert_eq!(splash(false, M::Offline, ch('?')), Action::ShowHelp);
        assert_eq!(splash(false, M::Offline, KeyCode::Esc), Action::CloseSplash);
        assert_eq!(splash(false, M::Offline, KeyCode::Backspace), Action::Nop);
        let mut c = ctx(Screen::Splash, false, Status::Idle);
        c.splash_menu = M::LoggedIn;
        assert_eq!(
            map_key(key(KeyCode::Char('d'), KeyModifiers::CONTROL), c),
            Action::Nop
        );
        assert_eq!(
            map_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL), c),
            Action::Quit
        );
    }

    #[test]
    fn colon_is_input_while_running() {
        let c = ctx(Screen::Typing, false, Status::Running);
        assert_eq!(
            map_key(key(KeyCode::Char(':'), KeyModifiers::NONE), c),
            Action::TypeChar(':')
        );
        let c = ctx(Screen::Typing, false, Status::Idle);
        assert_eq!(
            map_key(key(KeyCode::Char(':'), KeyModifiers::NONE), c),
            Action::OpenCommandLine
        );
    }

    #[test]
    fn word_delete_variants() {
        let c = ctx(Screen::Typing, false, Status::Running);
        for k in [
            key(KeyCode::Backspace, KeyModifiers::CONTROL),
            key(KeyCode::Backspace, KeyModifiers::ALT),
            key(KeyCode::Char('w'), KeyModifiers::CONTROL),
        ] {
            assert_eq!(map_key(k, c), Action::DeleteWord);
        }
    }

    #[test]
    fn profile_name_row_takes_letters() {
        let mut c = ctx(Screen::Profiles, false, Status::Idle);
        let j = key(KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(map_key(j, c), Action::Profile(ProfileAction::Down));
        c.profile_menu = ProfileInput::EditName;
        assert_eq!(map_key(j, c), Action::Profile(ProfileAction::Insert('j')));
        c.profile_menu = ProfileInput::ConfirmDelete;
        assert_eq!(map_key(j, c), Action::Profile(ProfileAction::CancelDelete));
    }

    #[test]
    fn command_line_captures_keys() {
        let c = ctx(Screen::Typing, true, Status::Running);
        assert_eq!(
            map_key(key(KeyCode::Char('x'), KeyModifiers::NONE), c),
            Action::CmdInsert('x')
        );
        assert_eq!(
            map_key(key(KeyCode::Enter, KeyModifiers::NONE), c),
            Action::CmdSubmit
        );
        assert_eq!(
            map_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL), c),
            Action::Quit
        );
    }
}
