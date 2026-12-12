//! Everything that blocks (scan/export calls) runs here, off the UI thread, and reports back
//! through `AppHandle::update`. Without a handle (tests, headless scenes) these are no-ops.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use rune::{MessageButton, MessageDialog, MessageResult};

use crate::export;
use crate::model::{CloudConfig, Decision};
use crate::scan;

use super::state::{State, Status};

const SOURCES_EVERY: Duration = Duration::from_secs(3);
const ONLINE_EVERY: Duration = Duration::from_secs(15);

fn thread(name: &str, f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().name(name.into()).spawn(f).ok();
}

/// Once, after the first frame: card watcher, online watcher, decision saver, preview workers,
/// saved cloud settings.
pub fn start(s: &mut State) {
    let Some(h) = s.handle.clone() else { return };
    s.previews.start(h.clone());

    let (tx, rx) = mpsc::channel::<(PathBuf, HashMap<String, Decision>)>();
    s.saver = Some(tx);
    thread("sdcull-saver", move || {
        while let Ok(mut job) = rx.recv() {
            // Coalesce a burst of decisions into one write.
            std::thread::sleep(Duration::from_millis(250));
            while let Ok(newer) = rx.try_recv() {
                job = newer;
            }
            if let Err(e) = scan::save_decisions(&job.0, &job.1) {
                eprintln!("sdcull: saving decisions failed: {e}");
            }
        }
    });

    let hs = h.clone();
    thread("sdcull-sources", move || {
        loop {
            let found = scan::find_sources();
            hs.update_if(move |s, _| {
                if s.sources == found {
                    return false;
                }
                s.sources = found;
                true
            });
            std::thread::sleep(SOURCES_EVERY);
        }
    });

    let ho = h.clone();
    thread("sdcull-online", move || {
        loop {
            let online = export::is_online();
            ho.update_if(move |s, _| {
                let changed = s.online != Some(online);
                s.online = Some(online);
                changed
            });
            std::thread::sleep(ONLINE_EVERY);
        }
    });

    thread("sdcull-config", move || {
        let cfg = export::load_config();
        let saved = export::load_secret().is_some_and(|k| !k.is_empty());
        h.update(move |s, tx| {
            tx.instant();
            s.form.load(&cfg);
            s.cloud = cfg;
            s.secret_saved = saved;
        });
    });
}

/// Scan `root` and open it in the cull view.
pub fn open_source(s: &mut State, root: PathBuf, name: String) {
    if s.scanning.is_some() {
        return;
    }
    s.scan_error = None;
    s.scanning = Some(name.clone());
    let Some(h) = s.handle.clone() else { return };
    thread("sdcull-scan", move || {
        let result = scan::scan(&root);
        let decisions = scan::load_decisions(&root);
        h.update(move |s, _| match result {
            Ok(photos) if photos.is_empty() => {
                s.scanning = None;
                s.scan_error = Some(format!("No photos found in {name}."));
            }
            Ok(photos) => s.begin_session(root, name, photos, decisions),
            Err(e) => {
                s.scanning = None;
                s.scan_error = Some(format!("Couldn't read {name}: {e}"));
            }
        });
    });
}

/// A folder from the Open dialog or a drop.
pub fn open_path(s: &mut State, path: &Path) {
    let dir = if path.is_dir() { path.to_path_buf() } else { path.parent().map(Path::to_path_buf).unwrap_or_default() };
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string());
    open_source(s, dir, name);
}

/// Eject the card mounted at `root`. Leaves the cull session first if it's on that card.
pub fn eject(s: &mut State, root: PathBuf, name: String) {
    if s.ejecting.is_some() || s.card_busy() {
        return;
    }
    if s.root.as_ref().is_some_and(|r| r.starts_with(&root)) {
        s.close_session();
    }
    s.eject_notice = None;
    s.ejecting = Some(root.clone());
    let Some(h) = s.handle.clone() else { return };
    thread("sdcull-eject", move || {
        let result = scan::eject(&root);
        h.update(move |s, _| {
            s.ejecting = None;
            match result {
                Ok(()) => {
                    s.sources.retain(|src| src.root != root);
                    s.eject_notice = Some((true, format!("{name} ejected. Safe to remove.")));
                }
                Err(e) => s.eject_notice = Some((false, format!("Couldn't eject {name}: {e}"))),
            }
        });
    });
}

/// Ask, then move every rejected shot to the Trash.
pub fn confirm_trash(s: &mut State) {
    let n = s.rejects().len();
    if n == 0 || s.trashing {
        return;
    }
    let dialog = MessageDialog::warning(format!("Move {n} rejected shot{} to the Trash?", plural(n)))
        .detail("Every file of each shot (RAW, JPEG and sidecars) goes to the Trash. You can put them back from the Trash in Finder.")
        .button(MessageButton::destructive("Move to Trash"))
        .button(MessageButton::cancel("Cancel"));
    match dialog.try_show() {
        MessageResult::Clicked(0) => trash(s),
        MessageResult::Unsupported => s.trash_confirm = true,
        _ => {}
    }
}

pub fn trash(s: &mut State) {
    s.trash_confirm = false;
    let rejects = s.rejects();
    if rejects.is_empty() {
        return;
    }
    s.trashing = true;
    let Some(h) = s.handle.clone() else { return };
    thread("sdcull-trash", move || {
        let mut moved = Vec::new();
        let mut failed = Vec::new();
        for p in &rejects {
            match scan::move_to_trash(p) {
                Ok(()) => moved.push(p.id.clone()),
                Err(e) => failed.push(format!("{}: {e}", p.name())),
            }
        }
        h.update(move |s, _| {
            s.trashing = false;
            let n = moved.len();
            s.remove_photos(&moved);
            s.notice = Some(if failed.is_empty() {
                (true, format!("Moved {n} shot{} to the Trash.", plural(n)))
            } else {
                (false, format!("Moved {n}; {} failed — {}", failed.len(), failed.join("; ")))
            });
        });
    });
}

/// Upload the keepers. Progress streams into `s.export`.
pub fn start_export(s: &mut State) {
    if s.export.running {
        return;
    }
    let photos = s.keepers();
    if photos.is_empty() {
        return;
    }
    let cfg = s.cloud.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    s.export.cancel = cancel.clone();
    s.export.running = true;
    s.export.result = None;
    s.export.progress = Default::default();
    s.export.progress.files_total = photos.iter().map(|p| p.files.len()).sum();
    s.export.progress.bytes_total = photos.iter().map(|p| p.bytes).sum();
    let Some(h) = s.handle.clone() else { return };
    thread("sdcull-export", move || {
        let result = match export::load_secret() {
            None => Err("No secret access key saved. Open Cloud settings to add it.".to_owned()),
            Some(secret) => {
                let hp = h.clone();
                let mut last = std::time::Instant::now() - Duration::from_secs(1);
                export::upload(&photos, &cfg, &secret, &cancel, &mut |p| {
                    // At most ~20 UI updates a second.
                    if last.elapsed() >= Duration::from_millis(50) || p.files_done == p.files_total {
                        last = std::time::Instant::now();
                        let p = p.clone();
                        hp.update(move |s, _| s.export.progress = p);
                    }
                })
            }
        };
        let cancelled = cancel.load(Ordering::Relaxed);
        h.update(move |s, _| {
            s.export.running = false;
            if let Ok(p) = &result {
                s.export.progress = p.clone();
            }
            s.export.result = Some(match result {
                Err(e) if cancelled && e == "Cancelled" => Err("Cancelled.".into()),
                Err(e) if cancelled => Err(format!("Cancelled. {e}")),
                r => r,
            });
        });
    });
}

pub fn cancel_export(s: &mut State) {
    s.export.cancel.store(true, Ordering::Relaxed);
}

/// Test the settings as typed (falling back to the saved secret).
pub fn test_connection(s: &mut State) {
    let cfg = s.form.config();
    let typed = s.form.secret.text.clone();
    s.form.test = Status::Busy;
    let Some(h) = s.handle.clone() else { return };
    thread("sdcull-test", move || {
        let secret = if typed.is_empty() { export::load_secret().unwrap_or_default() } else { typed };
        let r = if secret.is_empty() {
            Err("Enter the secret access key first.".to_owned())
        } else {
            export::test_connection(&cfg, &secret)
        };
        h.update(move |s, _| s.form.test = Status::Done(r));
    });
}

pub fn save_settings(s: &mut State) {
    let cfg: CloudConfig = s.form.config();
    let secret = std::mem::take(&mut s.form.secret.text);
    s.form.secret = rune::TextEdit::default().secure();
    s.form.save = Status::Busy;
    let Some(h) = s.handle.clone() else {
        s.cloud = cfg;
        return;
    };
    thread("sdcull-save-settings", move || {
        let mut r = export::save_config(&cfg).map_err(|e| format!("Couldn't save settings: {e}"));
        let mut saved_secret = false;
        if r.is_ok() && !secret.is_empty() {
            r = export::save_secret(&secret).map_err(|e| format!("Couldn't save the secret to the Keychain: {e}"));
            saved_secret = r.is_ok();
        }
        h.update(move |s, _| {
            if r.is_ok() {
                s.cloud = cfg;
                s.secret_saved |= saved_secret;
            }
            s.form.save = Status::Done(r);
        });
    });
}

pub fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}
