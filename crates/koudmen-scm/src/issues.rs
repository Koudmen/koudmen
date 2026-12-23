//! Issue « tableau de bord », commentaires et releases, par le CLI `gh`. `{owner}/{repo}` est
//! remplacé par `gh` d'après le dépôt du dossier courant. `account` : compte qui écrit, sinon le
//! compte actif de `gh`.

use std::ffi::OsStr;
use std::io;
use std::path::Path;

use serde::Deserialize;

use crate::{gh, gh_as, number_from_url};

/// Compte connecté à `gh`.
pub fn login(dir: &Path, path: &OsStr) -> io::Result<String> {
    gh(dir, path, &["api", "user", "--jq", ".login"])
}

/// Crée l'issue et l'épingle (l'épinglage peut échouer : trois issues épinglées au plus).
pub fn create(
    dir: &Path,
    path: &OsStr,
    account: Option<&str>,
    title: &str,
    body: &str,
) -> io::Result<(u64, String)> {
    let out = gh_as(
        dir,
        path,
        account,
        &["issue", "create", "--title", title, "--body", body],
    )?;
    let url = out.lines().last().unwrap_or_default().to_owned();
    let number = number_from_url(&url)
        .ok_or_else(|| io::Error::other(format!("URL d'issue inattendue : {url}")))?;
    let _ = gh_as(dir, path, account, &["issue", "pin", &number.to_string()]);
    Ok((number, url))
}

pub fn edit(
    dir: &Path,
    path: &OsStr,
    account: Option<&str>,
    number: u64,
    body: &str,
) -> io::Result<()> {
    gh_as(
        dir,
        path,
        account,
        &["issue", "edit", &number.to_string(), "--body", body],
    )
    .map(drop)
}

pub fn comment(
    dir: &Path,
    path: &OsStr,
    account: Option<&str>,
    number: u64,
    body: &str,
) -> io::Result<()> {
    gh_as(
        dir,
        path,
        account,
        &["issue", "comment", &number.to_string(), "--body", body],
    )
    .map(drop)
}

/// Accuse réception d'un commentaire par un pouce levé.
pub fn thumbs_up(dir: &Path, path: &OsStr, account: Option<&str>, comment: u64) -> io::Result<()> {
    let url = format!("repos/{{owner}}/{{repo}}/issues/comments/{comment}/reactions");
    gh_as(
        dir,
        path,
        account,
        &["api", &url, "-f", "content=+1", "--silent"],
    )
    .map(drop)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Comment {
    pub id: u64,
    #[serde(default)]
    pub body: String,
    pub user: User,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct User {
    pub login: String,
}

impl Comment {
    /// Modifié après coup : une autre personne du dépôt a pu en changer le texte.
    pub fn edited(&self) -> bool {
        self.created_at != self.updated_at
    }
}

/// Commentaires écrits ou modifiés depuis `since` (ISO 8601 ; vide : tous), du plus ancien au
/// plus récent. Cent au plus par relevé, la suite vient au relevé suivant.
pub fn comments(dir: &Path, path: &OsStr, number: u64, since: &str) -> io::Result<Vec<Comment>> {
    let mut url = format!("repos/{{owner}}/{{repo}}/issues/{number}/comments?per_page=100");
    if !since.is_empty() {
        url += &format!("&since={since}");
    }
    let json = gh(dir, path, &["api", &url])?;
    serde_json::from_str(&json).map_err(io::Error::other)
}

/// Commit de merge d'une PR.
pub fn merge_commit(dir: &Path, path: &OsStr, number: u64) -> io::Result<String> {
    let oid = gh(
        dir,
        path,
        &[
            "pr",
            "view",
            &number.to_string(),
            "--json",
            "mergeCommit",
            "--jq",
            ".mergeCommit.oid",
        ],
    )?;
    if oid.is_empty() || oid == "null" {
        return Err(io::Error::other(format!("PR #{number} pas mergée")));
    }
    Ok(oid)
}

/// Crée le tag et la release sur un commit ; renvoie son adresse. Une release qui existe déjà
/// est gardée telle quelle.
pub fn release(
    dir: &Path,
    path: &OsStr,
    tag: &str,
    commit: &str,
    notes: Option<&str>,
) -> io::Result<String> {
    if let Ok(url) = gh(
        dir,
        path,
        &["release", "view", tag, "--json", "url", "--jq", ".url"],
    ) {
        return Ok(url);
    }
    let mut args = vec!["release", "create", tag, "--target", commit, "--title", tag];
    match notes {
        Some(n) => args.extend(["--notes", n]),
        None => args.push("--generate-notes"),
    }
    let out = gh(dir, path, &args)?;
    Ok(out.lines().last().unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_are_read() {
        let json = r#"[{"id":5,"body":"/pause","user":{"login":"moi","id":1},
            "created_at":"2026-12-22T10:00:00Z","updated_at":"2026-12-22T10:05:00Z"}]"#;
        let c: Vec<Comment> = serde_json::from_str(json).expect("json");
        assert!(c[0].edited());
        assert_eq!((c[0].id, c[0].user.login.as_str()), (5, "moi"));
    }
}
