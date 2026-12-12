//! Headless UI tests: real layout, input routing and springs on a virtual clock.

use rune::{Env, Key, KeyEvent, Mods, Runtime};

use super::scenes;
use super::state::{SWIPE_THRESHOLD, Screen, State};
use crate::model::Decision;

const SIZE: (f32, f32) = (1200.0, 820.0);

fn runtime(n: usize) -> Runtime<State> {
    let mut s = State::default();
    scenes::seed(&mut s, n);
    let mut rt = super::app().with_state(s).headless_runtime(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt
}

fn press(rt: &mut Runtime<State>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
}

fn letter(rt: &mut Runtime<State>, c: &str) {
    press(rt, Key::Text(c.into()));
}

fn decision(rt: &Runtime<State>, i: usize) -> Decision {
    rt.state.decision(i)
}

#[test]
fn ui_keys_decide_and_advance() {
    let mut rt = runtime(6);
    assert_eq!(rt.state.screen, Screen::Cull);
    assert_eq!(rt.state.cur, 0);

    letter(&mut rt, "k");
    assert_eq!((decision(&rt, 0), rt.state.cur), (Decision::Keep, 1));
    letter(&mut rt, "d");
    assert_eq!((decision(&rt, 1), rt.state.cur), (Decision::Delete, 2));
    press(&mut rt, Key::Right);
    assert_eq!((decision(&rt, 2), rt.state.cur), (Decision::Keep, 3));
    press(&mut rt, Key::Left);
    assert_eq!((decision(&rt, 3), rt.state.cur), (Decision::Delete, 4));
    letter(&mut rt, "x");
    assert_eq!((decision(&rt, 4), rt.state.cur), (Decision::Delete, 5));

    // Space skips without deciding; ↑ / J go back without deciding.
    letter(&mut rt, " ");
    assert_eq!((decision(&rt, 5), rt.state.cur), (Decision::Undecided, 6));
    press(&mut rt, Key::Up);
    letter(&mut rt, "j");
    assert_eq!(rt.state.cur, 4);
    assert_eq!(decision(&rt, 4), Decision::Delete, "navigating doesn't change decisions");
    assert_eq!(rt.state.counts(), (2, 3, 1));
}

#[test]
fn ui_z_undoes_the_last_decision_and_returns_to_it() {
    let mut rt = runtime(5);
    letter(&mut rt, "k");
    letter(&mut rt, "d");
    assert_eq!(rt.state.cur, 2);

    letter(&mut rt, "z");
    assert_eq!((decision(&rt, 1), rt.state.cur), (Decision::Undecided, 1));
    // ⌘Z too.
    rt.key(KeyEvent { key: Key::Command('z'), mods: Mods { cmd: true, ..Mods::default() } });
    rt.frame(1.0 / 60.0);
    assert_eq!((decision(&rt, 0), rt.state.cur), (Decision::Undecided, 0));
    // Nothing left to undo.
    letter(&mut rt, "z");
    assert_eq!(rt.state.cur, 0);
    assert!(rt.state.decisions.is_empty());
}

#[test]
fn ui_swipe_past_threshold_decides_and_short_swipe_springs_back() {
    let mut rt = runtime(4);
    let card = |rt: &Runtime<State>| format!("card-{}", rt.state.photos[rt.state.cur].id);

    // A short drag: the card follows, then springs home, nothing decided.
    let key = card(&rt);
    let (x, y) = rt.find(&key).expect("current card");
    let rest = rt.presented(&key).unwrap().0;
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(x + 20.0, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(x + 50.0, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.dragging);
    let dragged = rt.presented(&key).unwrap().0;
    assert!(dragged[0] > rest[0] + 40.0, "card follows the pointer: {rest:?} -> {dragged:?}");
    rt.pointer_up(x + 50.0, y);
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!((decision(&rt, 0), rt.state.cur), (Decision::Undecided, 0));
    let back = rt.presented(&key).unwrap().0;
    assert!((back[0] - rest[0]).abs() < 1.0, "springs back home: {back:?}");

    // Right past the threshold: keep.
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    for step in 1..=6 {
        rt.pointer_move(x + step as f32 * (SWIPE_THRESHOLD + 40.0) / 6.0, y);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x + SWIPE_THRESHOLD + 40.0, y);
    rt.frame(1.0 / 60.0);
    assert_eq!((decision(&rt, 0), rt.state.cur), (Decision::Keep, 1));
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let flying = rt.presented(&key).expect("decided card is still mounted while it flies").0;
    assert!(flying[0] > rest[0] + SWIPE_THRESHOLD, "flies off to the right: {flying:?}");

    // Left past the threshold: delete.
    let key = card(&rt);
    let (x, y) = rt.find(&key).expect("next card");
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    for step in 1..=6 {
        rt.pointer_move(x - step as f32 * (SWIPE_THRESHOLD + 40.0) / 6.0, y);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x - SWIPE_THRESHOLD - 40.0, y);
    rt.frame(1.0 / 60.0);
    assert_eq!((decision(&rt, 1), rt.state.cur), (Decision::Delete, 2));
}

#[test]
fn ui_buttons_and_review_flip() {
    let mut rt = runtime(4);
    let (x, y) = rt.find("btn-keep").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(decision(&rt, 0), Decision::Keep);

    let (x, y) = rt.find("open-review").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.screen, Screen::Review);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let id = rt.state.photos[0].id.clone();
    let (x, y) = rt
        .find(&format!("tile-{id}-body"))
        .or_else(|| rt.find(&format!("tile-{id}")))
        .expect("review tile");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(decision(&rt, 0), Decision::Delete, "click flips keep -> delete");
}

#[test]
fn ui_eject_button_ejects_without_opening_the_card() {
    let s = State {
        sources: vec![crate::model::Source { name: "FUJI_X-T5".into(), root: "/Volumes/FUJI_X-T5".into(), is_card: true }],
        ..State::default()
    };
    let mut rt = super::app().with_state(s).headless_runtime(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    assert_eq!(rt.state.screen, Screen::Home);

    let (x, y) = rt.find("source-0-eject").expect("eject button on the card row");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);

    // No handle in tests, so the eject itself doesn't run, but it was requested for this card…
    assert_eq!(rt.state.ejecting.as_deref(), Some(std::path::Path::new("/Volumes/FUJI_X-T5")));
    // …and the row underneath didn't also open (scan) the card.
    assert_eq!(rt.state.scanning, None);
    assert_eq!(rt.state.screen, Screen::Home);
}
