//! The cull view: a deck of photo cards you swipe (or key) right to keep and left to delete,
//! with a header of facts and counts and a filmstrip underneath.
//!
//! Every card is keyed by its photo id, so the same element plays every role: "next" (dimmed,
//! behind), "current" (follows the drag), "flying" (springs off in its direction after a
//! decision) and, on undo, current again, springing back in from wherever it was.

use rune::{Color, Cursor, Cx, El, Phase, Spring, SurfaceFit, Transition, Tx, col, el, row, text};

use crate::model::{Decision, Photo};

use super::fmt;
use super::look::{self, Kind, badge, button, dot, round, spinner, top_bar};
use super::state::{SWIPE_THRESHOLD, State};

/// Card follows the finger while dragging; this spring brings it home when released short.
const HOME: Spring = Spring::new(0.42, 0.28);
/// A decided card leaving.
const FLY: Spring = Spring::new(0.55, 0.0);
/// Filmstrip thumbnails sliding to keep the current one centred.
const STRIP: Spring = Spring::new(0.35, 0.0);

const THUMB_W: f32 = 60.0;
const THUMB_H: f32 = 40.0;
const PITCH: f32 = THUMB_W + 6.0;
/// Thumbnails each side of the current one.
const STRIP_SIDE: usize = 12;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    // Declare the big previews we want, nearest first.
    let n = s.photos.len();
    let ahead = (s.cur..(s.cur + 4).min(n)).chain(s.cur.checked_sub(1).filter(|&i| i < n));
    s.previews.want_big(ahead.map(|i| &s.photos[i]));

    col().key("cull")
        .w_full()
        .h_full()
        .fill(look::BG)
        .child(header(s, cx.titlebar_inset()))
        .child(stage(s))
        .child(controls(s))
        .child(filmstrip(s))
}

fn header(s: &State, inset: f32) -> El {
    let (keep, del, _left) = s.counts();
    let total = s.photos.len().max(1);

    let left = row().gap(12.0).center_y()
        .child(look::back("back-home", "Back to cards").help("Back to cards").on_press(|s: &mut State| s.close_session()))
        .child(text(s.source_name.clone()).key("source-name").font(look::LABEL).color(look::FAINT).truncate());

    let middle = match s.photos.get(s.cur) {
        Some(p) => {
            let mut facts = row().gap(8.0).center_y()
                .child(text(fmt::date(p.taken)).font(look::SMALL).color(look::FAINT));
            if p.has_raw {
                let paired = p.primary.extension().is_some_and(|e| !is_raw_ext(e));
                facts = facts.child(badge(if paired { "RAW+JPG" } else { "RAW" }, look::MUTED));
            }
            col().key("shot-info").gap(2.0).items_center()
                .child(
                    row().gap(8.0).center_y()
                        .child(text(p.name()).key("shot-name").font(look::TITLE).color(look::INK))
                        .child(text(format!("{} of {}", s.cur + 1, s.photos.len())).font(look::LABEL).color(look::FAINT)),
                )
                .child(facts)
        }
        None => col().key("shot-info").child(text(s.source_name.clone()).font(look::TITLE).color(look::INK)),
    };

    let mut tally = format!("{keep} kept");
    if del > 0 {
        tally.push_str(&format!("  ·  {del} rejected"));
    }
    let right = row().gap(16.0).center_y()
        .child(text(tally).key("tally").role("status").font(look::LABEL).color(look::FAINT))
        .child(
            button("open-review", "Done", Kind::Secondary, !s.photos.is_empty())
                .help("Review & finish  ⏎")
                .on_press(|s: &mut State| s.open_review()),
        );

    // How much of the card is decided: one quiet hairline.
    let decided = (keep + del) as f32 / total as f32;
    let bar = el().key("decided-bar").w_full().h(1.0).fill(look::HAIRLINE.alpha(0.05))
        .child(el().key("decided-fill").w_frac(decided).h_full().fill(look::MUTED).motion(STRIP));

    col().w_full().child(top_bar("cull-header", inset, left, middle, right)).child(bar)
}

fn is_raw_ext(e: &std::ffi::OsStr) -> bool {
    const RAW: [&str; 14] = ["raf", "cr2", "cr3", "nef", "arw", "dng", "orf", "rw2", "pef", "srw", "nrw", "raw", "x3f", "3fr"];
    let e = e.to_string_lossy().to_ascii_lowercase();
    RAW.contains(&e.as_str())
}

enum Role {
    Next,
    Current,
    Flying(bool),
}

fn stage(s: &State) -> El {
    let n = s.photos.len();
    let mut deck = el().key("deck").w_full().h_full();
    if n == 0 {
        deck = deck.child(empty("No photos here", "SDCull couldn't find any photos it can read on this card."));
    } else if s.cur >= n {
        deck = deck.child(done(s));
    }
    if s.cur + 1 < n {
        deck = deck.child(card(s, s.cur + 1, Role::Next));
    }
    if s.cur < n {
        deck = deck.child(card(s, s.cur, Role::Current));
    }
    for f in &s.flying {
        if f.idx < n && f.idx != s.cur {
            deck = deck.child(card(s, f.idx, Role::Flying(f.keep)));
        }
    }
    let mut stage = el().key("stage").w_full().grow(1.0).min_h(0.0).px(48.0).pt(20.0).pb(12.0).clip_soft(0.0).child(deck);
    if let Some(label) = verdict(s) {
        stage = stage.child(label);
    }
    stage
}

fn card(s: &State, idx: usize, role: Role) -> El {
    let p = &s.photos[idx];
    let mut c = el()
        .key(format!("card-{}", p.id))
        .transition(Transition::opacity())
        .role("img")
        .label(format!("{}, {}", p.name(), fmt::date(p.taken)))
        .child(picture(s, p));

    match role {
        // Waiting underneath, invisible: it fades up as the current card leaves.
        Role::Next => {
            c = c.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).scale(0.97).opacity(0.0).motion(HOME).inert();
        }
        Role::Current => {
            let dx = s.drag_dx;
            let amt = (dx.abs() / SWIPE_THRESHOLD).min(1.0);
            c = c
                .pin(Some(dx), Some(0.0), Some(-dx), Some(0.0))
                .rotate(dx * 0.00012)
                .opacity(1.0 - 0.25 * amt)
                .motion(HOME)
                .cursor(if s.dragging { Cursor::Grabbing } else { Cursor::Grab })
                .on_drag(swipe);
        }
        Role::Flying(keep) => {
            let dir = if keep { 1.0 } else { -1.0 };
            c = c
                .pin_frac(Some(0.9 * dir), Some(0.0), Some(-0.9 * dir), Some(0.0))
                .rotate(0.06 * dir)
                .opacity(0.0)
                .motion(FLY)
                .inert();
        }
    }
    c
}

/// The picture (best available resolution) or a quiet loading / failed placeholder.
fn picture(s: &State, p: &Photo) -> El {
    match s.previews.best(&p.id) {
        Some(px) => el().w_full().h_full().pixels_fit(px, SurfaceFit::Fit).radius(3.0),
        None if s.previews.failed(&p.id) => col().w_full().h_full().center().gap(6.0)
            .child(text(p.name()).font(look::H2).color(look::MUTED))
            .child(text("No preview available").font(look::LABEL).color(look::FAINT)),
        None => col().w_full().h_full().center().child(spinner("card-loading", look::FAINT)),
    }
}

/// The small "Keep" / "Reject" pill above the photo: fades in with the swipe, and stays
/// (quieter) when you browse back to a shot you already decided.
fn verdict(s: &State) -> Option<El> {
    if s.cur >= s.photos.len() {
        return None;
    }
    let dx = s.drag_dx;
    let (keep, amt) = if dx.abs() > 2.0 {
        (dx > 0.0, (dx.abs() / SWIPE_THRESHOLD).min(1.0))
    } else {
        match s.decision(s.cur) {
            Decision::Keep => (true, 0.6),
            Decision::Delete => (false, 0.6),
            Decision::Undecided => return None,
        }
    };
    let color = if keep { look::KEEP } else { look::DELETE };
    let pill = row()
        .key("verdict")
        .role("status")
        .label(if keep { "Keep" } else { "Reject" })
        .h(30.0)
        .px(14.0)
        .gap(7.0)
        .center()
        .radius(15.0)
        .fill(Color::BLACK.alpha(0.55))
        .border(1.0, color.alpha(0.6))
        .opacity(amt)
        .child(text(if keep { "✓" } else { "✕" }).font(look::TITLE).color(color))
        .child(text(if keep { "Keep" } else { "Reject" }).font(look::TITLE).color(color));
    Some(row().key("verdict-row").pin(Some(0.0), Some(34.0), Some(0.0), None).justify_center().inert().child(pill))
}

/// Drag handler of the current card.
fn swipe(s: &mut State, d: &mut rune::Drag, tx: &mut Tx) {
    match d.phase {
        Phase::Down => {
            s.dragging = true;
            s.drag_dx = 0.0;
        }
        Phase::Move => {
            s.dragging = true;
            s.drag_dx = d.dx;
            tx.instant();
        }
        Phase::Up => {
            s.dragging = false;
            let dx = d.dx;
            if d.cancelled() || dx.abs() < SWIPE_THRESHOLD.min(d.w * 0.3) {
                s.drag_dx = 0.0;
            } else {
                s.decide(if dx > 0.0 { Decision::Keep } else { Decision::Delete });
            }
        }
    }
}

fn empty(title: &str, detail: &str) -> El {
    col().key("empty").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().gap(8.0)
        .child(text(title.to_owned()).font(look::H1).color(look::INK))
        .child(text(detail.to_owned()).font(look::BODY).color(look::MUTED))
}

fn done(s: &State) -> El {
    let (keep, del, left) = s.counts();
    let mut summary = format!("{keep} kept  ·  {del} rejected");
    if left > 0 {
        summary.push_str(&format!("  ·  {left} skipped"));
    }
    col().key("done").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().gap(10.0)
        .transition(Transition::opacity())
        .child(text("That's the whole card.").font(look::DISPLAY).color(look::INK))
        .child(text(summary).font(look::BODY).color(look::MUTED))
        .child(
            row().gap(10.0).pt(18.0)
                .child(button("done-undo", "Undo last", Kind::Ghost, !s.history.is_empty()).on_press(|s: &mut State| {
                    s.undo();
                }))
                .child(button("done-review", "Review & finish", Kind::Primary, true).on_press(|s: &mut State| s.open_review())),
        )
}

fn controls(s: &State) -> El {
    let live = s.cur < s.photos.len();
    let reject = round("btn-delete", "✕", "Reject", 52.0, look::DELETE, live).help("Reject  ←  D");
    let keep = round("btn-keep", "✓", "Keep", 52.0, look::KEEP, live).help("Keep  →  K");
    let undo = round("btn-undo", "↺", "Undo", 36.0, Color::WHITE, !s.history.is_empty()).help("Undo  Z");
    let reject = if live { reject.on_press(|s: &mut State| s.decide(Decision::Delete)) } else { reject };
    let keep = if live { keep.on_press(|s: &mut State| s.decide(Decision::Keep)) } else { keep };
    let undo = if s.history.is_empty() {
        undo
    } else {
        undo.on_press(|s: &mut State| {
            s.undo();
        })
    };
    let skip = round("btn-skip", "»", "Skip", 36.0, Color::WHITE, live).help("Skip  Space");
    let skip = if live { skip.on_press(|s: &mut State| s.next()) } else { skip };
    row().key("controls").w_full().h(76.0).center().gap(28.0)
        .child(reject)
        .child(row().gap(14.0).center_y().child(undo).child(skip))
        .child(keep)
}

fn filmstrip(s: &State) -> El {
    let n = s.photos.len();
    let lo = s.cur.saturating_sub(STRIP_SIDE);
    let hi = (s.cur + STRIP_SIDE + 1).min(n);
    let span = (2 * STRIP_SIDE + 1) as f32 * PITCH;
    let mut track = el().key("strip-track").w(span).h(THUMB_H + 14.0);
    for i in lo..hi {
        let slot = i as f32 - s.cur as f32 + STRIP_SIDE as f32;
        track = track.child(thumb(s, i).absolute(slot * PITCH + 3.0, 0.0));
    }
    row().key("filmstrip")
        .role("list")
        .label("Filmstrip")
        .w_full()
        .h(THUMB_H + 34.0)
        .pt(4.0)
        .justify_center()
        .clip_soft(0.0)
        .child(track)
}

fn thumb(s: &State, i: usize) -> El {
    let p = &s.photos[i];
    let d = s.decision(i);
    let current = i == s.cur;
    let mut img = el()
        .key(format!("thumb-{}-img", p.id))
        .size(THUMB_W, THUMB_H)
        .radius(3.0)
        .clip_rounded(3.0)
        .fill(look::MAT);
    match s.previews.thumb(&p.id).or_else(|| s.previews.big(&p.id)) {
        Some(px) => img = img.child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Fill)),
        None => s.previews.want_thumb(p),
    }
    if current {
        img = img.child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(3.0).border(1.5, look::INK));
    }
    let mark = match d {
        Decision::Keep => look::KEEP,
        Decision::Delete => look::DELETE,
        Decision::Undecided => Color::TRANSPARENT,
    };
    let opacity = match (current, d) {
        (true, _) => 1.0,
        (false, Decision::Delete) => 0.22,
        (false, _) => 0.5,
    };
    col().key(format!("thumb-{}", p.id))
        .role("button")
        .label(format!("{} ({})", p.name(), match d {
            Decision::Keep => "kept",
            Decision::Delete => "rejected",
            Decision::Undecided => "undecided",
        }))
        .w(THUMB_W)
        .gap(6.0)
        .items_center()
        .opacity(opacity)
        .motion(STRIP)
        .transition(Transition::opacity())
        .cursor(Cursor::Pointer)
        .hover(Color::TRANSPARENT)
        .on_press(move |s: &mut State| s.go(i))
        .child(img)
        .child(dot(mark, 4.0))
}
