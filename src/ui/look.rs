//! Design language: quiet, photo-first, minimal.
//!
//! - Near-black canvas, no panels: structure comes from spacing and hairlines, not boxes.
//! - One ink colour at three strengths (INK, MUTED, FAINT) for all text.
//! - Decision colours (soft green / coral) only ever appear small: dots, a pill, a stroke.
//! - Pill buttons; the one primary action per screen is solid white.
//! - Keyboard shortcuts live in tooltips, never on screen.

use rune::tok::TextStyle;
use rune::{Color, Cursor, El, LoopSpec, el, row, text};

/// Rune colours are linear-light sRGB; values are pre-decoded from the sRGB hex in the comment.
const fn lin(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

/// Window canvas.
pub const BG: Color = lin(0.00335, 0.00335, 0.00368); // #0a0a0b
/// Sheets and dialogs only.
pub const PANEL: Color = lin(0.00802, 0.00802, 0.00913); // #161618
/// Behind a photo while it loads.
pub const MAT: Color = lin(0.00560, 0.00560, 0.00630); // #111112

pub const INK: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.92 };
pub const MUTED: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.55 };
pub const FAINT: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.30 };
pub const HAIRLINE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.08 };

pub const KEEP: Color = lin(0.16, 0.61, 0.30); // #6fcf97
pub const DELETE: Color = lin(0.89, 0.18, 0.19); // #f2777a

pub const DISPLAY: TextStyle = TextStyle::new(28.0, 500.0);
pub const H1: TextStyle = TextStyle::new(22.0, 500.0);
pub const H2: TextStyle = TextStyle::new(16.0, 500.0);
pub const TITLE: TextStyle = TextStyle::new(13.0, 500.0);
pub const BODY: TextStyle = TextStyle::new(13.0, 400.0);
pub const LABEL: TextStyle = TextStyle::new(12.0, 400.0);
pub const SMALL: TextStyle = TextStyle::new(11.0, 400.0);
/// Small caps-style overline.
pub const EYEBROW: TextStyle = TextStyle::new(10.5, 500.0);

/// Height of the top bar; the window's traffic lights are centred in it.
pub const BAR_H: f32 = 52.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Solid white pill: the one main action on a screen.
    Primary,
    /// Hairline pill.
    Secondary,
    /// Text only.
    Ghost,
    Delete,
}

/// A pill button. The caller attaches `.on_press(..)` (skipped when `enabled` is false).
pub fn button(key: &str, label: &str, kind: Kind, enabled: bool) -> El {
    let (fill, fg, border) = match kind {
        Kind::Primary => (INK, Color::BLACK, Color::TRANSPARENT),
        Kind::Secondary => (Color::TRANSPARENT, INK, Color::WHITE.alpha(0.14)),
        Kind::Ghost => (Color::TRANSPARENT, MUTED, Color::TRANSPARENT),
        Kind::Delete => (Color::TRANSPARENT, DELETE, DELETE.alpha(0.35)),
    };
    let mut b = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(32.0)
        .px(if kind == Kind::Ghost { 10.0 } else { 16.0 })
        .center()
        .radius(16.0)
        .fill(fill)
        .border(1.0, border)
        .child(text(label).font(TITLE).color(fg));
    if enabled {
        let hover = if kind == Kind::Primary { Color::WHITE } else { Color::WHITE.alpha(0.06) };
        b = b.cursor(Cursor::Pointer).hover(hover).press_scale(0.97);
    } else {
        b = b.disabled(true).opacity(0.35);
    }
    b
}

/// A round icon button: `glyph` centred in a `d`-point circle with a hairline ring.
/// `tint` colours the glyph and ring on hover.
pub fn round(key: &str, glyph: &str, label: &str, d: f32, tint: Color, enabled: bool) -> El {
    let mut b = el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .size(d, d)
        .center()
        .radius(d / 2.0)
        .border(1.0, HAIRLINE.alpha(0.14))
        .child(text(glyph).font(TextStyle::new(d * 0.36, 400.0)).color(if enabled { INK } else { FAINT }).a11y_hidden());
    if enabled {
        b = b
            .cursor(Cursor::Pointer)
            .hover(tint.alpha(0.10))
            .hover_border(tint.alpha(0.7))
            .press_scale(0.94);
    } else {
        b = b.disabled(true).opacity(0.4);
    }
    b
}

/// The "‹" back control in a top bar.
pub fn back(key: &str, label: &str) -> El {
    round(key, "‹", label, 28.0, Color::WHITE, true)
}

/// A small coloured dot.
pub fn dot(color: Color, d: f32) -> El {
    el().size(d, d).radius(d / 2.0).fill(color).a11y_hidden()
}

/// A quiet text tag, e.g. "RAW".
pub fn badge(label: &str, color: Color) -> El {
    el().h(18.0)
        .px(6.0)
        .center()
        .radius(9.0)
        .border(1.0, color.alpha(0.35))
        .child(text(label).font(EYEBROW.tracking(0.6)).color(color))
}

/// Three softly pulsing dots: indeterminate progress.
pub fn spinner(key: &str, color: Color) -> El {
    let mut r = row().key(key).role("progressbar").label("Working").gap(5.0).center();
    for i in 0..3 {
        r = r.child(
            el().size(5.0, 5.0)
                .radius(2.5)
                .fill(color)
                .looping(LoopSpec::opacity(0.9, i as f64 * 0.15, 0.15, 1.0)),
        );
    }
    r
}

/// A hairline determinate progress bar, `frac` in 0..=1.
pub fn progress_bar(key: &str, frac: f32, color: Color) -> El {
    let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    el().key(key)
        .role("progressbar")
        .label("Progress")
        .w_full()
        .h(2.0)
        .radius(1.0)
        .fill(HAIRLINE)
        .child(el().key(format!("{key}-fill")).w_frac(frac).h_full().radius(1.0).fill(color).motion(rune::Spring::new(0.4, 0.0)))
}

/// The top bar shared by every screen: leaves room for the traffic lights, drags the window,
/// and lays out `left`, a centred `middle`, and `right`.
pub fn top_bar(key: &str, inset: f32, left: El, middle: El, right: El) -> El {
    let lead = if inset > 0.0 { inset + 16.0 } else { 20.0 };
    row()
        .key(key)
        .w_full()
        .h(BAR_H)
        .pl(lead)
        .pr(20.0)
        .center_y()
        .window_drag()
        .child(row().key(format!("{key}-left")).grow(1.0).shrink().min_w(0.0).gap(10.0).center_y().child(left))
        .child(row().key(format!("{key}-mid")).center().child(middle))
        .child(row().key(format!("{key}-right")).grow(1.0).shrink().min_w(0.0).gap(14.0).center_y().justify_end().child(right))
}
