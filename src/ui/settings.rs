//! Cloud settings sheet: provider, bucket, credentials (secret goes to the Keychain and is never
//! shown back), Test connection, Save.

use rune::{Color, Cursor, El, TextEdit, col, el, row, text, text_input};

use crate::model::Provider;

use super::look::{self, Kind, button, spinner};
use super::state::{SettingsForm, State, Status};
use super::work;

/// The header's settings button.
pub fn gear() -> El {
    button("open-settings", "Cloud", Kind::Ghost, true)
        .help("Cloud export settings (⌘,)")
        .on_press(|s: &mut State| s.settings_open = true)
}

type Lens = fn(&mut State) -> &mut TextEdit;

fn field(key: &str, label: &str, hint: &str, edit: &TextEdit, lens: Lens) -> El {
    col().gap(6.0).w_full()
        .child(text(label).font(look::SMALL).color(look::MUTED))
        .child(
            text_input(edit, look::BODY)
                .key(key)
                .label(label)
                .single_line()
                .placeholder(hint, look::FAINT.alpha(0.2))
                .color(look::INK)
                .w_full()
                .h(36.0)
                .px(12.0)
                .py(9.0)
                .radius(8.0)
                .fill(Color::WHITE.alpha(0.04))
                .border(1.0, if edit.focused { Color::WHITE.alpha(0.3) } else { Color::TRANSPARENT })
                .on_edit(lens),
        )
}

fn provider_tabs(f: &SettingsForm) -> El {
    let mut seg = row().key("provider").role("tablist").label("Provider").w_full().h(34.0).padding(3.0).gap(2.0).radius(17.0).fill(Color::WHITE.alpha(0.04));
    for (p, label) in [(Provider::R2, "Cloudflare R2"), (Provider::S3, "Amazon S3")] {
        let on = f.provider == p;
        seg = seg.child(
            el().key(format!("provider-{label}"))
                .role("tab")
                .label(label)
                .checked(on)
                .focusable(true)
                .grow(1.0)
                .h_full()
                .center()
                .radius(14.0)
                .cursor(Cursor::Pointer)
                .fill(if on { Color::WHITE.alpha(0.10) } else { Color::TRANSPARENT })
                .motion(rune::tok::motion::LEAD)
                .on_press(move |s: &mut State| s.form.provider = p)
                .child(text(label).font(look::LABEL).color(if on { look::INK } else { look::MUTED })),
        );
    }
    seg
}

fn status_line(key: &str, st: &Status<Result<(), String>>, ok: &str, busy: &str) -> El {
    match st {
        Status::Idle => el().key(key),
        Status::Busy => row().key(key).gap(8.0).center_y()
            .child(spinner(&format!("{key}-spin"), look::MUTED))
            .child(text(busy).font(look::SMALL).color(look::MUTED)),
        Status::Done(Ok(())) => row().key(key).role("status").child(text(format!("✓ {ok}")).font(look::SMALL).color(look::KEEP)),
        Status::Done(Err(e)) => row().key(key).role("status").child(text(e.clone()).font(look::SMALL).color(look::DELETE).shrink()),
    }
}

pub fn sheet(s: &State) -> El {
    let f = &s.form;
    let mut body = col().gap(14.0).w_full().child(provider_tabs(f));
    body = match f.provider {
        Provider::R2 => body.child(field("cfg-account", "Account ID", "Cloudflare account id (32 hex chars)", &f.account, |s| &mut s.form.account)),
        Provider::S3 => body.child(field("cfg-region", "Region", "us-east-1", &f.region, |s| &mut s.form.region)),
    };
    body = body
        .child(
            row().gap(12.0).w_full()
                .child(field("cfg-bucket", "Bucket", "my-photos", &f.bucket, |s| &mut s.form.bucket).grow(1.0).shrink().w_frac(0.5))
                .child(field("cfg-prefix", "Folder prefix", "sdcull (optional)", &f.prefix, |s| &mut s.form.prefix).grow(1.0).shrink().w_frac(0.5)),
        )
        .child(field("cfg-endpoint", "Custom endpoint", "Leave empty for the provider default", &f.endpoint, |s| &mut s.form.endpoint))
        .child(el().w_full().h(1.0).my(4.0).fill(look::HAIRLINE.alpha(0.06)))
        .child(field("cfg-key-id", "Access key ID", "", &f.key_id, |s| &mut s.form.key_id));

    let secret_hint = if s.secret_saved { "••••••••  saved — type to replace" } else { "" };
    let secret = field("cfg-secret", "Secret access key", secret_hint, &f.secret, |s| &mut s.form.secret);
    let saved = if s.secret_saved {
        row().key("secret-saved").gap(6.0).center_y()
            .child(look::dot(look::KEEP, 5.0))
            .child(text("Kept in your Mac's Keychain").font(look::SMALL).color(look::FAINT))
    } else {
        row().key("secret-saved").child(text("Stored in your Mac's Keychain once you save").font(look::SMALL).color(look::FAINT))
    };
    body = body.child(secret).child(saved);

    let busy = matches!(f.test, Status::Busy) || matches!(f.save, Status::Busy);
    let actions = row().w_full().gap(10.0).center_y()
        .child(button("cfg-test", "Test connection", Kind::Ghost, !busy).on_press(|s: &mut State| work::test_connection(s)))
        .child(el().grow(1.0))
        .child(button("cfg-cancel", "Cancel", Kind::Ghost, true).on_press(|s: &mut State| close(s)))
        .child(button("cfg-save", "Save", Kind::Primary, !busy).on_press(|s: &mut State| work::save_settings(s)));

    let panel = col()
        .key("settings")
        .role("dialog")
        .label("Cloud settings")
        .w(480.0)
        .max_h(680.0)
        .padding(32.0)
        .gap(20.0)
        .radius(18.0)
        .fill(look::PANEL)
        .border(1.0, look::HAIRLINE)
        .shadow(30.0, 80.0, Color::BLACK.alpha(0.7))
        .modal(true, |s: &mut State| close(s))
        .child(
            col().gap(6.0)
                .child(text("Cloud").font(look::H1).color(look::INK))
                .child(text("Keepers upload into dated folders. Anything already in the bucket is skipped.").w_full().font(look::LABEL).color(look::MUTED)),
        )
        .child(body)
        .child(status_line("cfg-test-status", &f.test, "Connected — the bucket is reachable.", "Testing…"))
        .child(status_line("cfg-save-status", &f.save, "Saved.", "Saving…"))
        .child(actions);

    col().key("settings-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .fill(Color::BLACK.alpha(0.6))
        .transition(rune::Transition::opacity())
        .child(panel)
}

pub fn close(s: &mut State) {
    s.settings_open = false;
    // Drop anything typed but not saved; never keep a typed secret around.
    s.form.load(&s.cloud.clone());
    s.form.test = Status::Idle;
    s.form.save = Status::Idle;
}
