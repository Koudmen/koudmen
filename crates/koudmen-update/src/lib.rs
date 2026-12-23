//! Mise à jour depuis les releases GitHub de Koudmen.
//!
//! Le téléchargement passe par `curl` (présent sur macOS, Windows 10+ et WSL2) : pas de pile TLS
//! embarquée. Chaque fichier est vérifié contre `SHA256SUMS.txt` de la même release. Les
//! installeurs ne sont pas signés : l'empreinte protège d'un fichier abîmé, pas d'une release
//! compromise.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

pub const REPO: &str = "Koudmen/koudmen";

/// Une release publiée (pas les préversions : `releases/latest` les exclut).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: semver::Version,
    pub url: String,
    /// Nom et adresse de téléchargement de chaque fichier.
    pub assets: Vec<(String, String)>,
}

fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

fn curl(args: &[&str]) -> io::Result<Vec<u8>> {
    let out = Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--max-time", "600"])
        .args(args)
        .output()
        .map_err(|e| other(format!("curl introuvable : {e}")))?;
    if !out.status.success() {
        return Err(other(String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

/// Lit la réponse de `GET /repos/{repo}/releases/latest`.
pub fn parse_release(json: &str) -> io::Result<Release> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(other)?;
    let tag = v["tag_name"]
        .as_str()
        .ok_or_else(|| other("release sans tag"))?;
    let version = semver::Version::parse(tag.trim_start_matches('v')).map_err(other)?;
    let assets = v["assets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    Some((
                        x["name"].as_str()?.to_owned(),
                        x["browser_download_url"].as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Release {
        version,
        url: v["html_url"].as_str().unwrap_or_default().to_owned(),
        assets,
    })
}

/// Dernière release publiée.
pub fn latest() -> io::Result<Release> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body = curl(&["-H", "Accept: application/vnd.github+json", &url])?;
    parse_release(&String::from_utf8_lossy(&body))
}

/// `release` est plus récente que `current` (la version de ce binaire).
pub fn is_newer(release: &Release, current: &str) -> bool {
    semver::Version::parse(current).is_ok_and(|c| release.version > c)
}

/// `version` est antérieure à `current` ; une version illisible ne l'est pas.
pub fn is_older(version: &str, current: &str) -> bool {
    matches!(
        (semver::Version::parse(version), semver::Version::parse(current)),
        (Ok(v), Ok(c)) if v < c
    )
}

/// Fichier de la release pour cette plateforme (installeur de l'interface), s'il y en a un.
pub fn app_asset(release: &Release) -> Option<&(String, String)> {
    let suffix = if cfg!(windows) {
        "_x64-setup.exe"
    } else if cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
        "_aarch64.dmg"
    } else if cfg!(target_os = "macos") {
        "_x64.dmg"
    } else {
        ".AppImage"
    };
    release
        .assets
        .iter()
        .find(|(name, _)| name.ends_with(suffix))
}

/// Archive du daemon Linux (WSL2).
pub const DAEMON_ASSET: &str = "koudmend-x86_64-unknown-linux-gnu.tar.gz";

/// Empreinte attendue de `name` dans un `SHA256SUMS.txt` (sortie de `sha256sum`).
pub fn expected_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (sum, file) = l.split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| sum.to_lowercase())
    })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Télécharge `name` de la release dans `dir`, vérifie son empreinte, renvoie son chemin.
pub fn download(release: &Release, name: &str, dir: &Path) -> io::Result<PathBuf> {
    let url_of = |n: &str| {
        release
            .assets
            .iter()
            .find(|(a, _)| a == n)
            .map(|(_, u)| u.clone())
            .ok_or_else(|| other(format!("{n} absent de la release {}", release.version)))
    };
    let sums = String::from_utf8_lossy(&curl(&[&url_of("SHA256SUMS.txt")?])?).into_owned();
    let expected = expected_sum(&sums, name)
        .ok_or_else(|| other(format!("{name} absent de SHA256SUMS.txt")))?;
    let bytes = curl(&[&url_of(name)?])?;
    let got = sha256_hex(&bytes);
    if got != expected {
        return Err(other(format!(
            "empreinte de {name} incorrecte ({got} au lieu de {expected})"
        )));
    }
    std::fs::create_dir_all(dir)?;
    let path = dir.join(name);
    std::fs::write(&path, bytes)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATEST: &str = r#"{"tag_name":"v1.2.0","html_url":"https://github.com/Koudmen/koudmen/releases/tag/v1.2.0",
        "assets":[{"name":"koudmen_1.2.0_x64-setup.exe","browser_download_url":"https://x/a.exe"},
                  {"name":"Koudmen_1.2.0_aarch64.dmg","browser_download_url":"https://x/a.dmg"},
                  {"name":"Koudmen_1.2.0_x64.dmg","browser_download_url":"https://x/i.dmg"},
                  {"name":"koudmen_1.2.0_x86_64.AppImage","browser_download_url":"https://x/a.AppImage"},
                  {"name":"SHA256SUMS.txt","browser_download_url":"https://x/s.txt"}]}"#;

    #[test]
    fn release_and_versions() {
        let r = parse_release(LATEST).expect("release");
        assert_eq!(r.version, semver::Version::new(1, 2, 0));
        assert!(is_newer(&r, "1.1.0"));
        assert!(is_newer(&r, "1.2.0-rc.1"));
        assert!(!is_newer(&r, "1.2.0"));
        assert!(!is_newer(&r, "2.0.0"));
        assert!(app_asset(&r).is_some_and(|(n, _)| n.contains("1.2.0")));
        assert!(parse_release("{}").is_err());
        assert!(is_older("1.9.0", "1.10.0"));
        assert!(!is_older("1.10.0", "1.10.0"));
        assert!(!is_older("1.11.0", "1.10.0"));
        assert!(!is_older("?", "1.10.0"));
    }

    #[test]
    fn checksums() {
        let sums =
            "ab12  koudmen_1.2.0_amd64.deb\nCD34 *koudmend-x86_64-unknown-linux-gnu.tar.gz\n";
        assert_eq!(
            expected_sum(sums, "koudmen_1.2.0_amd64.deb").as_deref(),
            Some("ab12")
        );
        assert_eq!(expected_sum(sums, DAEMON_ASSET).as_deref(), Some("cd34"));
        assert_eq!(expected_sum(sums, "autre"), None);
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
