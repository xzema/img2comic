//! Mise à jour de bout en bout contre un petit serveur HTTP local :
//! lecture du flux, téléchargement, contrôle SHA-256, remplacement de l'exécutable.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;

use img2comic::update;
use sha2::{Digest, Sha256};

/// Sert des réponses fixes (chemin → corps) jusqu'à la fin du test.
fn serve(routes: Vec<(String, Vec<u8>)>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let routes = Arc::new(routes);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let routes = routes.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                }
                let mut stream = stream;
                match routes.iter().find(|(p, _)| *p == path) {
                    Some((_, body)) => {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(body);
                    }
                    None => {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            });
        }
    });
    port
}

fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn feed(port: u16, size: usize) -> Vec<u8> {
    format!(
        r#"{{"tag_name":"v9.9.9","body":"Nouvelle version","html_url":"https://example.org",
            "assets":[
              {{"name":"reliure.exe","browser_download_url":"http://127.0.0.1:{port}/reliure.exe","size":{size}}},
              {{"name":"reliure.exe.sha256","browser_download_url":"http://127.0.0.1:{port}/reliure.exe.sha256","size":64}}
            ]}}"#
    )
    .into_bytes()
}

#[test]
fn check_download_and_replace() {
    let exe: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    // Le port n'est connu qu'après l'ouverture : on sert le flux depuis un second serveur.
    let files = serve(vec![
        ("/reliure.exe".into(), exe.clone()),
        (
            "/reliure.exe.sha256".into(),
            format!("{}  reliure.exe\n", hex(&exe)).into_bytes(),
        ),
    ]);
    let feed_port = serve(vec![("/feed".into(), feed(files, exe.len()))]);

    let release = update::check(&format!("http://127.0.0.1:{feed_port}/feed")).unwrap();
    assert_eq!(release.version, "9.9.9");
    assert!(release.is_newer());
    assert!(release.checksum_url.is_some());

    let dir = std::env::temp_dir().join(format!("reliure-update-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("reliure.exe");
    std::fs::write(&target, b"ancienne version").unwrap();
    let new = update::new_path(&target);

    let seen = std::sync::atomic::AtomicU64::new(0);
    update::download(&release, &new, &|read, _| {
        seen.store(read, std::sync::atomic::Ordering::Relaxed)
    })
    .unwrap();
    assert_eq!(
        seen.load(std::sync::atomic::Ordering::Relaxed),
        exe.len() as u64
    );

    update::replace_exe(&new, &target).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), exe);
    assert!(update::old_path(&target).exists());
    update::cleanup(&target);
    assert!(!update::old_path(&target).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tampered_download_is_rejected() {
    let exe: Vec<u8> = vec![7u8; 50_000];
    let files = serve(vec![
        ("/reliure.exe".into(), exe.clone()),
        (
            "/reliure.exe.sha256".into(),
            hex(b"autre contenu").into_bytes(),
        ),
    ]);
    let feed_port = serve(vec![("/feed".into(), feed(files, exe.len()))]);
    let release = update::check(&format!("http://127.0.0.1:{feed_port}/feed")).unwrap();

    let dest =
        std::env::temp_dir().join(format!("reliure-tampered-{}.exe.new", std::process::id()));
    let err = update::download(&release, &dest, &|_, _| {}).unwrap_err();
    assert!(format!("{err:#}").contains("SHA-256"), "{err:#}");
    assert!(!dest.exists(), "le fichier rejeté doit être effacé");
}
