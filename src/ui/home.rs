//! Home: detected cards, Open Folder…, drop a folder anywhere.

use rune::{Color, Cursor, Cx, El, FileDialogOptions, ScrollSpec, Tx, col, el, row, text};

use crate::model::Source;

use super::look::{self, Kind, button, spinner, top_bar};
use super::state::State;
use super::work;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let busy = s.scanning.is_some();

    let open = button("open-folder", "Open Folder…", Kind::Ghost, !busy);
    let open = if busy {
        open
    } else {
        open.on_press(|_: &mut State, tx: &mut Tx| {
            let options = FileDialogOptions { title: "Open a folder of photos".into(), ..Default::default() };
            tx.open_folder(options, |s: &mut State, result, _| {
                if let Ok(Some(path)) = result {
                    work::open_path(s, &path);
                }
            });
        })
    };
    let bar = top_bar(
        "home-bar",
        cx.titlebar_inset(),
        el(),
        el(),
        row().gap(4.0).center_y().child(open).child(super::settings::gear()),
    );

    let has_cards = !s.sources.is_empty();
    let (title, subtitle) = if has_cards {
        ("Choose a card", "Keep the good ones. Let the rest go.")
    } else {
        ("Insert a card", "It appears here on its own — or drop any folder of photos into this window.")
    };

    let mut list = col().key("sources").w_full();
    for (i, src) in s.sources.iter().enumerate() {
        if i > 0 {
            list = list.child(el().w_full().h(1.0).fill(look::HAIRLINE.alpha(0.06)));
        }
        list = list.child(source_row(s, i, src));
    }

    let mut status = col().key("status").w_full().h(40.0).center().gap(8.0);
    if let Some(name) = &s.scanning {
        status = status
            .child(spinner("scan-spinner", look::MUTED))
            .child(text(format!("Reading {name}…")).key("scan-label").role("status").font(look::LABEL).color(look::FAINT));
    } else if let Some(err) = &s.scan_error {
        status = status.child(text(err.clone()).key("scan-error").role("status").font(look::LABEL).color(look::DELETE));
    } else if let Some((ok, msg)) = &s.eject_notice {
        status = status.child(
            row().key("eject-notice").role("status").gap(7.0).center_y()
                .child(look::dot(if *ok { look::KEEP } else { look::DELETE }, 5.0))
                .child(text(msg.clone()).font(look::LABEL).color(if *ok { look::MUTED } else { look::DELETE })),
        );
    }

    let content = col()
        .w_full()
        .max_w(520.0)
        .gap(10.0)
        .child(text("SDCULL").font(look::EYEBROW.tracking(2.4)).color(look::FAINT))
        .child(text(title).key("home-title").font(look::DISPLAY).color(look::INK))
        .child(text(subtitle).font(look::BODY).color(look::MUTED))
        .child(el().h(28.0))
        .child(list)
        .child(status);

    let tip = text("Swipe right to keep, left to reject  ·  or use ← →  ·  Z to undo")
        .key("tip")
        .font(look::SMALL)
        .color(look::FAINT.alpha(0.22));

    col().key("home")
        .w_full()
        .h_full()
        .fill(look::BG)
        .child(bar)
        .child(
            col().key("home-body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .items_center()
                .justify_center()
                .px(40.0)
                .pb(40.0)
                .child(content),
        )
        .child(row().w_full().h(44.0).center().child(tip))
}

fn source_row(s: &State, i: usize, src: &Source) -> El {
    let busy = s.scanning.is_some() || s.ejecting.as_ref() == Some(&src.root);
    let scanning_this = s.scanning.as_deref() == Some(src.name.as_str());
    let (root, name) = (src.root.clone(), src.name.clone());
    let mut r = row()
        .key(format!("source-{i}"))
        .role("button")
        .label(format!("Open {}", src.name))
        .focusable(true)
        .w_full()
        .h(64.0)
        .px(14.0)
        .gap(16.0)
        .center_y()
        .radius(10.0)
        .child(card_glyph(if src.is_card { look::MUTED } else { look::FAINT }))
        .child(
            col().gap(3.0)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(text(src.name.clone()).font(look::H2).color(look::INK).truncate())
                .child(text(src.root.display().to_string()).font(look::SMALL).color(look::FAINT).truncate_middle()),
        );
    let ejecting_this = s.ejecting.as_ref() == Some(&src.root);
    if src.is_card {
        r = r.child(if ejecting_this {
            spinner(&format!("source-{i}-eject-spin"), look::MUTED)
        } else {
            let can = s.ejecting.is_none() && !s.card_busy();
            let (root, name) = (src.root.clone(), src.name.clone());
            let b = look::round(&format!("source-{i}-eject"), "⏏", &format!("Eject {}", src.name), 30.0, Color::WHITE, can)
                .help("Eject");
            if can { b.on_press(move |s: &mut State| work::eject(s, root.clone(), name.clone())) } else { b }
        });
    }
    r = if scanning_this {
        r.child(spinner(&format!("source-{i}-spin"), look::MUTED))
    } else {
        r.child(text("›").font(look::H1).color(look::FAINT))
    };
    if !busy {
        r = r
            .cursor(Cursor::Pointer)
            .hover(Color::WHITE.alpha(0.035))
            .press(Color::WHITE.alpha(0.06))
            .on_press(move |s: &mut State| work::open_source(s, root.clone(), name.clone()));
    }
    r
}

/// A thin SD-card outline.
fn card_glyph(color: Color) -> El {
    el().size(22.0, 28.0)
        .radius(3.5)
        .border(1.2, color)
        .a11y_hidden()
        .child(
            row().absolute(4.5, 4.0).gap(2.5)
                .child(el().size(1.5, 5.0).fill(color))
                .child(el().size(1.5, 5.0).fill(color))
                .child(el().size(1.5, 5.0).fill(color)),
        )
}
