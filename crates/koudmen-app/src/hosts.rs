//! Machines distantes connues (destinations SSH) et machine choisie, gardées dans le dossier de
//! données de l'interface : `hosts` (une destination par ligne) et `host` (la machine courante).

use std::path::PathBuf;

fn file(name: &str) -> Option<PathBuf> {
    koudmen_proto::data_dir().map(|d| d.join(name))
}

pub fn list() -> Vec<String> {
    file("hosts")
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| parse(&t))
        .unwrap_or_default()
}

fn parse(text: &str) -> Vec<String> {
    let mut hosts: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| valid(l))
        .map(str::to_owned)
        .collect();
    hosts.dedup();
    hosts
}

/// Destination SSH acceptable : `hôte`, `moi@hôte` ou un alias de `~/.ssh/config`, sans espace
/// ni option (elle est passée telle quelle à `ssh`).
pub fn valid(dest: &str) -> bool {
    !dest.is_empty()
        && !dest.starts_with('-')
        && dest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "@._-:[]".contains(c))
}

pub fn add(dest: &str) -> std::io::Result<()> {
    let mut hosts = list();
    if !hosts.iter().any(|h| h == dest) {
        hosts.push(dest.to_owned());
    }
    write("hosts", &(hosts.join("\n") + "\n"))
}

/// Machine choisie au dernier lancement ; `None` : celle-ci.
pub fn current() -> Option<String> {
    file("host")
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| t.trim().to_owned())
        .filter(|d| valid(d))
}

pub fn set_current(dest: Option<&str>) -> std::io::Result<()> {
    write("host", dest.unwrap_or(""))
}

fn write(name: &str, text: &str) -> std::io::Result<()> {
    let path = file(name).ok_or_else(|| std::io::Error::other("dossier de données introuvable"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations() {
        assert!(valid("moi@serveur.local"));
        assert!(valid("build-01"));
        assert!(!valid("-oProxyCommand=x"));
        assert!(!valid("moi@serveur; rm -rf /"));
        assert!(!valid(""));
        assert_eq!(parse("a\n\n  b \n-x\nb\n"), ["a", "b"]);
    }
}
