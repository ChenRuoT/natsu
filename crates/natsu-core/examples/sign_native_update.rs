//! Release signing for the native update feed.
//!
//! `sign_native_update FILE...` writes `FILE.sig` next to every file, using
//! `NATSU_UPDATER_PRIVATE_KEY`, `NATSU_UPDATER_PRIVATE_KEY_PASSWORD` (optional)
//! and `NATSU_UPDATER_PUBKEY`.
//! `sign_native_update --generate DIRECTORY` creates a key pair, encrypted with
//! `NATSU_UPDATER_PRIVATE_KEY_PASSWORD`, and refuses to replace existing files.
#[path = "../src/app_update/signing.rs"]
mod signing;

use std::{env, fs, io::Write, path::Path};

fn create(path: &Path, text: &str) -> Result<(), String> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(|e| format!("Cannot create {}: {e}", path.display()))
}

fn run() -> Result<(), String> {
    let password = env::var("NATSU_UPDATER_PRIVATE_KEY_PASSWORD").unwrap_or_default();
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    if arguments.first().is_some_and(|value| value == "--generate") {
        let directory = arguments.get(1).ok_or("Expected a directory")?;
        let directory = Path::new(directory);
        let (private, public) = signing::generate(&password)?;
        create(&directory.join("natsu-updater.key"), &private)?;
        return create(&directory.join("natsu-updater.key.pub"), &public);
    }
    if arguments.is_empty() {
        return Err("Expected files to sign".into());
    }
    let key = |name: &str| env::var(name).map_err(|_| format!("Missing {name}"));
    let private = key("NATSU_UPDATER_PRIVATE_KEY")?;
    let public = key("NATSU_UPDATER_PUBKEY")?;
    for path in arguments.iter().map(Path::new) {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("Expected a file name")?;
        let file = fs::File::open(path).map_err(|e| format!("Cannot read {name}: {e}"))?;
        let signature = signing::sign(file, name, &private, &password, &public)?;
        fs::write(path.with_file_name(format!("{name}.sig")), signature)
            .map_err(|e| format!("Cannot write {name}.sig: {e}"))?;
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
