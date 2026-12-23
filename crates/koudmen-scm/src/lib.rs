//! Boucle PR et CI (`docs/ARCHITECTURE.md`, « Boucle CI et PR ») : ouvrir une PR, relever sa CI,
//! ses revues et ses conflits, décider de l'état de la session et de ce qu'on renvoie au worker.
//!
//! GitHub passe par le CLI `gh`, authentifié par l'utilisateur : Koudmen ne manipule aucun jeton
//! de forge. ponytail: GitHub seulement ; Azure DevOps (`az repos pr`) quand un projet en aura
//! besoin.

pub mod issues;

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Command;

use koudmen_proto::{Checks, MergeMethod, PullRequest, SessionState};

/// Lance `gh <args>` dans `dir`, avec le PATH donné.
pub fn gh(dir: &Path, path: &OsStr, args: &[&str]) -> io::Result<String> {
    gh_as(dir, path, None, args)
}

/// `gh` avec un autre compte que `gh` connaît. Son jeton ne passe que par l'environnement de la
/// commande : ni argument, ni fichier, ni journal. Sans lui, une erreur, jamais ton compte.
pub fn gh_as(dir: &Path, path: &OsStr, account: Option<&str>, args: &[&str]) -> io::Result<String> {
    let mut cmd = Command::new("gh");
    if let Some(account) = account {
        let token = gh(dir, path, &["auth", "token", "--user", account]).unwrap_or_default();
        if token.is_empty() {
            return Err(io::Error::other(format!(
                "gh ne connaît pas le compte « {account} » : ajoute-le par `gh auth login`, puis \
                 reviens au tien par `gh auth switch`"
            )));
        }
        cmd.env("GH_TOKEN", token);
    }
    let out = cmd
        .args(args)
        .current_dir(dir)
        .env("PATH", path)
        .env("GH_PROMPT_DISABLED", "1")
        .output()
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                io::Error::other(
                    "GitHub CLI (gh) introuvable : installe-le (https://cli.github.com) puis lance `gh auth login`.",
                )
            } else {
                e
            }
        })?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(io::Error::other(format!(
            "gh {} : {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// Numéro d'une PR à partir de son URL (`…/pull/414`).
pub fn number_from_url(url: &str) -> Option<u64> {
    url.trim().rsplit('/').next()?.parse().ok()
}

/// Crée la PR de `branch` vers `base` ; renvoie son numéro et son URL.
pub fn open(
    dir: &Path,
    path: &OsStr,
    account: Option<&str>,
    base: &str,
    branch: &str,
    title: &str,
    body: &str,
) -> io::Result<(u64, String)> {
    let url = gh_as(
        dir,
        path,
        account,
        &[
            "pr", "create", "--base", base, "--head", branch, "--title", title, "--body", body,
        ],
    )?;
    let url = url.lines().last().unwrap_or_default().to_owned();
    let number = number_from_url(&url)
        .ok_or_else(|| io::Error::other(format!("URL de PR inattendue : {url}")))?;
    Ok((number, url))
}

const VIEW_FIELDS: &str = "number,url,state,mergeable,mergeStateStatus,reviewDecision,statusCheckRollup,headRefOid,\
     comments,reviews,createdAt";

/// Délai pendant lequel une PR neuve sans vérification attend encore sa CI : GitHub met
/// quelques secondes à quelques minutes à enregistrer les workflows d'une PR qui vient d'être
/// ouverte. Passé ce délai, la PR est « sans CI ».
pub const CI_GRACE_SECS: i64 = 180;

/// Relève l'état de la PR.
pub fn view(dir: &Path, path: &OsStr, number: u64) -> io::Result<PullRequest> {
    let json = gh(
        dir,
        path,
        &["pr", "view", &number.to_string(), "--json", VIEW_FIELDS],
    )?;
    parse(&json).ok_or_else(|| io::Error::other("réponse de gh illisible"))
}

/// Merge la PR, avec la méthode du projet. Les règles du dépôt s'appliquent (jamais `--admin`).
/// Avec `head`, GitHub refuse si un autre commit est arrivé depuis. La branche distante est
/// supprimée au nettoyage de la session : `--delete-branch` échouerait ici, `gh` voulant se
/// placer sur la branche de base, déjà ouverte dans le dossier du projet.
pub fn merge(
    dir: &Path,
    path: &OsStr,
    account: Option<&str>,
    number: u64,
    method: MergeMethod,
    head: Option<&str>,
) -> io::Result<()> {
    let number = number.to_string();
    let method = match method {
        MergeMethod::Squash => "--squash",
        MergeMethod::Merge => "--merge",
        MergeMethod::Rebase => "--rebase",
    };
    let mut args = vec!["pr", "merge", &number, method];
    if let Some(head) = head {
        args.extend(["--match-head-commit", head]);
    }
    gh_as(dir, path, account, &args).map(drop)
}

/// Met la branche de la PR à jour avec sa base (commit de merge, côté GitHub).
pub fn update_branch(
    dir: &Path,
    path: &OsStr,
    account: Option<&str>,
    number: u64,
) -> io::Result<()> {
    gh_as(
        dir,
        path,
        account,
        &["pr", "update-branch", &number.to_string()],
    )
    .map(drop)
}

/// État de la CI, vérifications en échec, et vérifications annulées : celles-ci n'ont rien jugé
/// (aucune machine libre, annulation à la main), l'agent n'a rien à corriger.
fn checks(rollup: &[serde_json::Value]) -> (Checks, Vec<String>, Vec<String>) {
    if rollup.is_empty() {
        return (Checks::None, Vec::new(), Vec::new());
    }
    let mut failed = Vec::new();
    let mut cancelled = Vec::new();
    let mut pending = false;
    for c in rollup {
        let s = |k: &str| c.get(k).and_then(|v| v.as_str()).unwrap_or("");
        let name = if s("name").is_empty() {
            s("context")
        } else {
            s("name")
        };
        // CheckRun : status + conclusion ; StatusContext : state.
        let verdict = if s("__typename") == "StatusContext"
            || !s("state").is_empty() && s("status").is_empty()
        {
            s("state")
        } else if s("status") != "COMPLETED" {
            "PENDING"
        } else {
            s("conclusion")
        };
        match verdict {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => {}
            "PENDING" | "EXPECTED" | "QUEUED" | "IN_PROGRESS" | "" => pending = true,
            "CANCELLED" | "STALE" => cancelled.push(name.to_owned()),
            _ => failed.push(name.to_owned()),
        }
    }
    let state = if !failed.is_empty() {
        Checks::Failing
    } else if pending || !cancelled.is_empty() {
        Checks::Pending
    } else {
        Checks::Passing
    };
    if pending {
        cancelled.clear();
    }
    (state, failed, cancelled)
}

/// Commentaire ou revue écrit par un robot : compte `[bot]`, `-bot`, ou application GitHub
/// sans lien avec le dépôt (`authorAssociation` `NONE`, comme le connecteur de Codex).
fn from_bot(item: &serde_json::Value) -> bool {
    let login = item
        .pointer("/author/login")
        .and_then(|l| l.as_str())
        .unwrap_or("")
        .to_lowercase();
    let association = item
        .get("authorAssociation")
        .and_then(|a| a.as_str())
        .unwrap_or("");
    login.ends_with("[bot]")
        || login.ends_with("-bot")
        || login.ends_with("-connector")
        || association == "NONE"
}

/// Lit la sortie JSON de `gh pr view`.
pub fn parse(json: &str) -> Option<PullRequest> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    parse_at(json, now)
}

/// Secondes depuis l'époque Unix d'un horodatage RFC 3339 en UTC (`2026-12-20T14:37:05Z`).
fn unix_seconds(ts: &str) -> Option<i64> {
    let ts = ts.strip_suffix('Z')?;
    let (date, time) = ts.split_once('T')?;
    let mut d = date.splitn(3, '-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time
        .splitn(3, ':')
        .map(|x| x.split('.').next()?.parse::<i64>().ok());
    let (h, min, sec) = (t.next()??, t.next()??, t.next()??);
    // Jours depuis le 1970-01-01 (algorithme « days from civil »).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + min * 60 + sec)
}

/// [`parse`] à l'instant `now` (secondes Unix) : une PR ouverte depuis moins de
/// [`CI_GRACE_SECS`] sans aucune vérification a sa CI « en cours », pas absente.
pub fn parse_at(json: &str, now: i64) -> Option<PullRequest> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
    let list = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default()
    };
    let (mut checks, failed, cancelled) = checks(&list("statusCheckRollup"));
    let young = unix_seconds(&s("createdAt")).is_some_and(|t| now - t < CI_GRACE_SECS);
    if checks == Checks::None && young && s("state") == "OPEN" {
        checks = Checks::Pending;
    }
    // Les revues sans texte (simple approbation) ne sont pas des commentaires à traiter, ni les
    // messages de robots (résumé automatique de Codex, rapports de CI…).
    let reviews = list("reviews")
        .iter()
        .filter(|r| {
            r.get("body")
                .and_then(|b| b.as_str())
                .is_some_and(|b| !b.trim().is_empty())
        })
        .filter(|r| !from_bot(r))
        .count();
    let comments = list("comments").iter().filter(|c| !from_bot(c)).count();
    Some(PullRequest {
        number: v.get("number")?.as_u64()?,
        url: s("url"),
        merged: s("state") == "MERGED",
        closed: s("state") == "CLOSED",
        checks,
        failed,
        cancelled,
        approved: s("reviewDecision") == "APPROVED",
        changes_requested: s("reviewDecision") == "CHANGES_REQUESTED",
        comments: (comments + reviews) as u32,
        conflicts: s("mergeable") == "CONFLICTING",
        review_required: s("reviewDecision") == "REVIEW_REQUIRED",
        behind: s("mergeStateStatus") == "BEHIND",
        head: s("headRefOid"),
    })
}

/// Ce que la boucle fait d'un relevé de PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub state: SessionState,
    pub attention: String,
    /// Consigne à taper dans le terminal du worker (une seule fois par problème).
    pub message: Option<String>,
}

/// Décide de l'état de la session à partir du relevé `pr` et du dernier relevé traité `last`.
pub fn decide(pr: &PullRequest, last: Option<&PullRequest>, base: &str) -> Decision {
    let n = pr.number;
    let d = |state, attention: String, message: Option<String>| Decision {
        state,
        attention,
        message,
    };
    if pr.merged {
        return d(SessionState::Done, format!("PR #{n} mergée"), None);
    }
    if pr.closed {
        return d(
            SessionState::Stopped,
            format!("PR #{n} fermée sans merge"),
            None,
        );
    }
    let failing = pr.checks == Checks::Failing;
    let new_failure =
        failing && last.is_none_or(|l| l.checks != Checks::Failing || l.head != pr.head);
    let new_conflict = pr.conflicts && !last.is_some_and(|l| l.conflicts);
    let new_comments = pr.comments > last.map_or(0, |l| l.comments)
        || (pr.changes_requested && !last.is_some_and(|l| l.changes_requested));
    let failed = pr.failed.join(", ");
    if new_failure {
        return d(
            SessionState::NeedsFix,
            format!("CI en échec : {failed}"),
            Some(format!(
                "La CI de la PR #{n} a échoué ({failed}). Lis les logs avec `gh pr checks {n}` puis \
                 `gh run view --log-failed`, corrige et commite, sans pousser : Koudmen \
                 pousse à la fin de ton tour."
            )),
        );
    }
    if new_conflict {
        return d(
            SessionState::NeedsFix,
            format!("Conflit avec {base}"),
            Some(format!(
                "La PR #{n} est en conflit avec {base}. Fais `git fetch origin` puis \
                 `git merge origin/{base}` (pas de rebase), résous les conflits et commite, sans \
                 pousser : Koudmen pousse à la fin de ton tour."
            )),
        );
    }
    if new_comments {
        return d(
            SessionState::NeedsFix,
            "Nouveaux commentaires de revue".into(),
            Some(format!(
                "Il y a de nouveaux commentaires de revue sur la PR #{n}. Lis-les avec \
                 `gh pr view {n} --comments`, traite-les et commite, sans pousser : \
                 Koudmen pousse à la fin de ton tour."
            )),
        );
    }
    if failing {
        return d(
            SessionState::NeedsFix,
            format!("CI en échec : {failed}"),
            None,
        );
    }
    if pr.conflicts {
        return d(SessionState::NeedsFix, format!("Conflit avec {base}"), None);
    }
    if !pr.cancelled.is_empty() {
        return d(
            SessionState::WaitingForUser,
            format!(
                "PR #{n} · vérification annulée ({}) : relance-la sur GitHub",
                pr.cancelled.join(", ")
            ),
            None,
        );
    }
    if pr.checks == Checks::Pending {
        return d(SessionState::PrOpen, format!("PR #{n} · CI en cours"), None);
    }
    if pr.changes_requested {
        return d(
            SessionState::NeedsFix,
            "Changements demandés en revue".into(),
            None,
        );
    }
    let ci = if pr.checks == Checks::Passing {
        "CI verte"
    } else {
        "pas de CI"
    };
    if pr.review_required {
        // « PR # » en tête : relevé de la PR, réévalué chaque minute (voir `is_pr_notice`).
        return d(
            SessionState::WaitingForUser,
            format!("PR #{n} · {ci}, approbation requise par le dépôt"),
            None,
        );
    }
    let review = if pr.approved { ", approuvée" } else { "" };
    d(
        SessionState::ReadyToMerge,
        format!("PR #{n} · {ci}{review}"),
        None,
    )
}

/// L'annonce vient du relevé de la PR : l'agent n'attend rien, la PR décide de la suite.
pub fn is_pr_notice(attention: &str) -> bool {
    attention.starts_with("PR #")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_comments_are_ignored() {
        let json = r#"{"number":8,"url":"u","state":"OPEN","statusCheckRollup":[],
          "comments":[
            {"body":"Résumé","author":{"login":"chatgpt-codex-connector"},"authorAssociation":"NONE"},
            {"body":"ok","author":{"login":"github-actions[bot]"}},
            {"body":"À revoir","author":{"login":"jessie"},"authorAssociation":"OWNER"}],
          "reviews":[{"body":"Suggestions","author":{"login":"codex"},"authorAssociation":"NONE"}]}"#;
        assert_eq!(parse_at(json, 0).map(|p| p.comments), Some(1));
    }

    #[test]
    fn required_approval_and_late_branch() {
        let json = r#"{"number":7,"url":"u","state":"OPEN","mergeStateStatus":"BEHIND",
          "reviewDecision":"REVIEW_REQUIRED","statusCheckRollup":[
            {"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"SUCCESS"}]}"#;
        let p = parse_at(json, 0).expect("json");
        assert!(p.behind && p.review_required);
        let d = decide(&p, None, "main");
        assert_eq!(d.state, SessionState::WaitingForUser);
        assert!(is_pr_notice(&d.attention), "{}", d.attention);
    }

    #[test]
    fn young_pr_waits_for_its_ci() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_seconds("2026-12-20T14:37:05Z"), Some(1_797_777_425));
        let json = r#"{"number":7,"url":"u","state":"OPEN","statusCheckRollup":[],
            "createdAt":"2026-12-20T14:37:05Z"}"#;
        let t = 1_797_777_425;
        assert_eq!(
            parse_at(json, t + 10).map(|p| p.checks),
            Some(Checks::Pending)
        );
        assert_eq!(
            parse_at(json, t + CI_GRACE_SECS).map(|p| p.checks),
            Some(Checks::None)
        );
    }

    fn pr(checks: Checks) -> PullRequest {
        PullRequest {
            number: 7,
            url: "u".into(),
            checks,
            failed: if checks == Checks::Failing {
                vec!["tests".into()]
            } else {
                vec![]
            },
            head: "h1".into(),
            ..Default::default()
        }
    }

    #[test]
    fn parses_gh_json() {
        let json = r#"{"number":7,"url":"https://github.com/o/r/pull/7","state":"OPEN","mergeable":"CONFLICTING",
          "reviewDecision":"CHANGES_REQUESTED","headRefOid":"abc",
          "comments":[{"body":"a"}],"reviews":[{"body":""},{"body":"À revoir"}],
          "statusCheckRollup":[
            {"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"SUCCESS"},
            {"__typename":"CheckRun","name":"tests","status":"COMPLETED","conclusion":"FAILURE"},
            {"__typename":"CheckRun","name":"build","status":"IN_PROGRESS","conclusion":""},
            {"__typename":"StatusContext","context":"ci/legacy","state":"PENDING"}]}"#;
        let p = parse(json).expect("json");
        assert_eq!(
            (p.number, p.checks, p.failed.clone()),
            (7, Checks::Failing, vec!["tests".to_owned()])
        );
        assert_eq!(
            (p.conflicts, p.changes_requested, p.comments),
            (true, true, 2)
        );
        assert!(!p.merged && !p.closed);
        let pending = r#"{"number":1,"state":"OPEN","statusCheckRollup":[{"__typename":"StatusContext","context":"x","state":"PENDING"}]}"#;
        assert_eq!(parse(pending).expect("json").checks, Checks::Pending);
        let merged = r#"{"number":1,"state":"MERGED","statusCheckRollup":[]}"#;
        let m = parse(merged).expect("json");
        assert_eq!((m.merged, m.checks), (true, Checks::None));
        assert_eq!(
            number_from_url("https://github.com/o/r/pull/414\n"),
            Some(414)
        );
    }

    #[test]
    fn a_cancelled_check_is_not_the_agents_fault() {
        let read = |other: &str| {
            parse(&format!(
                r#"{{"number":7,"state":"OPEN","statusCheckRollup":[
                {{"__typename":"CheckRun","name":"macos","status":"COMPLETED","conclusion":"CANCELLED"}},
                {{"__typename":"CheckRun","name":"linux",{other}}}]}}"#
            ))
            .expect("json")
        };
        let p = read(r#""status":"COMPLETED","conclusion":"SUCCESS""#);
        assert_eq!(p.checks, Checks::Pending, "jamais « verte »");
        let d = decide(&p, None, "main");
        assert_eq!((d.state, d.message), (SessionState::WaitingForUser, None));
        assert!(is_pr_notice(&d.attention) && d.attention.contains("macos"));
        // Tant que le reste tourne, on attend ; un vrai échec l'emporte.
        let p = read(r#""status":"IN_PROGRESS","conclusion":"""#);
        assert_eq!(decide(&p, None, "main").state, SessionState::PrOpen);
        let p = read(r#""status":"COMPLETED","conclusion":"FAILURE""#);
        assert_eq!(decide(&p, None, "main").state, SessionState::NeedsFix);
    }

    #[test]
    fn ci_failure_is_reported_once_per_push() {
        let red = pr(Checks::Failing);
        let first = decide(&red, Some(&pr(Checks::Pending)), "main");
        assert_eq!(first.state, SessionState::NeedsFix);
        assert!(
            first
                .message
                .as_deref()
                .unwrap_or("")
                .contains("gh run view --log-failed")
        );
        // Même échec, même commit : pas de nouveau message.
        assert_eq!(decide(&red, Some(&red), "main").message, None);
        // Nouveau commit encore rouge : nouveau message.
        let red2 = PullRequest {
            head: "h2".into(),
            ..red.clone()
        };
        assert!(decide(&red2, Some(&red), "main").message.is_some());
    }

    #[test]
    fn states_from_ci_and_review() {
        let pending = decide(&pr(Checks::Pending), None, "main");
        assert_eq!(
            (pending.state, pending.message),
            (SessionState::PrOpen, None)
        );
        let green = decide(&pr(Checks::Passing), Some(&pr(Checks::Pending)), "main");
        assert_eq!(green.state, SessionState::ReadyToMerge);
        assert_eq!(
            decide(&pr(Checks::None), None, "main").state,
            SessionState::ReadyToMerge
        );

        let conflict = PullRequest {
            conflicts: true,
            ..pr(Checks::Passing)
        };
        let c = decide(&conflict, Some(&pr(Checks::Passing)), "dev");
        assert_eq!(c.state, SessionState::NeedsFix);
        assert!(c.message.as_deref().unwrap_or("").contains("origin/dev"));
        assert_eq!(decide(&conflict, Some(&conflict), "dev").message, None);

        let commented = PullRequest {
            comments: 3,
            ..pr(Checks::Passing)
        };
        let r = decide(
            &commented,
            Some(&PullRequest {
                comments: 1,
                ..pr(Checks::Passing)
            }),
            "main",
        );
        assert!(
            r.message
                .as_deref()
                .unwrap_or("")
                .contains("gh pr view 7 --comments")
        );

        let merged = PullRequest {
            merged: true,
            ..pr(Checks::Passing)
        };
        assert_eq!(decide(&merged, None, "main").state, SessionState::Done);
        let closed = PullRequest {
            closed: true,
            ..pr(Checks::Passing)
        };
        assert_eq!(decide(&closed, None, "main").state, SessionState::Stopped);
    }
}
