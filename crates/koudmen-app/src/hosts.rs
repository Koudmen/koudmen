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

/// Destination SSH acceptable : `hôte`, `moi@hôte`, `moi@hôte:port` ou un alias de
/// `~/.ssh/config`, sans espace ni option (elle est passée à `ssh`).
pub fn valid(dest: &str) -> bool {
    !dest.is_empty()
        && !dest.starts_with('-')
        && dest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "@._-:[]".contains(c))
}

/// Hôte et port d'une destination : `moi@hôte:2222` → (`moi@hôte`, `Some("2222")`), car `ssh`
/// ne lit pas de port dans la destination. `[::1]:2222` pour une adresse IPv6 avec port ; une
/// adresse IPv6 nue (`::1`) n'a pas de port.
pub fn split(dest: &str) -> (String, Option<String>) {
    let (user, host) = match dest.rsplit_once('@') {
        Some((u, h)) => (format!("{u}@"), h),
        None => (String::new(), dest),
    };
    let (name, port) = match host.strip_prefix('[').and_then(|r| r.split_once(']')) {
        Some((ip, tail)) => (ip, tail.strip_prefix(':')),
        None => match host.split_once(':') {
            Some((h, p)) if !p.contains(':') => (h, Some(p)),
            _ => (host, None),
        },
    };
    match port {
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            (format!("{user}{name}"), Some(p.to_owned()))
        }
        _ => (dest.to_owned(), None),
    }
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
        assert!(valid("moi@serveur:2222"));
    }

    #[test]
    fn port_apart() {
        let s = |d| split(d);
        assert_eq!(s("moi@serveur"), ("moi@serveur".into(), None));
        assert_eq!(
            s("moi@serveur:2222"),
            ("moi@serveur".into(), Some("2222".into()))
        );
        assert_eq!(s("build-01:22"), ("build-01".into(), Some("22".into())));
        assert_eq!(s("moi@[::1]:2222"), ("moi@::1".into(), Some("2222".into())));
        assert_eq!(s("::1"), ("::1".into(), None));
        assert_eq!(s("moi@serveur:"), ("moi@serveur:".into(), None));
        assert_eq!(s("serveur:ssh"), ("serveur:ssh".into(), None));
    }
}
