//! Review & finish: a grid of every shot filtered by decision (click flips it), moving the
//! rejects to the Trash, and exporting the keepers.

use rune::{Color, Cursor, Cx, El, GrowthSpec, ScrollSpec, SurfaceFit, col, el, row, text};

use crate::model::Decision;

use super::fmt;
use super::look::{self, Kind, button, dot, progress_bar, spinner, top_bar};
use super::state::{Filter, State};
use super::work::{self, plural};

const CELL_W: f32 = 180.0;
const CELL_IMG_H: f32 = 120.0;
const CELL_H: f32 = CELL_IMG_H + 26.0;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    col().key("review")
        .w_full()
        .h_full()
        .fill(look::BG)
        .child(header(s, cx.titlebar_inset()))
        .child(grid(s, cx.window_size().0))
        .child(footer(s))
}

fn header(s: &State, inset: f32) -> El {
    let (keep, del, left) = s.counts();
    let back = look::back("back-cull", "Back to culling").help("Back to culling  Esc").on_press(|s: &mut State| {
        s.screen = super::state::Screen::Cull;
    });
    let title = row().gap(10.0).center_y()
        .child(back)
        .child(text("Review").font(look::TITLE).color(look::INK))
        .child(text(s.source_name.clone()).font(look::LABEL).color(look::FAINT).truncate());

    let tabs = [
        (Filter::All, "All", s.photos.len()),
        (Filter::Keep, "Kept", keep),
        (Filter::Delete, "Rejected", del),
        (Filter::Undecided, "Undecided", left),
    ];
    let mut seg = row().key("filter").role("tablist").label("Show").h(32.0).gap(4.0).center_y();
    for (f, label, n) in tabs {
        let on = s.filter == f;
        seg = seg.child(
            row()
                .key(format!("filter-{label}"))
                .role("tab")
                .label(format!("{label} ({n})"))
                .checked(on)
                .focusable(true)
                .h(28.0)
                .px(11.0)
                .gap(6.0)
                .center()
                .radius(14.0)
                .cursor(Cursor::Pointer)
                .fill(if on { Color::WHITE.alpha(0.08) } else { Color::TRANSPARENT })
                .hover(Color::WHITE.alpha(0.05))
                .motion(rune::tok::motion::LEAD)
                .on_press(move |s: &mut State| s.set_filter(f))
                .child(text(label).font(look::LABEL).color(if on { look::INK } else { look::MUTED }))
                .child(text(n.to_string()).font(look::LABEL).color(look::FAINT)),
        );
    }
    col().w_full()
        .child(top_bar("review-header", inset, title, seg, super::settings::gear()))
        .child(el().w_full().h(1.0).fill(look::HAIRLINE.alpha(0.05)))
}

/// Horizontal padding that centres a grid of `CELL_W` columns in `width`.
fn grid_pad(width: f32) -> f32 {
    const GAP: f32 = 20.0;
    const MIN_PAD: f32 = 24.0;
    let usable = (width - 2.0 * MIN_PAD).max(CELL_W);
    let cols = ((usable + GAP) / (CELL_W + GAP)).floor().max(1.0);
    let used = cols * CELL_W + (cols - 1.0) * GAP;
    ((width - used) / 2.0).max(MIN_PAD)
}

fn grid(s: &State, width: f32) -> El {
    if s.review_list.is_empty() {
        let msg = match s.filter {
            Filter::All => "No shots left on this card.",
            Filter::Keep => "Nothing kept yet.",
            Filter::Delete => "Nothing marked for deletion.",
            Filter::Undecided => "Every shot is decided.",
        };
        return col().key("grid-empty").w_full().grow(1.0).center().child(text(msg).font(look::BODY).color(look::FAINT));
    }
    col().key("grid-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(
            col().key("grid")
                .w_full()
                .px(grid_pad(width))
                .py(24.0)
                .gap(20.0)
                .growth(GrowthSpec::default())
                .virtual_grid(
                    s.review_list.len(),
                    (CELL_W, CELL_H),
                    |s: &State, i| match s.review_list.get(i).and_then(|&k| s.photos.get(k)) {
                        Some(p) => format!("tile-{}", p.id).into(),
                        None => format!("tile-missing-{i}").into(),
                    },
                    |s: &State, i| tile(s, s.review_list.get(i).copied().unwrap_or(usize::MAX)),
                ),
        )
}

fn tile(s: &State, idx: usize) -> El {
    let Some(p) = s.photos.get(idx) else { return el().size(CELL_W, CELL_H) };
    let d = s.decision(idx);
    let id = p.id.clone();
    let (mark, label) = match d {
        Decision::Keep => (look::KEEP, "Kept"),
        Decision::Delete => (look::DELETE, "Rejected"),
        Decision::Undecided => (Color::TRANSPARENT, "Undecided"),
    };
    let mut img = el().w(CELL_W).h(CELL_IMG_H).radius(3.0).clip_rounded(3.0).fill(look::MAT);
    match s.previews.thumb(&p.id).or_else(|| s.previews.big(&p.id)) {
        Some(px) => img = img.child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Fill)),
        None => {
            s.previews.want_thumb(p);
            if s.previews.thumb_failed(&p.id) {
                img = img.center().child(text("No preview").font(look::SMALL).color(look::FAINT));
            }
        }
    }
    col().key(format!("tile-{}-body", p.id))
        .role("button")
        .label(format!("{}: {label}. Click to flip.", p.name()))
        .help("Click to flip")
        .focusable(true)
        .size(CELL_W, CELL_H)
        .gap(8.0)
        .cursor(Cursor::Pointer)
        .opacity(if d == Decision::Delete { 0.3 } else { 1.0 })
        .motion(rune::tok::motion::LEAD)
        .press_scale(0.98)
        .on_press(move |s: &mut State| {
            if let Some(&i) = s.index_of.get(&id) {
                s.flip(i);
            }
        })
        .child(img)
        .child(
            row().w_full().gap(6.0).center_y()
                .child(dot(mark, 5.0))
                .child(text(p.name()).font(look::SMALL).color(look::MUTED).truncate()),
        )
}

fn footer(s: &State) -> El {
    let rejects = s.counts().1;
    let mut left = row().gap(12.0).center_y();
    if s.trashing {
        left = left.child(spinner("trash-spin", look::DELETE)).child(text("Moving to Trash…").font(look::LABEL).color(look::MUTED));
    } else if rejects > 0 {
        let label = format!("Move {rejects} rejected to Trash");
        left = left.child(button("trash", &label, Kind::Delete, true).on_press(|s: &mut State| work::confirm_trash(s)));
    }
    if s.session_on_card() {
        let can = !s.card_busy() && s.ejecting.is_none();
        let b = button("eject-card", "⏏  Eject card", Kind::Ghost, can).help("Save your picks and eject the SD card");
        left = left.child(if can {
            b.on_press(|s: &mut State| {
                // The card's mount point (/Volumes/NAME), even if a folder inside it was opened.
                let root: std::path::PathBuf = s.root.clone().unwrap_or_default().components().take(3).collect();
                let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| s.source_name.clone());
                work::eject(s, root, name);
            })
        } else {
            b
        });
    }
    if let Some((ok, msg)) = &s.notice {
        left = left.child(text(msg.clone()).key("notice").role("status").font(look::LABEL).color(if *ok { look::MUTED } else { look::DELETE }).shrink().truncate());
    }
    col().w_full()
        .child(el().w_full().h(1.0).fill(look::HAIRLINE.alpha(0.05)))
        .child(
            row().key("review-footer").w_full().min_h(72.0).px(24.0).py(14.0).gap(20.0).center_y().justify_between()
                .child(left.shrink().min_w(0.0))
                .child(export_panel(s)),
        )
}

/// "Export keepers to cloud": the button, why it's disabled, live progress, and the result.
pub fn export_panel(s: &State) -> El {
    let keepers = s.counts().0;
    let ex = &s.export;
    let mut panel = col().key("export").w(420.0).gap(8.0);

    if ex.running {
        let p = &ex.progress;
        let frac = if p.bytes_total > 0 { p.bytes_done as f32 / p.bytes_total as f32 } else if p.files_total > 0 { p.files_done as f32 / p.files_total as f32 } else { 0.0 };
        let mut stats = format!("{} of {}  ·  {} of {}", p.files_done, p.files_total, fmt::bytes(p.bytes_done), fmt::bytes(p.bytes_total));
        if p.files_skipped > 0 {
            stats.push_str(&format!("  ·  {} already there", p.files_skipped));
        }
        panel = panel
            .child(
                row().w_full().gap(12.0).center_y()
                    .child(col().grow(1.0).shrink().min_w(0.0).gap(3.0)
                        .child(text(format!("Uploading {}", if p.current.is_empty() { "…" } else { p.current.as_str() })).key("export-current").font(look::LABEL).color(look::INK).truncate_middle())
                        .child(text(stats).key("export-stats").role("status").font(look::SMALL).color(look::FAINT)))
                    .child(button("export-cancel", "Cancel", Kind::Ghost, true).on_press(|s: &mut State| work::cancel_export(s))),
            )
            .child(progress_bar("export-progress", frac, look::INK));
        return panel;
    }

    let hint: Option<(String, bool)> = if keepers == 0 {
        Some(("Keep a few shots first.".into(), false))
    } else if s.online == Some(false) {
        Some(("Offline — export comes back when you're connected.".into(), false))
    } else if !s.cloud_ready() {
        Some(("Connect a bucket to export.".into(), true))
    } else {
        None
    };
    let target = if s.cloud.bucket.is_empty() { "cloud".to_owned() } else { s.cloud.bucket.clone() };
    let enabled = hint.is_none();
    let label = format!("Export {keepers} to {target}");
    let b = button("export-start", &label, Kind::Primary, enabled);
    let b = if enabled { b.on_press(|s: &mut State| work::start_export(s)) } else { b };
    let mut top = row().w_full().gap(10.0).center_y().justify_end();
    if let Some((_, true)) = &hint {
        top = top.child(button("export-settings", "Set up…", Kind::Secondary, true).on_press(|s: &mut State| s.settings_open = true));
    }
    top = top.child(b);
    panel = panel.items_end().child(top);
    if let Some((h, _)) = hint {
        panel = panel.child(text(h).key("export-hint").role("status").font(look::SMALL).color(look::FAINT));
    }
    match &ex.result {
        Some(Ok(p)) => {
            let mut msg = format!("Uploaded {} file{}  ·  {}", p.files_done - p.files_skipped.min(p.files_done), plural(p.files_done), fmt::bytes(p.bytes_done));
            if p.files_skipped > 0 {
                msg.push_str(&format!("  ·  {} already there", p.files_skipped));
            }
            panel = panel.child(text(msg).key("export-result").role("status").font(look::SMALL).color(look::KEEP));
        }
        Some(Err(e)) => {
            panel = panel.child(text(e.clone()).key("export-result").role("status").font(look::SMALL).color(look::DELETE));
        }
        None => {}
    }
    panel
}
