//! Headless scenes (`--scene NAME`) seeded with fake shots and procedurally painted pictures,
//! so every screen renders without a card. Also the fixture for the UI tests.

use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use rune::Pixels;

use crate::model::{CloudConfig, Decision, ExportProgress, Photo, Provider, Source};

use super::previews::{BIG_PX, THUMB_PX};
use super::state::{Screen, State, Status};

#[allow(clippy::type_complexity)]
pub const SCENES: &[(&str, fn(&mut State))] = &[
    ("home", home),
    ("home-scanning", home_scanning),
    ("cull", cull),
    ("cull-swipe-keep", cull_swipe_keep),
    ("cull-swipe-delete", cull_swipe_delete),
    ("cull-done", cull_done),
    ("review", review),
    ("review-delete", review_delete),
    ("export", export),
    ("export-offline", export_offline),
    ("settings", settings),
];

/// Sky, ground and sun colours per picture.
const PALETTES: [([u8; 3], [u8; 3], [u8; 3]); 7] = [
    ([255, 166, 120], [58, 40, 92], [255, 236, 170]),
    ([120, 200, 255], [30, 90, 70], [255, 255, 235]),
    ([196, 150, 255], [40, 30, 70], [255, 200, 240]),
    ([255, 214, 120], [120, 60, 30], [255, 250, 220]),
    ([150, 220, 210], [20, 60, 80], [240, 255, 250]),
    ([250, 130, 150], [70, 30, 50], [255, 220, 200]),
    ([180, 190, 205], [50, 55, 60], [250, 250, 250]),
];

/// A little landscape: graded sky, sun glow, rolling horizon. Portrait every fifth shot.
pub fn picture(i: usize) -> Pixels {
    let (w, h) = if i % 5 == 3 { (320u32, 480u32) } else { (600u32, 400u32) };
    let (sky, ground, sun) = PALETTES[i % PALETTES.len()];
    let mix = |a: [u8; 3], b: [u8; 3], t: f32| -> [f32; 3] {
        std::array::from_fn(|k| a[k] as f32 + (b[k] as f32 - a[k] as f32) * t)
    };
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    let phase = i as f32 * 1.7;
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let horizon = 0.62 + 0.05 * (u * 5.0 + phase).sin() + 0.02 * (u * 17.0 + phase).sin();
            let land = ((v - horizon) * h as f32 + 0.5).clamp(0.0, 1.0);
            let air = mix(sky, ground, (v / horizon).min(1.0).powf(2.2) * 0.5);
            let (du, dv) = (u - 0.25 - 0.08 * (i % 7) as f32, (v - 0.4) * 0.75);
            let glow = (1.0 - ((du * du + dv * dv).sqrt() / 0.16)).clamp(0.0, 1.0).powf(0.6);
            let air: [f32; 3] = std::array::from_fn(|k| air[k] + (sun[k] as f32 - air[k]) * glow);
            let soil = mix(ground, [10, 10, 16], (v - horizon).max(0.0) * 1.6);
            for k in 0..3 {
                rgba.push((air[k] + (soil[k] - air[k]) * land).clamp(0.0, 255.0) as u8);
            }
            rgba.push(255);
        }
    }
    let p = Pixels::new();
    p.set(w, h, rgba);
    p
}

pub fn fake_photo(i: usize) -> Photo {
    let name = format!("DSCF{:04}", 1201 + i);
    let dir = PathBuf::from("/Volumes/FUJI_X-T5/DCIM/100_FUJI");
    let has_raw = i % 3 != 2;
    let mut files = vec![dir.join(format!("{name}.JPG"))];
    if has_raw {
        files.push(dir.join(format!("{name}.RAF")));
    }
    Photo {
        id: format!("DCIM/100_FUJI/{name}"),
        primary: files[0].clone(),
        files,
        // 12 Mar 2026, 16:20 + a shot every ~47 s.
        taken: Some(UNIX_EPOCH + Duration::from_secs(1_773_332_400 + i as u64 * 47)),
        bytes: if has_raw { 33_400_000 + i as u64 * 310_000 } else { 11_900_000 + i as u64 * 120_000 },
        has_raw,
    }
}

/// Open a fake card of `n` shots with pictures already "loaded".
pub fn seed(s: &mut State, n: usize) {
    let photos: Vec<Photo> = (0..n).map(fake_photo).collect();
    s.begin_session(PathBuf::from("/Volumes/FUJI_X-T5"), "FUJI_X-T5".into(), photos, Default::default());
    for i in 0..n {
        let px = picture(i);
        let id = s.photos[i].id.clone();
        s.previews.insert(&id, THUMB_PX, px.clone(), &|_| 0);
        s.previews.insert(&id, BIG_PX, px, &|_| 0);
    }
    s.online = Some(true);
}

/// Decide the first `k` shots in a fixed keep/delete pattern.
pub fn decide_first(s: &mut State, k: usize) {
    for i in 0..k {
        let d = if i % 3 == 1 { Decision::Delete } else { Decision::Keep };
        s.decide(d);
    }
    s.flying.clear();
}

fn home(s: &mut State) {
    s.sources = vec![
        Source { name: "FUJI_X-T5".into(), root: "/Volumes/FUJI_X-T5".into(), is_card: true },
        Source { name: "EOS_DIGITAL".into(), root: "/Volumes/EOS_DIGITAL".into(), is_card: true },
    ];
}

fn home_scanning(s: &mut State) {
    home(s);
    s.scanning = Some("FUJI_X-T5".into());
}

fn cull(s: &mut State) {
    seed(s, 24);
    decide_first(s, 5);
}

fn cull_swipe_keep(s: &mut State) {
    cull(s);
    s.dragging = true;
    s.drag_dx = 150.0;
}

fn cull_swipe_delete(s: &mut State) {
    cull(s);
    s.dragging = true;
    s.drag_dx = -110.0;
}

fn cull_done(s: &mut State) {
    seed(s, 12);
    decide_first(s, 12);
}

fn ready_cloud(s: &mut State) {
    s.cloud = CloudConfig {
        provider: Provider::R2,
        r2_account_id: "3f6c1b2e9d8a4c7b".into(),
        bucket: "photo-archive".into(),
        prefix: "sdcull".into(),
        access_key_id: "AKIAEXAMPLE".into(),
        ..Default::default()
    };
    s.secret_saved = true;
    s.form.load(&s.cloud.clone());
}

fn review(s: &mut State) {
    seed(s, 24);
    decide_first(s, 17);
    ready_cloud(s);
    s.open_review();
}

fn review_delete(s: &mut State) {
    review(s);
    s.set_filter(super::state::Filter::Delete);
    s.notice = None;
}

fn export(s: &mut State) {
    review(s);
    s.export.running = true;
    s.export.progress = ExportProgress {
        files_done: 14,
        files_total: 23,
        files_skipped: 3,
        bytes_done: 341_000_000,
        bytes_total: 512_000_000,
        current: "DSCF1209.RAF".into(),
    };
}

fn export_offline(s: &mut State) {
    review(s);
    s.online = Some(false);
}

fn settings(s: &mut State) {
    cull(s);
    ready_cloud(s);
    s.settings_open = true;
    s.form.test = Status::Done(Ok(()));
    s.screen = Screen::Cull;
}
