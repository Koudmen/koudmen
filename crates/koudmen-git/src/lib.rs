//! Git pour Koudmen (`docs/ARCHITECTURE.md`, `koudmen-git`) : worktrees, branches, diff.
//!
//! ponytail: le CLI `git` en sous-processus ; `gix` quand il faudra s'en passer (pas de `git`
//! installé) ou aller plus vite.

pub mod diff;
pub mod init;
pub mod sync;
pub mod tree;
pub mod worktree;

use std::io;
use std::path::Path;
use std::process::Command;

/// Lance `git -C <dir> <args>` ; renvoie la sortie standard, ou l'erreur de Git.
pub fn git(dir: &Path, args: &[&str]) -> io::Result<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
    } else {
        Err(io::Error::other(format!(
            "git {} : {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}
