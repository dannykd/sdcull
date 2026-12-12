//! SDCull's UI on Rune: Home (cards), Cull (the swipe deck), Review & finish (trash + export),
//! and the Cloud settings sheet.
//!
//! Headless: `sdcull --list-scenes`, `sdcull --snap out.png --scene cull --size 1200x800`.

mod cull;
mod fmt;
mod home;
mod look;
mod previews;
mod review;
mod scenes;
mod settings;
mod state;
mod work;
#[cfg(test)]
mod tests;

use rune::{App, AppSpec, Color, Cx, El, Key, KeyEvent, Tx, col, el, row, text};

use crate::model::Decision;

use look::{Kind, button};
pub use state::State;
use state::Screen;

fn view(s: &State, cx: &mut Cx<State>) -> El {
    // Centre the traffic lights in our top bar.
    cx.titlebar_height(look::BAR_H);
    let body = match s.screen {
        Screen::Home => home::view(s, cx),
        Screen::Cull => cull::view(s, cx),
        Screen::Review => review::view(s, cx),
    };
    let mut root = el()
        .key("root")
        .w_full()
        .h_full()
        .fill(look::BG)
        .child(body)
        .on_drop_files(|s: &mut State, files, _| {
            s.drop_hover = false;
            if let Some(path) = files.first().cloned() {
                if s.screen != Screen::Home {
                    s.close_session();
                }
                work::open_path(s, &path);
            }
        })
        .on_drop_hover(|s: &mut State, over, _| s.drop_hover = over);
    if s.drop_hover {
        root = root.child(
            col().key("drop-hint").pin(Some(10.0), Some(10.0), Some(10.0), Some(10.0)).center().gap(6.0).radius(16.0)
                .border(1.0, look::INK.alpha(0.4)).fill(Color::BLACK.alpha(0.6)).inert()
                .transition(rune::Transition::opacity())
                .child(text("Drop to open").font(look::H1).color(look::INK)),
        );
    }
    if s.settings_open {
        root = root.child(settings::sheet(s));
    }
    if s.trash_confirm {
        root = root.child(trash_sheet(s));
    }
    root
}

/// In-window confirmation, used only when no native alert can be shown.
fn trash_sheet(s: &State) -> El {
    let n = s.rejects().len();
    let panel = col()
        .key("trash-dialog")
        .role("alertdialog")
        .label("Move rejects to Trash")
        .w(420.0)
        .padding(28.0)
        .gap(12.0)
        .radius(18.0)
        .fill(look::PANEL)
        .border(1.0, look::HAIRLINE)
        .modal(true, |s: &mut State| s.trash_confirm = false)
        .child(text(format!("Move {n} rejected shot{} to the Trash?", work::plural(n))).font(look::H2).color(look::INK))
        .child(text("Every file of each shot (RAW, JPEG and sidecars) goes to the Trash. You can put them back from the Trash in Finder.").font(look::BODY).color(look::MUTED))
        .child(
            row().w_full().gap(10.0).pt(8.0).justify_end()
                .child(button("trash-cancel", "Cancel", Kind::Ghost, true).on_press(|s: &mut State| s.trash_confirm = false))
                .child(button("trash-confirm", "Move to Trash", Kind::Delete, true).on_press(|s: &mut State| work::trash(s))),
        );
    col().key("trash-scrim").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().fill(Color::BLACK.alpha(0.55)).child(panel)
}

fn letter(e: &KeyEvent) -> Option<char> {
    match &e.key {
        Key::Text(t) if !e.mods.cmd && !e.mods.ctrl && !e.mods.alt => {
            let mut c = t.chars();
            match (c.next(), c.next()) {
                (Some(ch), None) => Some(ch.to_ascii_lowercase()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Culling keys win over focused buttons (Space on a focused button should still skip).
fn on_key_capture(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    if tx.text_focused() || s.settings_open || s.trash_confirm || s.screen != Screen::Cull {
        return false;
    }
    let undo = matches!(&e.key, Key::Command(c) if c.eq_ignore_ascii_case(&'z')) && !e.mods.shift;
    match (&e.key, letter(e)) {
        (Key::Right, _) | (_, Some('k')) => s.decide(Decision::Keep),
        (Key::Left, _) | (_, Some('d' | 'x')) => s.decide(Decision::Delete),
        (_, Some(' ')) => s.next(),
        (_, Some('z')) => {
            s.undo();
        }
        _ if undo => {
            s.undo();
        }
        (Key::Up, _) | (_, Some('j')) => s.prev(),
        (Key::Down, _) | (_, Some('l')) => s.next(),
        (Key::Home, _) => s.go(0),
        (Key::End, _) => s.go(s.photos.len().saturating_sub(1)),
        (Key::Enter, _) => s.open_review(),
        _ => return false,
    }
    true
}

fn on_key(s: &mut State, e: &KeyEvent, _tx: &mut Tx) -> bool {
    match (&e.key, s.screen) {
        (Key::Escape, Screen::Review) if !s.settings_open && !s.trash_confirm => s.screen = Screen::Cull,
        (Key::Command(','), _) => s.settings_open = true,
        _ => return false,
    }
    true
}

fn spec() -> AppSpec<State> {
    AppSpec {
        min_size: Some((760.0, 560.0)),
        scenes: scenes::SCENES,
        setup: Some(|s: &mut State, waker| s.previews.set_cache(rune::ImageCache::new(waker))),
        on_key: Some(on_key),
        ..AppSpec::new("SDCull", (1200.0, 820.0), State::default, view)
    }
}

/// The app with every hook wired, for `run` and headless tests.
pub fn app() -> App<State> {
    App::new(spec()).on_key_capture(on_key_capture)
}

pub fn run() {
    let app = app();
    let handle = app.handle();
    let ready = handle.clone();
    app.init(move || State::with_handle(handle))
        .on_ready(move |_| ready.update(|s, _| work::start(s)))
        .run();
}
