//! Capture PNG d'une adresse locale, par un navigateur sans fenêtre.
//!
//! Le daemon s'en sert là où il tourne. Sous Windows, il tourne dans WSL2, où il n'y a en général
//! pas de navigateur : l'interface capture elle-même avec Edge ou Chrome, WSL2 relayant
//! `localhost`.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(30);

/// Edge (livré avec Windows 10 et 11) ou Chrome, à leurs emplacements d'installation.
pub fn windows_browser() -> Option<PathBuf> {
    let programs = [
        r"Microsoft\Edge\Application\msedge.exe",
        r"Google\Chrome\Application\chrome.exe",
    ];
    let roots: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
        .iter()
        .filter_map(|v| std::env::var_os(v).map(PathBuf::from))
        .collect();
    programs
        .iter()
        .flat_map(|p| roots.iter().map(move |r| r.join(p)))
        .find(|p| p.is_file())
}

/// Capture `url` avec `browser` ; renvoie le PNG. L'appelant a vérifié que l'adresse est locale.
///
/// Le navigateur reçoit un profil neuf et jetable : ni les cookies ni les sessions ouvertes de
/// l'utilisateur, et pas de renvoi vers sa fenêtre déjà ouverte.
pub fn capture(browser: &Path, url: &str) -> io::Result<Vec<u8>> {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "koudmen-capture-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir)?;
    let shot = run(browser, url, &dir);
    // Sous Windows, le navigateur peut tenir son profil un instant après sa fin.
    for _ in 0..20 {
        if std::fs::remove_dir_all(&dir).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    shot
}

fn run(browser: &Path, url: &str, dir: &Path) -> io::Result<Vec<u8>> {
    let png = dir.join("capture.png");
    let mut user_dir = std::ffi::OsString::from("--user-data-dir=");
    user_dir.push(dir.join("profil"));
    let mut screenshot = std::ffi::OsString::from("--screenshot=");
    screenshot.push(&png);
    let mut child = Command::new(browser)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--hide-scrollbars",
            "--no-first-run",
            "--window-size=1280,800",
        ])
        .arg(user_dir)
        .arg(screenshot)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + TIMEOUT;
    while child.try_wait()?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("capture trop longue"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::read(&png).map_err(|_| {
        io::Error::other("rien à capturer : le serveur de cette adresse répond-il encore ?")
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn fake_browser(name: &str, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("koudmen-{name}-{}", std::process::id()));
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).expect("script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("droits");
        path
    }

    #[test]
    fn image_read_then_files_removed() {
        // Écrit l'adresse reçue (dernier argument) dans le fichier demandé, et le chemin du
        // dossier de travail à côté de lui-même.
        let b = fake_browser(
            "navigateur",
            r#"for a; do case "$a" in --screenshot=*) f="${a#--screenshot=}";; esac; done
printf %s "$a" > "$f"; dirname "$f" > "$0.dossier""#,
        );
        let png = capture(&b, "http://localhost:1/").expect("capture");
        assert_eq!(png, b"http://localhost:1/");
        let mut note = b.clone().into_os_string();
        note.push(".dossier");
        let dir = std::fs::read_to_string(&note).expect("dossier");
        assert!(!Path::new(dir.trim()).exists());
        let _ = std::fs::remove_file(b);
        let _ = std::fs::remove_file(note);

        // Même test que ci-dessus : deux scripts écrits et lancés en parallèle donneraient ETXTBSY.
        let b = fake_browser("sans-image", "exit 0");
        assert!(capture(&b, "http://localhost:1/").is_err());
        let _ = std::fs::remove_file(b);
    }
}
