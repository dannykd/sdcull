//! Draws SDCull's app icon with Rune. Render it headless at 1024×1024 on a transparent background:
//!
//! ```sh
//! cargo run --bin make_icon -- --snap icon.png --size 1024x1024 --scale 1 --settle
//! ```
//!
//! `scripts/bundle.sh` does this and turns the PNG into AppIcon.icns.

use rune::{AppSpec, Color, Cx, El, col, el, text};
use rune::tok::TextStyle;

/// sRGB hex → Rune's linear-light colour.
fn hex(rgb: u32) -> Color {
    let ch = |v: u32| {
        let c = v as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    Color { r: ch((rgb >> 16) & 0xff), g: ch((rgb >> 8) & 0xff), b: ch(rgb & 0xff), a: 1.0 }
}

const PI: f32 = std::f32::consts::PI;

/// A photo print: sky gradient, a soft sun, a dark hill line, white border.
fn print(w: f32, h: f32, sky: [u32; 3], hill: u32, sun: [f32; 2]) -> El {
    let r = 28.0;
    el().size(w, h)
        .radius(r)
        .continuous_corners()
        .clip_rounded(r)
        .fill(hex(sky[0]))
        .linear_gradient(PI, [(0.0, hex(sky[0])), (0.55, hex(sky[1])), (1.0, hex(sky[2]))])
        .child(
            el().size(w * 0.34, w * 0.34)
                .absolute(w * sun[0] - w * 0.17, h * sun[1] - w * 0.17)
                .radial_gradient(
                    [0.5, 0.5],
                    w * 0.17,
                    [(0.0, hex(0xfff3dc)), (0.55, hex(0xffd9b0).alpha(0.9)), (1.0, hex(0xffd9b0).alpha(0.0))],
                ),
        )
        .child(
            // The hill: a very wide, low rounded shape across the bottom.
            el().size(w * 1.6, h * 0.9)
                .absolute(-w * 0.3, h * 0.66)
                .radius(h * 0.45)
                .fill(hex(hill)),
        )
        .child(
            el().absolute(0.0, 0.0)
                .size(w, h)
                .radius(r)
                .continuous_corners()
                .border(14.0, hex(0xf5f3ef)),
        )
}

fn view(_: &(), _: &mut Cx<()>) -> El {
    // macOS icon grid: an 824-point squircle centred in 1024, with room for its shadow.
    let tile = 824.0;
    let back = print(470.0, 340.0, [0x3b4a6b, 0x6a5a86, 0x2a2440], 0x1c1830, [0.3, 0.45])
        .absolute(150.0, 250.0)
        .rotate(-0.17)
        .opacity(0.55)
        .shadow(18.0, 50.0, Color::BLACK.alpha(0.45));
    let front = print(500.0, 360.0, [0xff9e7a, 0xf27b86, 0x6b4a8c], 0x2b1b3d, [0.66, 0.46])
        .absolute(180.0, 230.0)
        .rotate(0.09)
        .shadow(26.0, 70.0, Color::BLACK.alpha(0.55));
    let check = el()
        .size(150.0, 150.0)
        .absolute(574.0, 508.0)
        .radius(75.0)
        .fill(hex(0x6fcf97))
        .border(10.0, hex(0x141416))
        .shadow(10.0, 30.0, Color::BLACK.alpha(0.4))
        .center()
        .child(text("✓").font(TextStyle::new(86.0, 700.0)).color(hex(0x0f2a1b)));

    let squircle = el()
        .size(tile, tile)
        .radius(185.0)
        .continuous_corners()
        .clip_rounded(185.0)
        .fill(hex(0x1d1d20))
        .linear_gradient(PI, [(0.0, hex(0x2a2a2e)), (1.0, hex(0x0b0b0c))])
        .border(2.0, Color::WHITE.alpha(0.10))
        .child(back)
        .child(front)
        .child(check);

    col().w_full()
        .h_full()
        .center()
        .child(el().size(tile, tile).shadow(14.0, 40.0, Color::BLACK.alpha(0.35)).radius(185.0).continuous_corners().child(squircle))
}

fn main() {
    rune::App::new(AppSpec::new("SDCull icon", (1024.0, 1024.0), || (), view)).transparent(true).run();
}
