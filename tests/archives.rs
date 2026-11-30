//! Import d'archives ZIP / CBZ et RAR / CBR, et miniature de la première page.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use img2comic::engine::{self, Control, ConvertOptions, Format, Outcome};
use img2comic::image_proc;

fn png(shade: u8) -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbImage::from_pixel(16, 24, image::Rgb([shade, 10, 10]))
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("reliure-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn write_zip(path: &Path, files: &[(&str, Vec<u8>)]) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, data) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

fn cbz_entries(path: &Path) -> Vec<(String, u8)> {
    let mut zip = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut f = zip.by_index(i).unwrap();
            let name = f.name().unwrap().to_string();
            let mut buf = Vec::new();
            f.read_to_end(&mut buf).unwrap();
            // Le canal rouge de la page identifie son origine.
            let red = image::load_from_memory(&buf)
                .unwrap()
                .to_rgb8()
                .get_pixel(8, 12)
                .0[0];
            (name, red)
        })
        .collect()
}

/// Rouge d'une page JPEG ≈ teinte d'origine (à la compression près).
fn near(a: u8, b: u8) -> bool {
    a.abs_diff(b) <= 8
}

#[test]
fn zip_with_chapters_is_merged_in_order() {
    image_proc::register_decoders();
    let dir = temp("zip");
    let cbz = dir.join("Monster — Tome 01.cbz");
    write_zip(
        &cbz,
        &[
            ("Monster/Chapitre 10/001.png", png(200)),
            ("Monster/Chapitre 2/002.png", png(120)),
            ("Monster/Chapitre 2/001.png", png(60)),
            ("__MACOSX/Monster/._001.png", vec![0; 10]),
            ("Monster/notes.txt", b"x".to_vec()),
        ],
    );

    // Une archive posée dans le dossier source est un volume.
    let vols = engine::scan_roots(std::slice::from_ref(&dir));
    assert_eq!(vols.len(), 1);
    let vol = &vols[0];
    assert_eq!(vol.name, "Monster — Tome 01");
    assert_eq!(vol.parts, 2, "deux chapitres");
    let order: Vec<String> = vol.pages.iter().map(|p| vol.display_name(p)).collect();
    assert_eq!(
        order,
        [
            "Monster/Chapitre 2/001.png",
            "Monster/Chapitre 2/002.png",
            "Monster/Chapitre 10/001.png"
        ]
    );

    // Sortie dans le même dossier que l'archive : la source n'est jamais écrasée.
    let report = engine::convert_volume(
        vol,
        Format::Cbz,
        &ConvertOptions::default(),
        &dir,
        &Control::default(),
        &|_| {},
    );
    assert_eq!(report.outcome, Outcome::Written);
    let out = report.output.unwrap();
    assert_eq!(engine::file_name(&out), "Monster — Tome 01 (Reliure).cbz");
    let entries = cbz_entries(&out);
    let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["001.jpg", "002.jpg", "003.jpg"]);
    assert!(near(entries[0].1, 60) && near(entries[1].1, 120) && near(entries[2].1, 200));
    let source = zip::ZipArchive::new(fs::File::open(&cbz).unwrap()).unwrap();
    assert_eq!(source.len(), 5, "archive source intacte");

    // Miniature de la première page (Chapitre 2/001.png).
    let thumb = engine::cover(vol, 240, 340).expect("miniature");
    let img = image::load_from_memory(&thumb).unwrap().to_rgb8();
    assert!(near(
        img.get_pixel(img.width() / 2, img.height() / 2).0[0],
        60
    ));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn damaged_page_in_zip_is_reported() {
    image_proc::register_decoders();
    let dir = temp("zipbad");
    let cbz = dir.join("Vol.zip");
    write_zip(
        &cbz,
        &[
            ("001.png", png(50)),
            ("002.png", b"\x89PNG\r\n\x1a\nbroken".to_vec()),
            ("003.png", vec![]),
        ],
    );
    let vol = engine::scan_archive(&cbz).unwrap();
    assert_eq!(vol.suspects.len(), 1, "l'entrée vide est signalée");
    let out = dir.join("out");
    let report = engine::convert_volume(
        &vol,
        Format::Pdf,
        &ConvertOptions::default(),
        &out,
        &Control::default(),
        &|_| {},
    );
    assert_eq!(report.outcome, Outcome::Written);
    assert_eq!(report.pages_ok, 1);
    let files: Vec<&str> = report.issues.iter().map(|i| i.file.as_str()).collect();
    assert_eq!(files, ["002.png", "003.png"]);
    assert_eq!(report.issues[0].path, cbz, "« Localiser » montre l'archive");
    let _ = fs::remove_dir_all(&dir);
}

/// Archive RAR solide créée avec WinRAR (test ignoré si Rar.exe est absent).
#[test]
fn solid_rar_is_read() {
    image_proc::register_decoders();
    let rar_exe = Path::new(r"C:\Program Files\WinRAR\Rar.exe");
    if !rar_exe.exists() {
        eprintln!("Rar.exe introuvable : test RAR ignoré");
        return;
    }
    let dir = temp("rar");
    let src = dir.join("src");
    for (rel, shade) in [
        ("Tome 02/Ch 1/001.png", 30u8),
        ("Tome 02/Ch 1/002.png", 90),
        ("Tome 02/Ch 3/001.png", 150),
    ] {
        let p = src.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, png(shade)).unwrap();
    }
    let cbr = dir.join("Tome 02.cbr");
    let status = std::process::Command::new(rar_exe)
        .args(["a", "-s", "-r", "-ep1", "-idq"])
        .arg(&cbr)
        .arg(src.join("Tome 02"))
        .status()
        .unwrap();
    assert!(status.success());

    // Archive déposée directement (le dossier source est le fichier lui-même).
    let vols = engine::scan_roots(std::slice::from_ref(&cbr));
    assert_eq!(vols.len(), 1);
    let vol = &vols[0];
    assert_eq!(
        (vol.name.as_str(), vol.pages.len(), vol.parts),
        ("Tome 02", 3, 2)
    );

    let out = dir.join("out");
    let report = engine::convert_volume(
        vol,
        Format::Cbz,
        &ConvertOptions::default(),
        &out,
        &Control::default(),
        &|_| {},
    );
    assert_eq!(report.outcome, Outcome::Written, "{:?}", report.issues);
    let entries = cbz_entries(&out.join("Tome 02.cbz"));
    assert_eq!(entries.len(), 3);
    assert!(near(entries[0].1, 30) && near(entries[1].1, 90) && near(entries[2].1, 150));
    assert!(
        engine::cover(vol, 240, 340).is_some(),
        "miniature depuis le RAR"
    );
    let _ = fs::remove_dir_all(&dir);
}
