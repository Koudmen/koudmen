//! Tableau de bord à distance (1.8) : une issue GitHub par projet piloté, tenue à jour, dont les
//! commentaires donnent des ordres. Textes et commandes dans `koudmen_orchestrator::tableau`.
//!
//! Koudmen écrit avec ton compte `gh`, ou avec un compte dédié (`[pilote].compte_tableau`) pour
//! que GitHub te notifie. Ses messages portent une marque, et seuls les commentaires de ton
//! compte, non modifiés, sont suivis.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use koudmen_orchestrator::tableau::{self, Command, MARK, Pr};
use koudmen_proto::{PilotAction, PilotQuestion, Plan};
use koudmen_scm::issues;
use serde::{Deserialize, Serialize};

use super::{Daemon, Result, err};
use crate::pty::{self, lock};

/// Relevé des commentaires.
const POLL: Duration = Duration::from_secs(60);

/// Issue du projet, gardée dans l'état du pilote.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Tableau {
    number: u64,
    pub(super) url: String,
    /// Compte dont les commentaires comptent.
    login: String,
    /// Dernier commentaire lu, et sa date.
    last: u64,
    since: String,
    /// Questions et jalons déjà annoncés, tant qu'ils attendent.
    announced: Vec<String>,
}

/// Relevés en échec de suite avant de te le dire : une coupure réseau passe seule.
const FAILURES: u32 = 3;

/// Message pour toi : le compte dédié te mentionne, ce qui déclenche la notification.
fn addressed(text: &str, to: Option<&str>) -> String {
    match (to, text.strip_prefix(MARK)) {
        (Some(login), Some(rest)) => format!("{MARK}\n@{login}{rest}"),
        _ => text.to_owned(),
    }
}

/// `gh` hors du fil asynchrone.
async fn gh<T: Send + 'static>(
    f: impl FnOnce(&std::ffi::OsStr) -> std::io::Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || f(&pty::agent_path()))
        .await
        .map_err(err)?
        .map_err(err)
}

impl Daemon {
    pub fn watch_tableaux(self: &Arc<Self>) {
        // Réglable pour les tests seulement.
        let every = std::env::var("KOUDMEN_TABLEAU_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .map_or(POLL, Duration::from_secs);
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(d) = weak.upgrade() else { return };
                for p in d.projects() {
                    let wanted = d.base_config(&p.id).is_some_and(|c| c.pilote.tableau);
                    let state = d.pilot_state(&p.id);
                    // Après un `/stop`, l'issue reste lue : `/reprise` doit pouvoir relancer.
                    if !wanted || !(state.on || state.tableau.is_some()) {
                        continue;
                    }
                    let step = d.tableau_step(&p.id, p.path.clone(), &p.name).await;
                    let mut failed = lock(&d.pilots.tableau_failed);
                    match step {
                        Ok(()) => {
                            failed.remove(&p.id);
                        }
                        Err(e) => {
                            tracing::warn!(project = %p.id, "tableau de bord : {e}");
                            let n = failed.get(&p.id).map_or(0, |(n, _)| *n);
                            failed.insert(p.id.clone(), (n + 1, e));
                        }
                    }
                }
            }
        });
    }

    async fn tableau_step(
        self: &Arc<Self>,
        project: &str,
        repo: PathBuf,
        name: &str,
    ) -> Result<()> {
        let Some(plan) = self.plan_of(project) else {
            return Ok(());
        };
        let account = self
            .base_config(project)
            .and_then(|c| c.pilote.compte_tableau)
            .filter(|a| !a.trim().is_empty());
        // Ton compte : celui qui est actif dans `gh`, et jamais le compte dédié.
        let me = |dir: PathBuf, account: Option<String>| {
            gh(move |path| {
                let login = issues::login(&dir, path)?;
                if account.is_some_and(|a| a.eq_ignore_ascii_case(&login)) {
                    return Err(std::io::Error::other(format!(
                        "le compte actif de gh est « {login} », le compte dédié : reviens au tien \
                         par `gh auth switch`"
                    )));
                }
                Ok(login)
            })
        };
        let mut t = match self.pilot_state(project).tableau {
            Some(t) => t,
            None => {
                let (dir, title) = (repo.clone(), format!("Tableau de bord Koudmen : {name}"));
                let body = tableau::body(&plan, &self.fiche_prs(project));
                let login = me(repo.clone(), account.clone()).await?;
                let by = account.clone();
                let t = gh(move |path| {
                    let (number, url) = issues::create(&dir, path, by.as_deref(), &title, &body)?;
                    Ok(Tableau {
                        number,
                        url,
                        login,
                        ..Default::default()
                    })
                })
                .await?;
                tracing::info!(%project, url = %t.url, "tableau de bord créé");
                self.save_tableau(project, &t).await;
                t
            }
        };

        // Issue créée quand le compte dédié était actif : ses commentaires ne sont pas des ordres.
        if account
            .as_ref()
            .is_some_and(|a| a.eq_ignore_ascii_case(&t.login))
        {
            t.login = me(repo.clone(), account.clone()).await?;
            self.save_tableau(project, &t).await;
        }
        let to = account.is_some().then(|| t.login.clone());

        let (dir, number, since) = (repo.clone(), t.number, t.since.clone());
        let comments = gh(move |path| issues::comments(&dir, path, number, &since)).await?;
        for c in comments {
            if c.id <= t.last {
                continue;
            }
            // Noté avant d'agir : un ordre n'est jamais exécuté deux fois, même après un arrêt.
            t.last = c.id;
            t.since = c.created_at.clone();
            self.save_tableau(project, &t).await;
            if c.user.login != t.login {
                continue;
            }
            let Some(command) = tableau::parse(&c.body) else {
                continue;
            };
            let done = if c.edited() {
                Err("Commentaire modifié, donc ignoré : écris-en un nouveau.".to_owned())
            } else {
                self.obey(project, command).await
            };
            let (dir, id, by, to) = (repo.clone(), c.id, account.clone(), to.clone());
            let answered = gh(move |path| match done {
                Ok(()) => issues::thumbs_up(&dir, path, by.as_deref(), id),
                Err(e) => {
                    let text = addressed(&format!("{MARK}\n{e}"), to.as_deref());
                    issues::comment(&dir, path, by.as_deref(), number, &text)
                }
            })
            .await;
            if let Err(e) = answered {
                tracing::warn!(%project, "réponse au commentaire : {e}");
            }
        }

        // L'état a pu changer : celui qu'on publie est celui d'après les ordres.
        let plan = self.plan_of(project).unwrap_or(plan);
        let mut alerts = tableau::alerts(&plan);
        for r in &self.pilot_state(project).releases {
            alerts.push((
                format!("release {}", r.tag),
                format!("{MARK}\nVersion **{}** publiée : {}", r.tag, r.url),
            ));
        }
        let open: Vec<String> = alerts.iter().map(|(k, _)| k.clone()).collect();
        for (key, text) in alerts {
            if t.announced.contains(&key) {
                continue;
            }
            let (dir, by, text) = (
                repo.clone(),
                account.clone(),
                addressed(&text, to.as_deref()),
            );
            gh(move |path| issues::comment(&dir, path, by.as_deref(), number, &text)).await?;
            t.announced.push(key);
            self.save_tableau(project, &t).await;
        }
        t.announced.retain(|k| open.contains(k));
        self.save_tableau(project, &t).await;

        let body = tableau::body(&plan, &self.fiche_prs(project));
        if lock(&self.pilots.shown).get(project) != Some(&body) {
            let (dir, text) = (repo, body.clone());
            gh(move |path| issues::edit(&dir, path, account.as_deref(), number, &text)).await?;
            lock(&self.pilots.shown).insert(project.to_owned(), body);
        }
        Ok(())
    }

    /// Le tableau de bord ne s'écrit plus : à te dire ici, puisqu'il ne peut pas le dire.
    pub(super) fn tableau_problem(&self, project: &str) -> Option<PilotQuestion> {
        let failed = lock(&self.pilots.tableau_failed);
        let (n, why) = failed.get(project)?;
        (*n >= FAILURES).then(|| PilotQuestion {
            fiche: "tableau".into(),
            text: format!("Tableau de bord en panne : {why}"),
            ..Default::default()
        })
    }

    async fn save_tableau(&self, project: &str, t: &Tableau) {
        self.update_pilot(project, |s| s.tableau = Some(t.clone()))
            .await;
    }

    fn fiche_prs(&self, project: &str) -> Vec<Pr> {
        self.fiche_sessions(project)
            .into_iter()
            .filter_map(|s| {
                Some(Pr {
                    fiche: s.fiche?,
                    number: s.pr?.number,
                })
            })
            .collect()
    }

    async fn obey(self: &Arc<Self>, project: &str, command: Command) -> Result<()> {
        let action = match command {
            Command::Pause => PilotAction::Pause,
            Command::Resume => PilotAction::On,
            Command::Stop => PilotAction::Off,
            Command::Validate(id) => PilotAction::Validate { id },
            Command::Correct(text) => PilotAction::Correct { text },
            Command::Answer(fiche, text) => PilotAction::Answer { fiche, text },
            Command::Text(text) => {
                let plan = self.plan_of(project).ok_or("projet inconnu")?;
                let fiche = open_question(&plan, None)?.fiche.clone();
                PilotAction::Answer { fiche, text }
            }
            Command::Unknown(text) => {
                let word = text.split_whitespace().next().unwrap_or_default();
                return Err(format!(
                    "Commande `{word}` inconnue ou incomplète. Voir la liste en tête de l'issue."
                ));
            }
        };
        self.pilot(project, action).await.map(drop)
    }
}

/// Question qui attend une réponse : celle de la fiche nommée, ou la seule.
pub(super) fn open_question<'a>(plan: &'a Plan, fiche: Option<&str>) -> Result<&'a PilotQuestion> {
    let open: Vec<_> = plan
        .pilot
        .questions
        .iter()
        .filter(|q| q.session_id.is_some() || q.decision)
        // Nommée, une PR à valider peut aussi recevoir une remarque.
        .filter(|q| fiche.map_or(!q.can_validate, |f| q.fiche == f))
        .collect();
    match open.as_slice() {
        [q] => Ok(q),
        [] => Err(match fiche {
            Some(f) => format!("La fiche {f} n'attend pas de réponse."),
            None => "Aucune question n'attend de réponse.".into(),
        }),
        many => Err(format!(
            "Plusieurs questions attendent ({}) : réponds par `/repondre <fiche> <texte>`.",
            many.iter()
                .map(|q| q.fiche.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dedicated_account_mentions_you() {
        let text = format!("{MARK}\nJalon à valider");
        assert_eq!(addressed(&text, None), text);
        let sent = addressed(&text, Some("moi"));
        assert_eq!(sent, format!("{MARK}\n@moi\nJalon à valider"));
    }

    #[test]
    fn free_text_needs_a_single_question() {
        let q = |fiche: &str, can_validate| PilotQuestion {
            session_id: Some(format!("s-{fiche}")),
            fiche: fiche.into(),
            text: "?".into(),
            can_validate,
            decision: false,
        };
        let mut plan = Plan::default();
        assert!(open_question(&plan, None).is_err());
        plan.pilot.questions = vec![q("1", false), q("2", true)];
        let open = |plan: &Plan, f| open_question(plan, f).map(|q| q.fiche.clone());
        assert_eq!(open(&plan, None).as_deref(), Ok("1"));
        assert_eq!(open(&plan, Some("2")).as_deref(), Ok("2"));
        // Une décision n'a pas de session, une erreur de lancement non plus.
        let mut decision = q("4", false);
        decision.session_id = None;
        plan.pilot.questions.push(decision);
        assert!(open(&plan, Some("4")).is_err());
        plan.pilot.questions[2].decision = true;
        assert_eq!(open(&plan, Some("4")).as_deref(), Ok("4"));
        plan.pilot.questions.pop();
        plan.pilot.questions.push(q("3", false));
        assert!(open_question(&plan, None).is_err_and(|e| e.contains("1, 3")));
    }
}
