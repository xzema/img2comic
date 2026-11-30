//! Génère l'icône de `reliure.exe` à partir de la marque et l'intègre à l'exécutable (Windows).

#[path = "src/mark.rs"]
#[allow(dead_code)]
mod mark;

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/mark.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = out.join("reliure.ico");
    std::fs::write(
        &ico,
        mark::ico(&[16, 20, 24, 32, 40, 48, 64, 256], &mark::Style::APP_DARK),
    )
    .unwrap();

    let rc = out.join("reliure.rc");
    let ico_path = ico.to_string_lossy().replace('\\', "\\\\");
    std::fs::write(&rc, format!("1 ICON \"{ico_path}\"\n")).unwrap();

    // Si rc.exe est introuvable, l'exécutable est simplement construit sans icône.
    if let Err(e) =
        embed_resource::compile_for(&rc, ["reliure"], embed_resource::NONE).manifest_optional()
    {
        println!("cargo:warning=icône non intégrée : {e}");
    }
}
