use super::*;
use std::process::Command;

fn touch(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Minimal JPEG-ish file: SOI + APP1 Exif with DateTimeOriginal + EOI (enough for the EXIF reader).
fn jpeg_with_dto(dto: &str) -> Vec<u8> {
    let mut t = Vec::new();
    t.extend_from_slice(b"MM\0\x2a\0\0\0\x08");
    // IFD0 @8: 1 entry (ExifIFDPointer -> 26), next=0
    t.extend_from_slice(&1u16.to_be_bytes());
    t.extend_from_slice(&[0x87, 0x69, 0, 4, 0, 0, 0, 1]);
    t.extend_from_slice(&26u32.to_be_bytes());
    t.extend_from_slice(&0u32.to_be_bytes());
    // Exif IFD @26: 1 entry (DateTimeOriginal ASCII 20 @ 44), next=0
    t.extend_from_slice(&1u16.to_be_bytes());
    t.extend_from_slice(&[0x90, 0x03, 0, 2, 0, 0, 0, 20]);
    t.extend_from_slice(&44u32.to_be_bytes());
    t.extend_from_slice(&0u32.to_be_bytes());
    assert_eq!(t.len(), 44);
    t.extend_from_slice(dto.as_bytes());
    t.push(0);
    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend_from_slice(&t);
    let mut j = vec![0xFF, 0xD8, 0xFF, 0xE1];
    j.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    j.extend_from_slice(&app1);
    j.extend_from_slice(&[0xFF, 0xD9]);
    j
}

fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> SystemTime {
    use chrono::TimeZone;
    let ts = chrono::Local.with_ymd_and_hms(y, mo, d, h, mi, s).earliest().unwrap().timestamp();
    UNIX_EPOCH + std::time::Duration::from_secs(ts as u64)
}

#[test]
fn groups_raw_jpeg_xmp_and_skips_hidden() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let d = root.join("DCIM/100FUJI");
    touch(&d.join("DSCF0001.JPG"), &jpeg_with_dto("2024:05:01 10:00:00"));
    touch(&d.join("DSCF0001.RAF"), &[0u8; 100]);
    touch(&d.join("dscf0001.xmp"), b"<x/>");
    touch(&d.join("DSCF0002.RAF"), &[0u8; 50]);
    touch(&d.join("DSCF0002.RAF.xmp"), b"<x/>");
    touch(&d.join("IMG_0003.HEIC"), b"notreally");
    touch(&d.join("IMG_0003.DNG"), b"nope");
    touch(&d.join("lonely.xmp"), b"<x/>");
    touch(&d.join("notes.txt"), b"hi");
    touch(&d.join("._DSCF0001.JPG"), b"appledouble");
    touch(&root.join("DCIM/.Trashes/501/OLD.JPG"), b"x");
    touch(&root.join("DCIM/.Spotlight-V100/x.jpg"), b"x");
    // Outside DCIM: ignored when DCIM exists.
    touch(&root.join("MISC/OTHER.JPG"), b"x");

    let photos = scan(root).unwrap();
    let ids: Vec<&str> = photos.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(photos.len(), 3, "{ids:?}");

    let p1 = photos.iter().find(|p| p.id == "DCIM/100FUJI/DSCF0001").unwrap();
    assert_eq!(p1.primary, d.join("DSCF0001.JPG"));
    assert_eq!(p1.files.len(), 3);
    assert!(p1.has_raw);
    let jlen = jpeg_with_dto("2024:05:01 10:00:00").len() as u64;
    assert_eq!(p1.bytes, jlen + 100 + 4);
    assert_eq!(p1.taken, Some(local(2024, 5, 1, 10, 0, 0)));
    assert_eq!(p1.name(), "DSCF0001");

    let p2 = photos.iter().find(|p| p.id == "DCIM/100FUJI/DSCF0002").unwrap();
    assert_eq!(p2.primary, d.join("DSCF0002.RAF"));
    assert_eq!(p2.files.len(), 2, "RAF.xmp sidecar joins the shot");
    assert!(p2.has_raw);
    assert!(p2.taken.is_some(), "falls back to mtime");

    let p3 = photos.iter().find(|p| p.id == "DCIM/100FUJI/IMG_0003").unwrap();
    assert_eq!(p3.primary, d.join("IMG_0003.HEIC"));
    assert!(p3.has_raw);

    for p in &photos {
        for f in &p.files {
            assert!(!f.file_name().unwrap().to_string_lossy().starts_with('.'));
        }
    }
}

#[test]
fn sorts_by_taken_then_name_and_scans_plain_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    touch(&root.join("a/ZZZ.jpg"), &jpeg_with_dto("2020:01:01 00:00:00"));
    touch(&root.join("b/AAA.jpg"), &jpeg_with_dto("2021:01:01 00:00:00"));
    touch(&root.join("b/BBB.jpg"), &jpeg_with_dto("2021:01:01 00:00:00"));
    let photos = scan(root).unwrap();
    let ids: Vec<&str> = photos.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["a/ZZZ", "b/AAA", "b/BBB"]);
    assert!(!photos[0].has_raw);
}

#[test]
fn scan_missing_root_errors() {
    assert!(scan(Path::new("/definitely/not/here")).is_err());
}

#[test]
fn decisions_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    let root = tmp.path().join("card");
    fs::create_dir_all(&root).unwrap();
    assert!(load_decisions_in(&store, &root).is_empty());

    let mut d = HashMap::new();
    d.insert("DCIM/100/A".to_string(), Decision::Keep);
    d.insert("DCIM/100/B".to_string(), Decision::Delete);
    d.insert("DCIM/100/C".to_string(), Decision::Undecided);
    save_decisions_in(&store, &root, &d).unwrap();

    let back = load_decisions_in(&store, &root);
    assert_eq!(back.len(), 2);
    assert_eq!(back["DCIM/100/A"], Decision::Keep);
    assert_eq!(back["DCIM/100/B"], Decision::Delete);
    let text = fs::read_to_string(decisions_file(&store, &root)).unwrap();
    assert!(text.contains("\"keep\"") && !text.contains("DCIM/100/C"));

    // Overwrite works; no temp files left behind.
    d.insert("DCIM/100/A".to_string(), Decision::Delete);
    save_decisions_in(&store, &root, &d).unwrap();
    assert_eq!(load_decisions_in(&store, &root)["DCIM/100/A"], Decision::Delete);
    assert_eq!(fs::read_dir(&store).unwrap().count(), 1);

    // A different root gets its own file.
    let other = tmp.path().join("card2");
    fs::create_dir_all(&other).unwrap();
    assert!(load_decisions_in(&store, &other).is_empty());
}

/// 24-bit BMP, left half red / right half blue (sips reads BMP).
fn bmp(w: u32, h: u32) -> Vec<u8> {
    let row_len = (w * 3).div_ceil(4) * 4;
    let size = row_len * h;
    let mut b = b"BM".to_vec();
    for v in [54 + size, 0, 54, 40] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    for v in [0u32, size, 2835, 2835, 0, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for _ in 0..h {
        let mut row: Vec<u8> = (0..w).flat_map(|x| if x < w / 2 { [0, 0, 255] } else { [255, 0, 0] }).collect();
        row.resize(row_len as usize, 0);
        b.extend_from_slice(&row);
    }
    b
}

fn make_jpeg(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
    let src = dir.join(format!("{name}.bmp"));
    fs::write(&src, bmp(w, h)).unwrap();
    let out = dir.join(format!("{name}.jpg"));
    let st = Command::new("/usr/bin/sips").args(["-s", "format", "jpeg"]).arg(&src).arg("--out").arg(&out).output().unwrap();
    assert!(st.status.success());
    fs::remove_file(&src).unwrap();
    out
}

fn photo_for(path: &Path) -> Photo {
    Photo {
        id: "x".into(),
        primary: path.to_path_buf(),
        files: vec![path.to_path_buf()],
        taken: None,
        bytes: 0,
        has_raw: false,
    }
}

#[test]
fn preview_downscales_and_caches() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let src = make_jpeg(tmp.path(), "big", 640, 320);
    let photo = photo_for(&src);

    let b = preview_bytes_in(&photo, 100, &cache).expect("preview");
    assert!(jpeg::is_jpeg(&b));
    let (w, h) = jpeg::dimensions(&b).unwrap();
    assert!(w.max(h) <= 100 && w.max(h) >= 90, "{w}x{h}");
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1, "one cached file, no temp leftovers");

    let again = preview_bytes_in(&photo, 100, &cache).unwrap();
    assert_eq!(again, b);

    // Already small enough: original bytes, no upscaling.
    let orig = preview_bytes_in(&photo, 2000, &cache).unwrap();
    assert_eq!(orig, fs::read(&src).unwrap());

    assert!(preview_bytes_in(&photo_for(&tmp.path().join("missing.jpg")), 100, &cache).is_none());
    assert!(preview_bytes_in(&photo, 0, &cache).is_none());
}

#[test]
fn preview_concurrent_same_photo() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let src = make_jpeg(tmp.path(), "c", 500, 400);
    let photo = photo_for(&src);
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..6).map(|_| s.spawn(|| preview_bytes_in(&photo, 64, &cache))).collect();
        for h in hs {
            let b = h.join().unwrap().expect("preview");
            let (w, h) = jpeg::dimensions(&b).unwrap();
            assert!(w.max(h) <= 64);
        }
    });
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
}

#[test]
fn preview_raw_falls_back_to_embedded_jpeg() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let small = fs::read(make_jpeg(tmp.path(), "thumb", 80, 60)).unwrap();
    let large = fs::read(make_jpeg(tmp.path(), "full", 600, 300)).unwrap();
    let mut raw = b"NOT A REAL RAW FILE\xff\xd8\xff junk".to_vec();
    raw.extend_from_slice(&small);
    raw.extend_from_slice(&[0x13; 500]);
    raw.extend_from_slice(&large);
    raw.extend_from_slice(&[0x42; 300]);
    let path = tmp.path().join("X0001.NEF");
    fs::write(&path, &raw).unwrap();

    assert_eq!(&raw[jpeg::largest_embedded(&raw).unwrap()], &large[..]);

    let b = preview_bytes_in(&photo_for(&path), 200, &cache).expect("embedded preview");
    let (w, h) = jpeg::dimensions(&b).unwrap();
    assert_eq!((w, h), (200, 100));
}

#[test]
fn ids_use_forward_slashes_without_extension() {
    assert_eq!(make_id(Path::new("/V/CARD"), Path::new("/V/CARD/DCIM/100/IMG_1.JPG")), "DCIM/100/IMG_1");
}

/// Moves a temp file into the real ~/.Trash. Run manually: cargo test scan:: -- --ignored
#[test]
#[ignore]
fn trash_moves_files() {
    let tmp = tempfile::tempdir_in(home()).unwrap();
    let a = tmp.path().join("sdcull-trash-test.jpg");
    let b = tmp.path().join("sdcull-trash-test.xmp");
    fs::write(&a, b"x").unwrap();
    fs::write(&b, b"x").unwrap();
    let mut p = photo_for(&a);
    p.files.push(b.clone());
    p.files.push(tmp.path().join("already-gone.raf"));
    move_to_trash(&p).unwrap();
    assert!(!a.exists() && !b.exists());
}

/// Timing for a 24 MP JPEG, cold vs cached. Run manually with --ignored --nocapture.
#[test]
#[ignore]
fn bench_preview_24mp() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let src = make_jpeg(tmp.path(), "big", 6000, 4000);
    let p = photo_for(&src);
    for max in [512, 2048] {
        let t = std::time::Instant::now();
        let b = preview_bytes_in(&p, max, &cache).unwrap();
        let cold = t.elapsed();
        let t = std::time::Instant::now();
        preview_bytes_in(&p, max, &cache).unwrap();
        eprintln!("max_px={max}: cold {cold:?}, cached {:?}, {} KB", t.elapsed(), b.len() / 1024);
    }
    println!("sources: {:?}", find_sources());
}

#[test]
fn eject_refuses_a_path_that_is_not_mounted() {
    let err = eject(std::path::Path::new("/Volumes/__sdcull_no_such_card__")).unwrap_err();
    assert!(err.contains("isn't mounted"), "{err}");
}
