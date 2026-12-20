//! Mise à jour de l'application : télécharge l'installeur de la dernière release (empreinte
//! vérifiée par `koudmen-update`) et le met en place selon la plateforme.

use std::io;
use std::path::PathBuf;
use std::process::Command;

use koudmen_update::Release;

/// Ce qu'il reste à faire une fois le fichier en place.
// Valeur unique, construite une fois : la taille de `Command` (grosse sous Windows) n'importe pas.
#[allow(clippy::large_enum_variant)]
pub enum Next {
    /// Lancer ce programme (nouvelle version, ou installeur), puis quitter.
    Launch(Command),
    /// Pas de mise à jour en place possible ici : ouvrir la page de la release.
    OpenPage,
}

fn work_dir() -> PathBuf {
    std::env::temp_dir().join(format!("koudmen-update-{}", std::process::id()))
}

fn ok(status: io::Result<std::process::ExitStatus>, what: &str) -> io::Result<()> {
    if status?.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{what} a échoué")))
    }
}

/// Télécharge et met en place la version `release`.
pub fn install(release: &Release) -> io::Result<Next> {
    let Some((name, _)) = koudmen_update::app_asset(release) else {
        return Ok(Next::OpenPage);
    };
    let exe = std::env::current_exe()?;
    if cfg!(target_os = "macos") {
        // …/Koudmen.app/Contents/MacOS/koudmen : on remplace le paquet entier.
        let Some(app) = exe
            .ancestors()
            .nth(3)
            .filter(|a| a.extension().is_some_and(|e| e == "app"))
        else {
            return Ok(Next::OpenPage);
        };
        let dir = work_dir();
        let dmg = koudmen_update::download(release, name, &dir)?;
        let mnt = dir.join("mnt");
        ok(
            Command::new("hdiutil")
                .args(["attach", "-nobrowse", "-quiet", "-mountpoint"])
                .arg(&mnt)
                .arg(&dmg)
                .status(),
            "hdiutil attach",
        )?;
        let staged = app.with_extension("app-nouveau");
        let copied = Command::new("ditto")
            .arg(mnt.join("Koudmen.app"))
            .arg(&staged)
            .status();
        let _ = Command::new("hdiutil")
            .args(["detach", "-quiet"])
            .arg(&mnt)
            .status();
        ok(copied, "copie de Koudmen.app")?;
        let old = app.with_extension("app-ancien");
        std::fs::rename(app, &old)?;
        if let Err(e) = std::fs::rename(&staged, app) {
            let _ = std::fs::rename(&old, app);
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&old);
        let _ = std::fs::remove_dir_all(&dir);
        let mut open = Command::new("open");
        open.arg("-n").arg(app);
        return Ok(Next::Launch(open));
    }
    if cfg!(windows) {
        // Le daemon de WSL2 d'abord (il sera à redémarrer), puis l'installeur.
        let _ = Command::new("wsl.exe")
            .args(["-e", "sh", "-lc", "~/.local/bin/koudmend update"])
            .status();
        let setup = koudmen_update::download(release, name, &work_dir())?;
        // Installeur NSIS : sans question (/P), relance Koudmen (/R), garde les raccourcis tels
        // quels (/NS). Sans ces options, l'assistant complet s'ouvre et propose de désinstaller.
        let mut cmd = Command::new(setup);
        cmd.args(["/P", "/R", "/NS"]);
        return Ok(Next::Launch(cmd));
    }
    // Linux : seule l'AppImage se remplace d'elle-même ; un paquet .deb passe par apt.
    match std::env::var_os("APPIMAGE").map(PathBuf::from) {
        Some(current) => {
            let fresh = koudmen_update::download(release, name, &work_dir())?;
            #[cfg(unix)]
            std::fs::set_permissions(&fresh, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
            std::fs::copy(&fresh, current.with_extension("nouveau"))?;
            std::fs::rename(current.with_extension("nouveau"), &current)?;
            Ok(Next::Launch(Command::new(current)))
        }
        None => Ok(Next::OpenPage),
    }
}
