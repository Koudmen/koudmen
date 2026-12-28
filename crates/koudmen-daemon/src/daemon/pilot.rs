//! Mode pilote (1.7, « Pilote ») : Koudmen enchaîne les fiches d'un projet sans clic.
//!
//! Une veille de deux secondes calcule, pour chaque projet piloté, ce que ses sessions demandent
//! (ouvrir une PR, merger, relancer l'agent) et ce qui t'attend. Les règles pures sont dans
//! `koudmen_orchestrator::pilote`. Les actions longues tournent en tâche de fond, une seule à la
//! fois par session, et ne se répètent pas tant que la situation n'a pas changé.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, TimeZone};
use koudmen_agents::{Permissions, Reset, ResetDay};
use koudmen_box::config::BoxConfig;
use koudmen_git::worktree;
use koudmen_orchestrator::fiches::{self, Need, STOCK, Status};
use koudmen_orchestrator::pilote::{self, Gate};
use koudmen_orchestrator::publication;
use koudmen_proto::{
    Checks, Event, Fiche, FicheState, Pilot, PilotAction, PilotQuestion, PilotStatus, Plan,
    ReviewStatus, SessionState, SessionSummary, Usage, Validation,
};
use serde::{Deserialize, Serialize};

use super::tableau::Tableau;
use super::{Daemon, Result, err};
use crate::pty::{self, lock, now};

/// Identifiant de la session bureau dans les questions et les validations.
pub const PLAN: &str = "plan";
/// Une action qui a échoué est retentée après ce délai.
const RETRY_SECS: u64 = 600;
/// Relecture périodique du plan : des fiches peuvent être mergées sans Koudmen.
const PLAN_REFRESH_SECS: u64 = 300;
/// Sans heure de reprise annoncée, on retente après ce délai.
const QUOTA_RETRY_SECS: u64 = 1800;
/// Durée maximale de `[pilote].test`.
const TEST_TIMEOUT: Duration = Duration::from_secs(1800);

const CONTINUE: &str = "Continue là où tu en étais.";
const NUDGE: &str = "Personne n'est devant ce terminal. Si la fiche est terminée, passe la ligne \
     `statut:` de son en-tête à la valeur « faite » du dépôt et commite-la avec le code. S'il te \
     manque une information, écris ta question dans sa section « Questions », passe son statut à \
     `bloquee` et commite-la. Sinon, continue.";
const UNCOMMITTED: &str = "Des modifications ne sont pas commitées : commite ce qui fait partie \
     de la fiche et retire le reste, sans pousser.";
/// Lancements du bureau pour le même objet, au plus, avant de te le confier.
const BUREAU_TRIES: u32 = 2;

/// État gardé d'un pilote (table `pilot`, en JSON).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct PilotState {
    pub(super) on: bool,
    paused: bool,
    milestone: Option<String>,
    fiches: HashSet<String>,
    milestones: HashSet<String>,
    /// Jour des compteurs (`2026-12-22`, heure locale).
    day: String,
    fiches_today: u32,
    tokens_today: u64,
    pub(super) tableau: Option<Tableau>,
    /// Fiche de publication → tag annoncé à l'agent, à créer après ta validation.
    versions: HashMap<String, String>,
    pub(super) releases: Vec<Release>,
    /// Session bureau que le pilote a lancée.
    bureau: Option<Bureau>,
    bureau_today: u32,
    /// Objet confié au bureau → lancements restés sans effet.
    tries: HashMap<String, u32>,
    /// Fiche en attente → ta décision, à confier au bureau.
    answers: HashMap<String, String>,
    /// Avancement du plan quand le bureau n'avait rien à publier : inutile de redemander.
    nothing: String,
}

/// Session bureau lancée par le pilote. `session` est vide le temps du lancement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Bureau {
    session: String,
    need: Need,
    /// Nombre de fiches du plan au lancement.
    fiches: usize,
}

/// Release créée par Koudmen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Release {
    fiche: String,
    pub(super) tag: String,
    pub(super) url: String,
}

impl PilotState {
    fn roll(&mut self, today: String) {
        if self.day != today {
            self.day = today;
            self.fiches_today = 0;
            self.tokens_today = 0;
            self.bureau_today = 0;
        }
    }

    fn tried(&self, object: &str) -> u32 {
        self.tries.get(object).copied().unwrap_or_default()
    }
}

/// Le plan a-t-il avancé ? Change dès qu'une fiche est ajoutée ou faite.
fn progress(plan: &Plan) -> String {
    let done = plan.fiches.iter().filter(|f| f.state == FicheState::Done);
    format!("{}/{}", done.count(), plan.fiches.len())
}

/// Actions en cours et tentées : rien de tout cela ne survit au daemon.
#[derive(Default)]
struct Runtime {
    busy: HashSet<String>,
    /// Cible → situation déjà traitée, et quand.
    tried: HashMap<String, (String, u64)>,
    /// Session → ce qui t'attend (motif, et si une validation y répond).
    held: HashMap<String, (String, bool)>,
    /// Sessions dont l'agent a fini son tour sans corriger ce qui lui était demandé sur sa PR.
    unfixed: HashSet<String>,
    /// Session dont la fiche est bloquée → sa question.
    blocked: HashMap<String, Blocked>,
    /// Session → reprise après une limite d'usage.
    quota: HashMap<String, u64>,
    /// Projet → dernière erreur de lancement.
    error: HashMap<String, String>,
}

#[derive(Clone)]
struct Blocked {
    question: String,
    /// `updated_at` de la session quand la question a été lue.
    turn: u64,
    /// La base a-t-elle une réponse ? Vérifié une fois par lecture du plan.
    answered: Option<(u64, bool)>,
}

#[derive(Default)]
pub(super) struct Pilots {
    states: std::sync::Mutex<HashMap<String, PilotState>>,
    run: std::sync::Mutex<Runtime>,
    /// Dernier texte publié sur le tableau de bord de chaque projet.
    pub(super) shown: std::sync::Mutex<HashMap<String, String>>,
    /// Projet → relevés du tableau de bord en échec de suite, et la dernière erreur.
    pub(super) tableau_failed: std::sync::Mutex<HashMap<String, (u32, String)>>,
    /// Un seul changement d'occupant d'un worktree fixe à la fois.
    pub(super) slots: tokio::sync::Mutex<()>,
    /// Un merge à la fois : GitHub refuse le second quand la base vient de bouger.
    merges: tokio::sync::Mutex<()>,
}

impl Pilots {
    pub(super) fn load(rows: Vec<(String, String)>) -> Self {
        let states = rows
            .into_iter()
            .filter_map(|(id, json)| Some((id, serde_json::from_str(&json).ok()?)))
            .collect();
        Self {
            states: std::sync::Mutex::new(states),
            slots: Default::default(),
            merges: Default::default(),
            tableau_failed: Default::default(),
            run: Default::default(),
            shown: Default::default(),
        }
    }

    pub(super) fn validated_fiches(&self, project_id: &str) -> HashSet<String> {
        lock(&self.states)
            .get(project_id)
            .map(|s| s.fiches.clone())
            .unwrap_or_default()
    }

    pub(super) fn forget(&self, project_id: &str) {
        lock(&self.states).remove(project_id);
    }
}

fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

/// Instant de la reprise annoncée, dans le fuseau de la machine. `None` si la date n'existe pas.
fn reset_time(reset: Reset, from: chrono::DateTime<Local>) -> Option<u64> {
    let at = |d: NaiveDate| {
        let t = d.and_hms_opt(reset.hour, reset.minute, 0)?;
        Local.from_local_datetime(&t).earliest()
    };
    let day = from.date_naive();
    // Une heure passée de peu : la limite vient de tomber, pas demain.
    let floor = from - chrono::Duration::minutes(10);
    let date = match reset.day {
        ResetDay::Next => {
            if at(day)? >= floor {
                day
            } else {
                day.succ_opt()?
            }
        }
        ResetDay::Weekday(w) => {
            let ahead = (w + 7 - day.weekday().num_days_from_monday()) % 7;
            let d = day + chrono::Duration::days(ahead.into());
            if at(d)? >= floor {
                d
            } else {
                d + chrono::Duration::days(7)
            }
        }
        ResetDay::Date(m, d) => {
            let this = NaiveDate::from_ymd_opt(day.year(), m, d)?;
            if at(this)? >= floor {
                this
            } else {
                NaiveDate::from_ymd_opt(day.year() + 1, m, d)?
            }
        }
    };
    u64::try_from(at(date)?.timestamp()).ok()
}

/// Fin de la limite d'usage annoncée à l'instant `since`.
fn quota_end(notice: &str, since: u64) -> u64 {
    let from = i64::try_from(since)
        .ok()
        .and_then(|s| Local.timestamp_opt(s, 0).single())
        .unwrap_or_else(Local::now);
    koudmen_agents::quota_reset(notice)
        .and_then(|r| reset_time(r, from))
        // Une minute de marge : les horloges diffèrent.
        .map_or(since + QUOTA_RETRY_SECS, |t| t + 60)
}

/// Ce que devient une session de fiche pour le pilote.
enum Situation {
    /// L'agent ou la CI avance.
    Active,
    /// Arrêtée sur quelque chose qui dépend de toi.
    Held { text: String, can_validate: bool },
}

impl Daemon {
    pub(super) fn pilot_state(&self, project_id: &str) -> PilotState {
        lock(&self.pilots.states)
            .get(project_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Le pilote conduit la session : elle porte une fiche d'un projet piloté, ou c'est son bureau.
    pub(super) fn piloted(&self, s: &SessionSummary) -> bool {
        (s.fiche.is_some() || s.planning) && self.pilot_state(&s.project_id).on
    }

    /// Session bureau lancée par le pilote : elle travaille sans toi.
    fn bureau_alone(&self, s: &SessionSummary) -> bool {
        s.planning
            && self
                .pilot_state(&s.project_id)
                .bureau
                .is_some_and(|b| b.session.is_empty() || b.session == s.id)
    }

    pub(super) fn pilot_paused(&self, s: &SessionSummary) -> bool {
        self.piloted(s) && self.pilot_state(&s.project_id).paused
    }

    pub(super) async fn update_pilot(
        &self,
        project_id: &str,
        change: impl FnOnce(&mut PilotState),
    ) {
        let json = {
            let mut states = lock(&self.pilots.states);
            let state = states.entry(project_id.to_owned()).or_default();
            let before = state.clone();
            change(state);
            if *state == before {
                return;
            }
            serde_json::to_string(state).unwrap_or_default()
        };
        if let Err(e) = self.store.save_pilot(project_id, &json).await {
            tracing::warn!(%project_id, "enregistrement du pilote : {e}");
        }
    }

    /// Tokens consommés depuis le dernier relevé, comptés dans le jour du projet.
    pub(super) async fn count_tokens(&self, project_id: &str, before: Option<Usage>, after: Usage) {
        let used = after
            .counted()
            .saturating_sub(before.map_or(0, |u| u.counted()));
        if used == 0 || !self.pilot_state(project_id).on {
            return;
        }
        self.update_pilot(project_id, |s| {
            s.roll(today());
            s.tokens_today += used;
        })
        .await;
    }

    /// La session attend la fin d'une limite d'usage, et le pilote la relancera.
    pub(super) fn quota_pending(&self, session_id: &str) -> bool {
        lock(&self.pilots.run).quota.contains_key(session_id)
    }

    /// Limite d'usage annoncée par l'agent d'une session pilotée : note l'heure de reprise.
    pub(super) fn note_quota(&self, session_id: &str, notice: &str) {
        let piloted = self
            .record(session_id)
            .is_ok_and(|r| self.piloted(&r.summary));
        if !piloted || koudmen_agents::is_quota_warning(notice) {
            return;
        }
        lock(&self.pilots.run)
            .quota
            .insert(session_id.to_owned(), quota_end(notice, now()));
    }

    /// Permissions de l'agent d'une session de fiche, d'après `[agent]` de la branche de base :
    /// celui du worktree, l'agent pourrait le changer.
    pub(super) fn permissions(&self, s: &SessionSummary, sandboxed: bool) -> Option<Permissions> {
        if s.fiche.is_none() && !self.bureau_alone(s) {
            return None;
        }
        let on = self.pilot_state(&s.project_id).on;
        let agent = koudmen_box::config::Agent {
            // Sans rapport avec les permissions : `roles` seul ne doit pas les activer.
            roles: None,
            ..self.base_config(&s.project_id)?.agent
        };
        if !on && agent == Default::default() {
            return None;
        }
        let mode = agent
            .permission_mode
            .unwrap_or_else(|| "acceptEdits".into());
        // Tout accepter n'a de sens que dans un bac à sable.
        let mode = if mode == "bypassPermissions" && !sandboxed {
            tracing::warn!(id = %s.id, "bypassPermissions sans bac à sable : acceptEdits à la place");
            "acceptEdits".into()
        } else {
            mode
        };
        Some(Permissions {
            mode,
            commands: agent.commandes,
            unattended: on,
        })
    }

    pub(super) fn base_config(&self, project_id: &str) -> Option<BoxConfig> {
        lock(&self.plans).get(project_id).map(|c| c.config.clone())
    }

    pub(super) fn plan_of(&self, project_id: &str) -> Option<Plan> {
        lock(&self.plans).get(project_id).map(|c| c.plan.clone())
    }

    // ---- Ordres ----

    pub async fn pilot(self: &Arc<Self>, project_id: &str, action: PilotAction) -> Result<Plan> {
        let plan = self.read_plan_or_cached(project_id, false).await?;
        match action {
            PilotAction::On => {
                if plan.fiches.is_empty() {
                    return Err(
                        "Aucune fiche à enchaîner : lance d'abord la session bureau.".into(),
                    );
                }
                self.update_pilot(project_id, |s| {
                    s.on = true;
                    s.paused = false;
                    s.tries.clear();
                    s.nothing.clear();
                    s.roll(today());
                })
                .await;
                // Repart d'une situation neuve : ce qui avait échoué est retenté.
                let mut ids = self.fiche_sessions(project_id);
                ids.extend(self.bureau_session(&plan, &self.pilot_state(project_id)));
                let mut run = lock(&self.pilots.run);
                run.error.remove(project_id);
                for s in ids {
                    run.tried.remove(&s.id);
                    run.held.remove(&s.id);
                }
            }
            PilotAction::Off => {
                self.update_pilot(project_id, |s| {
                    s.on = false;
                    s.paused = false;
                    s.milestone = None;
                })
                .await;
                let mut ids = self.fiche_sessions(project_id);
                ids.extend(self.bureau_session(&plan, &self.pilot_state(project_id)));
                let mut run = lock(&self.pilots.run);
                for s in ids {
                    run.quota.remove(&s.id);
                }
            }
            PilotAction::Pause => {
                if !plan.pilot.is_on() && !self.pilot_state(project_id).on {
                    return Err("Le pilote est arrêté.".into());
                }
                self.update_pilot(project_id, |s| s.paused = true).await;
            }
            PilotAction::Validate { id } => self.validate(project_id, &plan, id).await?,
            PilotAction::Correct { text } => {
                let text = text.trim();
                if text.is_empty() {
                    return Err("Décris ce qui ne va pas.".into());
                }
                let place = plan
                    .pilot
                    .awaiting
                    .as_ref()
                    .or(plan.pilot.milestone.as_ref())
                    .map(|m| format!(" sur le jalon {m}"))
                    .unwrap_or_default();
                let note = format!(
                    "Corrections demandées{place}, à traduire en nouvelles fiches (dans le même \
                     jalon) : {text}"
                );
                if self.pilot_state(project_id).on {
                    let _one = self.pilot_lock.lock().await;
                    let need = Need::Correct { text: note };
                    self.launch_bureau(project_id, need).await?;
                } else {
                    self.start_planning(project_id, Some(note), None, 120, 40)
                        .await?;
                }
            }
            PilotAction::Answer { fiche, text } => {
                let text = text.trim().to_owned();
                if text.is_empty() {
                    return Err("La réponse est vide.".into());
                }
                let q = super::tableau::open_question(&plan, Some(&fiche))?;
                match &q.session_id {
                    Some(session) if !q.decision => self.user_message(session, &text).await?,
                    _ => {
                        self.update_pilot(project_id, |s| {
                            let need = Need::Answer {
                                fiche: fiche.clone(),
                                text: text.clone(),
                            };
                            s.tries.remove(&need.object());
                            s.answers.insert(fiche, text);
                        })
                        .await
                    }
                }
            }
        }
        self.pilot_step(project_id).await;
        self.plan_of(project_id)
            .ok_or_else(|| format!("projet inconnu : {project_id}"))
    }

    async fn validate(
        self: &Arc<Self>,
        project_id: &str,
        plan: &Plan,
        id: Option<String>,
    ) -> Result<()> {
        let id = match id {
            Some(id) if Some(&id) == plan.pilot.awaiting.as_ref() => None,
            Some(id) => Some(id),
            // Une seule chose attend : pas besoin de la nommer.
            None if plan.pilot.awaiting.is_none() => {
                let mut open = plan
                    .pilot
                    .questions
                    .iter()
                    .filter(|q| q.can_validate)
                    .map(|q| q.fiche.clone())
                    .chain(
                        plan.fiches
                            .iter()
                            .filter(|f| {
                                f.state == FicheState::ToValidate
                                    && !plan.pilot.questions.iter().any(|q| q.fiche == f.id)
                            })
                            .map(|f| f.id.clone()),
                    );
                match (open.next(), open.next()) {
                    (None, _) => return Err("Rien n'attend ta validation.".into()),
                    (Some(one), None) => Some(one),
                    (Some(a), Some(b)) => {
                        return Err(format!(
                            "Plusieurs validations en attente ({a}, {b}…) : précise laquelle."
                        ));
                    }
                }
            }
            None => None,
        };
        let fiches: Vec<String> = match &id {
            Some(id) if id == PLAN => {
                let session = plan
                    .planning_session
                    .as_ref()
                    .and_then(|s| self.record(s).ok())
                    .filter(|r| r.summary.pr.is_some() && !r.summary.state.is_terminal())
                    .ok_or("La session bureau n'a pas de PR à merger.")?;
                return self.merge_pr(&session.summary.id).await;
            }
            Some(id) => {
                let f = plan
                    .fiche(id)
                    .ok_or_else(|| format!("fiche ou jalon inconnu : {id}"))?;
                let held = plan
                    .pilot
                    .questions
                    .iter()
                    .any(|q| q.can_validate && &q.fiche == id);
                if !held && f.state != FicheState::ToValidate {
                    return Err(format!("La fiche {id} n'attend pas de validation."));
                }
                vec![id.clone()]
            }
            None => {
                let m = plan.pilot.awaiting.clone().unwrap_or_default();
                let mut fiches: Vec<String> = plan
                    .fiches
                    .iter()
                    .filter(|f| pilote::milestone_of(f) == m && f.state == FicheState::ToValidate)
                    .map(|f| f.id.clone())
                    .collect();
                fiches.extend(
                    plan.pilot
                        .questions
                        .iter()
                        .filter(|q| q.can_validate)
                        // Une fiche retenue d'un autre jalon se valide à part.
                        .filter_map(|q| plan.fiche(&q.fiche))
                        .filter(|f| pilote::milestone_of(f) == m)
                        .map(|f| f.id.clone()),
                );
                self.update_pilot(project_id, |s| {
                    s.milestones.insert(m);
                })
                .await;
                fiches
            }
        };
        {
            // La PR retenue est réexaminée tout de suite.
            let mut run = lock(&self.pilots.run);
            for f in plan.fiches.iter().filter(|f| fiches.contains(&f.id)) {
                if let Some(s) = &f.session_id {
                    run.held.remove(s);
                    run.tried.remove(s);
                }
            }
        }
        self.update_pilot(project_id, |s| s.fiches.extend(fiches))
            .await;
        self.rebuild_plan(project_id);
        Ok(())
    }

    /// Fiche lancée à la main : pas pendant un pas du pilote, qui la lancerait aussi.
    pub async fn user_start_fiche(
        self: &Arc<Self>,
        project_id: &str,
        id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        let _one = self.pilot_lock.lock().await;
        self.start_fiche(project_id, id, cols, rows).await
    }

    /// Message écrit par l'utilisateur : l'agent a une réponse, le pilote repart de zéro avec lui.
    pub async fn user_message(self: &Arc<Self>, id: &str, text: &str) -> Result<()> {
        self.tell(id, text).await?;
        {
            let mut run = lock(&self.pilots.run);
            run.held.remove(id);
            run.tried.remove(id);
            run.blocked.remove(id);
        }
        // Tu parles au bureau : il ne travaille plus seul, sa PR attendra ta validation.
        if let Ok(s) = self.record(id).map(|r| r.summary)
            && self.bureau_alone(&s)
        {
            self.update_pilot(&s.project_id, |p| p.bureau = None).await;
        }
        self.set_fixes(id, 0).await;
        Ok(())
    }

    pub(super) async fn set_fixes(&self, id: &str, fixes: u32) {
        let changed = match lock(&self.sessions).get_mut(id) {
            Some(e) if e.record.summary.fixes != fixes => {
                e.record.summary.fixes = fixes;
                true
            }
            _ => false,
        };
        if changed {
            if let Err(e) = self.store.set_fixes(id, fixes).await {
                tracing::warn!(%id, "corrections : {e}");
            }
            self.publish_session(id);
        }
    }

    /// Une correction de plus peut-elle être demandée ? `false` au-delà de `essais_par_fiche`.
    /// Hors pilote, toujours : tu suis la session toi-même.
    pub(super) async fn take_fix(&self, s: &SessionSummary) -> bool {
        if !self.piloted(s) {
            return true;
        }
        let max = self
            .base_config(&s.project_id)
            .unwrap_or_default()
            .pilote
            .essais_par_fiche;
        let used = self.record(&s.id).map_or(s.fixes, |r| r.summary.fixes);
        if used >= max {
            return false;
        }
        self.set_fixes(&s.id, used + 1).await;
        true
    }

    // ---- Publication ----

    /// Consigne en plus pour une fiche de publication : la version, notée pour la release.
    pub(super) async fn version_prompt(&self, project_id: &str, fiche: &Fiche) -> Result<String> {
        let Some(asked) = fiche.publication.clone() else {
            return Ok(String::new());
        };
        let repo = self.project(project_id).await?.path;
        let tags = tokio::task::spawn_blocking(move || {
            // Hors ligne ou sans `origin` : les tags locaux.
            let _ = koudmen_git::git(&repo, &["fetch", "--quiet", "--tags", "origin"]);
            koudmen_git::git(&repo, &["tag", "--list"])
        })
        .await
        .map_err(err)?
        .map_err(err)?;
        let last = publication::latest(tags.lines());
        let inc = self
            .base_config(project_id)
            .and_then(|c| c.projet)
            .unwrap_or_default()
            .version;
        let tag = publication::next_tag(last, &asked, inc)?;
        let text = publication::prompt(&tag, last);
        self.update_pilot(project_id, |s| {
            s.versions.insert(fiche.id.clone(), tag);
        })
        .await;
        Ok(text)
    }

    /// Crée la release des fiches de publication mergées **et** validées par toi. Renvoie celles
    /// qui n'y arrivent pas.
    fn publish_versions(
        self: &Arc<Self>,
        project_id: &str,
        state: &PilotState,
    ) -> Vec<PilotQuestion> {
        let mut stuck = Vec::new();
        let Some(plan) = self.plan_of(project_id) else {
            return stuck;
        };
        for f in plan.fiches.iter().filter(|f| {
            f.publication.is_some()
                && f.state == FicheState::Done
                && state.fiches.contains(&f.id)
                && !state.releases.iter().any(|r| r.fiche == f.id)
        }) {
            let Some(tag) = state.versions.get(&f.id).cloned() else {
                continue; // Faite sans Koudmen : il n'a pas annoncé de version.
            };
            let target = format!("release {project_id}/{}", f.id);
            let (d, project, fiche, base) = (
                self.clone(),
                project_id.to_owned(),
                f.id.clone(),
                plan.source.clone(),
            );
            let pr = f
                .session_id
                .as_ref()
                .and_then(|s| self.record(s).ok())
                .and_then(|r| r.summary.pr)
                .map(|p| p.number);
            let key = target.clone();
            self.act(&target, tag.clone(), async move {
                match d.release(&project, &tag, pr, base).await {
                    Ok(url) => {
                        tracing::info!(%project, %tag, %url, "version publiée");
                        d.update_pilot(&project, |s| s.releases.push(Release { fiche, tag, url }))
                            .await;
                    }
                    Err(e) => d.hold(&key, format!("Version {tag} pas publiée : {e}"), false),
                }
            });
            if let Some((text, _)) = lock(&self.pilots.run).held.get(&target).cloned() {
                stuck.push(PilotQuestion {
                    session_id: None,
                    fiche: f.id.clone(),
                    text,
                    ..Default::default()
                });
            }
        }
        stuck
    }

    async fn release(
        &self,
        project_id: &str,
        tag: &str,
        pr: Option<u64>,
        base: String,
    ) -> Result<String> {
        let repo = self.project(project_id).await?.path;
        let tag = tag.to_owned();
        tokio::task::spawn_blocking(move || {
            let path = pty::agent_path();
            koudmen_git::git(&repo, &["fetch", "--quiet", "origin"])?;
            let commit = match pr {
                Some(n) => koudmen_scm::issues::merge_commit(&repo, &path, n)?,
                None => koudmen_git::git(&repo, &["rev-parse", &base])?,
            };
            let notes = koudmen_git::git(&repo, &["show", &format!("{commit}:CHANGELOG.md")])
                .ok()
                .and_then(|log| publication::notes(&log, &tag));
            koudmen_scm::issues::release(&repo, &path, &tag, &commit, notes.as_deref())
        })
        .await
        .map_err(err)?
        .map_err(err)
    }

    // ---- Veille ----

    pub fn watch_pilots(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(d) = weak.upgrade() else { return };
                let on: Vec<String> = lock(&d.pilots.states)
                    .iter()
                    .filter(|(_, s)| s.on)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in on {
                    d.pilot_step(&id).await;
                }
            }
        });
    }

    /// Dernière session de chaque fiche du projet.
    pub(super) fn fiche_sessions(&self, project_id: &str) -> Vec<SessionSummary> {
        let Some(plan) = self.plan_of(project_id) else {
            return Vec::new();
        };
        self.sessions()
            .into_iter()
            .filter(|s| {
                s.project_id == project_id
                    && s.fiche
                        .as_ref()
                        .and_then(|f| plan.fiche(f))
                        .is_some_and(|f| f.session_id.as_ref() == Some(&s.id))
            })
            .collect()
    }

    /// Lance `work` en tâche de fond si `target` est libre et que la situation `key` n'a pas déjà
    /// été traitée. `true` si l'action tourne (celle-ci ou une autre).
    fn act<F>(self: &Arc<Self>, target: &str, key: String, work: F) -> bool
    where
        F: Future<Output = ()> + Send + 'static,
    {
        {
            let mut run = lock(&self.pilots.run);
            if run.busy.contains(target) {
                return true;
            }
            if run
                .tried
                .get(target)
                .is_some_and(|(k, at)| *k == key && now() < at + RETRY_SECS)
            {
                return false;
            }
            run.busy.insert(target.to_owned());
            run.held.remove(target);
            run.tried.insert(target.to_owned(), (key, now()));
        }
        let (d, target) = (self.clone(), target.to_owned());
        tokio::spawn(async move {
            // La cible est libérée même si l'action panique : sinon la fiche resterait bloquée.
            if let Err(e) = tokio::spawn(work).await {
                tracing::error!(%target, "pilote : {e}");
            }
            lock(&d.pilots.run).busy.remove(&target);
        });
        true
    }

    pub(super) fn set_busy(&self, id: &str) -> bool {
        lock(&self.pilots.run).busy.insert(id.to_owned())
    }

    pub(super) fn is_busy(&self, id: &str) -> bool {
        lock(&self.pilots.run).busy.contains(id)
    }

    pub(super) fn clear_busy(&self, id: &str) {
        lock(&self.pilots.run).busy.remove(id);
    }

    /// Session de fiche dont la suite dépend de toi (ou du bureau) : son agent n'a rien à faire.
    pub(super) fn waits_for_you(&self, s: &SessionSummary) -> bool {
        let max = self
            .base_config(&s.project_id)
            .unwrap_or_default()
            .pilote
            .essais_par_fiche;
        let run = lock(&self.pilots.run);
        !run.busy.contains(&s.id)
            && match s.state {
                SessionState::ReadyToMerge => true,
                SessionState::NeedsFix => s.fixes >= max || run.held.contains_key(&s.id),
                SessionState::WaitingForUser => run.blocked.contains_key(&s.id),
                _ => false,
            }
    }

    fn hold(&self, id: &str, text: impl Into<String>, can_validate: bool) {
        lock(&self.pilots.run)
            .held
            .insert(id.to_owned(), (text.into(), can_validate));
    }

    /// PR à corriger, relevée : `unfixed`, l'agent a fini son tour sans rien y changer. Sinon, le
    /// défaut est nouveau et ce qui attendait ne compte plus.
    pub(super) fn fix_checked(&self, id: &str, unfixed: bool) {
        let mut run = lock(&self.pilots.run);
        if !unfixed {
            run.unfixed.remove(id);
        } else if !run.held.contains_key(id) {
            run.unfixed.insert(id.to_owned());
        }
    }

    /// PR à corriger : relance l'agent s'il a laissé son travail hors de ses commits, sinon rend
    /// la question à te poser. `None` : il travaille.
    fn needs_fix(
        self: &Arc<Self>,
        s: &SessionSummary,
        max: u32,
        paused: bool,
    ) -> Option<(String, bool)> {
        if !paused && lock(&self.pilots.run).unfixed.remove(&s.id) {
            let (d, id, wt) = (self.clone(), s.id.clone(), s.worktree.clone());
            self.act(&s.id, format!("sans suite {}", s.updated_at), async move {
                let clean = tokio::task::spawn_blocking(move || worktree::ensure_clean(&wt)).await;
                match clean {
                    Ok(Ok(())) => {
                        d.hold(&id, "Son agent a fini son tour sans rien commiter", false)
                    }
                    _ => d.ask_fix(&id, UNCOMMITTED, super::NOT_COMMITTED).await,
                }
            });
            return None;
        }
        let attention = s.attention.as_deref().unwrap_or_default();
        let held = lock(&self.pilots.run).held.get(&s.id).cloned();
        let why = match held {
            Some((text, _)) => format!("{attention}. {text}"),
            None if s.fixes >= max => {
                format!("{attention} (après {} corrections demandées)", s.fixes)
            }
            None => return None,
        };
        let head = s.pr.as_ref().map(|p| p.head.as_str());
        let review = s.review.as_ref().filter(|r| {
            r.status == ReviewStatus::ChangesRequested
                && Some(r.head.as_str()) == head
                && attention == super::REVIEW_FIX
        });
        Some(match review {
            // Le plan se merge malgré l'avis si tu le valides ; une fiche se corrige.
            Some(r) => (format!("{why} :\n{}", r.text), s.planning),
            None => (why, false),
        })
    }

    /// Un pas du pilote : sessions en cours, puis fiches à lancer, puis état affiché. Un seul à
    /// la fois : un ordre reçu pendant la veille lancerait sinon deux fois la même fiche.
    async fn pilot_step(self: &Arc<Self>, project_id: &str) {
        let _one = self.pilot_lock.lock().await;
        let state = self.pilot_state(project_id);
        let unpublished = self.publish_versions(project_id, &state);
        if !state.on {
            self.show_pilot(project_id, Pilot::default());
            return;
        }
        let Ok(plan) = self.read_plan_or_cached(project_id, false).await else {
            return;
        };
        self.update_pilot(project_id, |s| s.roll(today())).await;
        let mut config = self.base_config(project_id).unwrap_or_default();
        let fixes = config.worktrees.fixes;
        if fixes {
            config.pilote.parallelisme = usize::MAX; // Les worktrees fixes sont la limite.
        }
        if !state.paused && now() > plan.read_at + PLAN_REFRESH_SECS {
            let (d, id) = (self.clone(), project_id.to_owned());
            self.act(
                &format!("projet {project_id}"),
                format!("plan {}", plan.read_at),
                async move {
                    if let Err(e) = d.read_plan(&id, true).await {
                        tracing::warn!(project = %id, "relecture du plan : {e}");
                    }
                },
            );
        }

        let mut active = 0;
        // Worktrees où un agent travaille ou s'apprête à revenir.
        let mut taken: HashSet<PathBuf> = HashSet::new();
        // Une session mise de côté a des corrections à faire : elle passe avant une fiche neuve.
        let mut returning: HashSet<PathBuf> = HashSet::new();
        let mut questions = unpublished;
        if config.pilote.tableau {
            questions.extend(self.tableau_problem(project_id));
        }
        let mut resume_at: Option<u64> = None;
        let mut blocked = Vec::new();
        for s in self.fiche_sessions(project_id) {
            let fiche_id = s.fiche.clone().unwrap_or_default();
            let Some(fiche) = plan.fiche(&fiche_id) else {
                continue;
            };
            if let Some(at) = self.quota_wait(&s, state.paused) {
                resume_at = Some(resume_at.map_or(at, |r| r.max(at)));
                active += 1;
                continue;
            }
            match self.situation(&s, fiche, &plan, &config, &state).await {
                None => {}
                Some(Situation::Active)
                    if s.state == SessionState::NeedsFix && worktree::is_parked(&s.worktree) =>
                {
                    returning.extend(self.home(&s));
                }
                Some(Situation::Active) => {
                    active += 1;
                    // En CI sans rien à faire, elle laissera la place.
                    if s.state != SessionState::PrOpen || self.is_busy(&s.id) {
                        taken.extend(self.home(&s));
                    }
                }
                Some(Situation::Held { .. })
                    if s.state == SessionState::WaitingForUser
                        && lock(&self.pilots.run).blocked.contains_key(&s.id) =>
                {
                    blocked.push((s, fiche));
                }
                Some(Situation::Held { text, can_validate }) => {
                    questions.push(PilotQuestion {
                        session_id: Some(s.id),
                        fiche: fiche_id,
                        text,
                        can_validate,
                        decision: false,
                    });
                }
            }
        }
        for f in pilote::blocking(&plan) {
            questions.push(PilotQuestion {
                session_id: None,
                fiche: f.id.clone(),
                text: format!(
                    "faite, à valider ({}) : d'autres fiches l'attendent",
                    f.gate().unwrap_or_default()
                ),
                can_validate: true,
                ..Default::default()
            });
        }
        // Le bureau attend aussi la fin d'une limite d'usage, qu'il soit lancé par toi ou non.
        let waiting = self
            .bureau_session(&plan, &state)
            .and_then(|s| self.quota_wait(&s, state.paused));
        let bureau_busy = if let Some(at) = waiting {
            resume_at = Some(resume_at.map_or(at, |r| r.max(at)));
            state.bureau.is_some()
        } else {
            let (busy, question) = self.bureau_step(project_id, &plan, &config, &state).await;
            questions.extend(question);
            busy
        };
        let mut needs = self
            .bureau_needs(&plan, &config, &state, &blocked, &mut questions)
            .await;
        // Une question que le bureau traite, ou va traiter : ce n'est pas encore à toi.
        let unblocking = needs
            .iter()
            .chain(state.bureau.as_ref().map(|b| &b.need))
            .any(|n| matches!(n, Need::Blocked { .. } | Need::Answer { .. }));
        if !state.paused && resume_at.is_none() {
            for (s, fiche) in blocked {
                let Ok(home) = self.home(&s) else { continue };
                if active < config.pilote.parallelisme
                    && !taken.contains(&home)
                    && fiche.missing.is_empty()
                    && self.reachable(&s).await.is_ok()
                    && self.answered(&s, fiche, &plan, &config).await
                {
                    self.resume_blocked(&s, fiche, &plan);
                    active += 1;
                    taken.insert(home);
                }
            }
        }

        // Fiches à lancer.
        let validation = config.projet.clone().unwrap_or_default().validation;
        let step = pilote::next(
            &plan,
            validation,
            state.milestone.as_deref(),
            &state.milestones,
        );
        self.update_pilot(project_id, |s| {
            if s.milestone != step.milestone {
                // Un jalon repris (corrections après validation) redemande ta validation.
                if let Some(m) = &step.milestone {
                    s.milestones.remove(m);
                }
                s.milestone = step.milestone.clone();
            }
        })
        .await;
        let today = self.pilot_state(project_id);
        let caps = &config.pilote;
        let capped = if caps
            .fiches_par_jour
            .is_some_and(|m| today.fiches_today >= m)
        {
            Some(format!("{} fiches lancées aujourd'hui", today.fiches_today))
        } else if caps
            .tokens_par_jour
            .is_some_and(|m| today.tokens_today >= m)
        {
            Some(format!(
                "{} millions de tokens aujourd'hui",
                (today.tokens_today as f64 / 1e5).round() / 10.
            ))
        } else {
            None
        };
        let mut ready = Vec::new();
        for id in step.ready {
            let failed = self.failures(project_id, &id);
            if failed >= caps.essais_par_fiche as usize {
                questions.push(PilotQuestion {
                    session_id: None,
                    fiche: id,
                    text: format!(
                        "{failed} sessions en erreur : regarde la dernière, puis retire-les \
                         pour relancer la fiche"
                    ),
                    ..Default::default()
                });
            } else {
                ready.push(id);
            }
        }
        let mut detail = lock(&self.pilots.run).error.get(project_id).cloned();
        if !state.paused
            && resume_at.is_none()
            && capped.is_none()
            && (fixes || returning.is_empty())
        {
            let per_day = caps
                .fiches_par_jour
                .map_or(usize::MAX, |m| (m - today.fiches_today) as usize);
            let mut free = caps.parallelisme.saturating_sub(active).min(per_day);
            let mut occupied = None;
            for id in &ready {
                if free == 0 {
                    break;
                }
                if self.live_count() >= self.max_sessions() {
                    detail = Some(format!(
                        "limite de {} sessions actives atteinte",
                        self.max_sessions()
                    ));
                    break;
                }
                // Une erreur de lancement (agent absent, réseau) est retentée plus tard.
                let target = format!("lancement {project_id}/{id}");
                let recent = lock(&self.pilots.run)
                    .tried
                    .get(&target)
                    .is_some_and(|(_, at)| now() < at + RETRY_SECS);
                if recent {
                    continue;
                }
                if fixes {
                    let named = self.atelier_of(project_id, id);
                    let slot = match self.slot(project_id, false, named.as_deref()) {
                        Ok(slot) => slot,
                        Err(e) => {
                            occupied = Some(e);
                            break;
                        }
                    };
                    if returning.contains(&slot) || !taken.insert(slot.clone()) {
                        continue;
                    }
                    // Occupé ou pas propre : aucune fiche n'y part, et le pilote dit pourquoi.
                    if let Err(e) = self.slot_ready(&slot, "").await {
                        occupied = Some(e);
                        continue;
                    }
                }
                free -= 1;
                match self.start_fiche(project_id, id, 120, 40).await {
                    Ok(s) => {
                        tracing::info!(project = %project_id, fiche = %id, session = %s.id, "pilote : fiche lancée");
                        active += 1;
                        detail = None;
                        lock(&self.pilots.run).error.remove(project_id);
                        self.update_pilot(project_id, |s| s.fiches_today += 1).await;
                    }
                    Err(e) => {
                        let text = format!("fiche {id} : {e}");
                        let mut run = lock(&self.pilots.run);
                        run.tried.insert(target, (String::new(), now()));
                        run.error.insert(project_id.to_owned(), text.clone());
                        detail = Some(text);
                    }
                }
            }
            if active == 0 && occupied.is_some() {
                detail = occupied;
            }
        }

        if !state.paused
            && resume_at.is_none()
            && !bureau_busy
            && !needs.is_empty()
            && let Err(e) = self
                .launch_next_need(project_id, needs.swap_remove(0))
                .await
        {
            // Lui seul peut libérer le bureau : ses fichiers ne sont jamais effacés.
            if e.contains(worktree::DIRTY) {
                questions.push(PilotQuestion {
                    fiche: PLAN.into(),
                    text: e.clone(),
                    ..Default::default()
                });
            }
            detail = Some(e);
        }
        let bureau = self.pilot_state(project_id).bureau;
        if detail.is_none()
            && let Some(b) = &bureau
        {
            let title = b.need.title();
            detail = Some(title.replacen("Plan", "bureau", 1));
        }

        // Jalon à valider : rien d'autre n'avance, et tout ce qui reste attend ta validation.
        // Sauf une décision ouverte : le jalon n'est pas fini tant que tu n'as pas répondu.
        let undecided = |name: &str| {
            questions
                .iter()
                .filter(|q| q.decision)
                .filter_map(|q| plan.fiche(&q.fiche))
                .any(|f| pilote::milestone_of(f) == name)
        };
        let mut awaiting = None;
        match &step.gate {
            Gate::Milestone { name, detail: d } if !unblocking && !undecided(name) => {
                awaiting = Some(name.clone());
                detail = Some(d.clone());
            }
            Gate::Open if validation == Validation::Jalons && active == 0 => {
                // La dernière PR du jalon est retenue : la valider, c'est valider le jalon.
                let name = step.milestone.as_deref().unwrap_or_default();
                let validable: HashSet<&str> = questions
                    .iter()
                    .filter(|q| q.can_validate)
                    .map(|q| q.fiche.as_str())
                    .collect();
                let over = |f: &Fiche| {
                    matches!(
                        f.state,
                        FicheState::Done | FicheState::ToValidate | FicheState::Abandoned
                    ) || validable.contains(f.id.as_str())
                };
                if plan
                    .fiches
                    .iter()
                    .filter(|f| pilote::milestone_of(f) == name)
                    .all(over)
                {
                    awaiting = step.milestone.clone();
                }
            }
            _ => {}
        }
        if step.gate == Gate::Idle
            && detail.is_none()
            && let Some(r) = state.releases.last()
        {
            detail = Some(format!("version {} publiée", r.tag));
        }
        let to_validate =
            awaiting.is_some() || questions.iter().any(|q| q.can_validate && q.fiche != PLAN);
        let status = if state.paused {
            PilotStatus::Paused
        } else if resume_at.is_some() {
            PilotStatus::Quota
        } else if active > 0
            || !returning.is_empty()
            || bureau.is_some() && (unblocking || !to_validate && questions.is_empty())
        {
            PilotStatus::Running
        } else if capped.is_some() && !ready.is_empty() {
            detail = capped;
            PilotStatus::Capped
        } else if to_validate {
            PilotStatus::Validation
        } else if !questions.is_empty() {
            PilotStatus::Question
        } else if step.gate == Gate::Idle {
            PilotStatus::Idle
        } else {
            PilotStatus::Running
        };
        let state = self.pilot_state(project_id);
        self.show_pilot(
            project_id,
            Pilot {
                status,
                detail,
                milestone: state.milestone,
                awaiting,
                questions,
                fiches_today: state.fiches_today,
                fiches_max: caps.fiches_par_jour,
                tokens_today: state.tokens_today,
                tokens_max: caps.tokens_par_jour,
                resume_at,
                dashboard: state.tableau.map(|t| t.url),
            },
        );
    }

    fn show_pilot(&self, project_id: &str, pilot: Pilot) {
        let plan = {
            let mut plans = lock(&self.plans);
            let Some(c) = plans.get_mut(project_id) else {
                return;
            };
            if c.plan.pilot == pilot {
                return;
            }
            c.plan.pilot = pilot;
            c.plan.clone()
        };
        self.publish(Event::Plan {
            plan: Box::new(plan),
        });
    }

    fn failures(&self, project_id: &str, fiche: &str) -> usize {
        self.sessions()
            .iter()
            .filter(|s| {
                s.project_id == project_id
                    && s.fiche.as_deref() == Some(fiche)
                    && s.state == SessionState::Failed
            })
            .count()
    }

    /// Session arrêtée par une limite d'usage : heure de reprise, ou relance si elle est passée.
    fn quota_wait(self: &Arc<Self>, s: &SessionSummary, paused: bool) -> Option<u64> {
        // Annoncée à l'instant, ou avant que le pilote soit lancé : l'heure n'est pas encore notée.
        let announced = s
            .attention
            .as_deref()
            .filter(|a| {
                s.state == SessionState::WaitingForUser && !koudmen_agents::is_quota_warning(a)
            })
            .and_then(koudmen_agents::quota_notice)
            .map(|n| quota_end(&n, s.updated_at));
        let at = {
            let mut run = lock(&self.pilots.run);
            match (run.quota.get(&s.id).copied(), announced) {
                (Some(at), _) => at,
                (None, Some(at)) if !run.busy.contains(&s.id) => {
                    run.quota.insert(s.id.clone(), at);
                    at
                }
                _ => return None,
            }
        };
        if s.state != SessionState::WaitingForUser {
            // L'agent est reparti (par toi, ou de lui-même).
            lock(&self.pilots.run).quota.remove(&s.id);
            return None;
        }
        if now() >= at && !paused {
            lock(&self.pilots.run).quota.remove(&s.id);
            let (d, id) = (self.clone(), s.id.clone());
            self.act(&s.id, format!("quota {at}"), async move {
                // Échap ferme le choix que Claude Code propose à la limite.
                if let Some(pty) = d.pty(&id) {
                    let _ = pty.write(b"\x1b");
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                d.set_state(&id, SessionState::Running, None).await;
                if let Err(e) = d.send_message(&id, CONTINUE).await {
                    d.hold(&id, format!("Reprise après la limite d'usage : {e}"), false);
                }
            });
            return None;
        }
        Some(at)
    }

    /// `None` : la session ne concerne plus le pilote.
    async fn situation(
        self: &Arc<Self>,
        s: &SessionSummary,
        fiche: &Fiche,
        plan: &Plan,
        config: &BoxConfig,
        state: &PilotState,
    ) -> Option<Situation> {
        use SessionState::*;
        let held = |text: String, can_validate| Some(Situation::Held { text, can_validate });
        let attention = s.attention.clone().unwrap_or_default();
        if lock(&self.pilots.run).busy.contains(&s.id) {
            return Some(Situation::Active);
        }
        let known = lock(&self.pilots.run).held.get(&s.id).cloned();
        let max = config.pilote.essais_par_fiche;
        match s.state {
            Created | Preparing | Running => {
                let mut run = lock(&self.pilots.run);
                run.held.remove(&s.id);
                run.blocked.remove(&s.id);
                Some(Situation::Active)
            }
            PrOpen => Some(Situation::Active),
            NeedsFix => match self.needs_fix(s, max, state.paused) {
                Some((text, v)) => held(text, v),
                None => Some(Situation::Active),
            },
            ReadyToMerge => {
                let waits = self.merge_when_allowed(s, fiche, plan, config, state).await;
                match waits {
                    Some((text, can_validate)) => held(text, can_validate),
                    None => Some(Situation::Active),
                }
            }
            WaitingForUser => {
                if s.pr.is_none() && self.turn_is_over(&attention) {
                    // Déjà lue : la relire toutes les `RETRY_SECS` la cacherait au bureau un instant,
                    // et il prendrait une tâche moins urgente.
                    let read = lock(&self.pilots.run)
                        .blocked
                        .get(&s.id)
                        .is_some_and(|b| b.turn == s.updated_at);
                    if !state.paused && !read {
                        let (d, id, cfg) = (self.clone(), s.id.clone(), config.clone());
                        self.act(&s.id, format!("tour {}", s.updated_at), async move {
                            d.after_turn(&id, &cfg).await;
                        });
                        if lock(&self.pilots.run).busy.contains(&s.id) {
                            return Some(Situation::Active);
                        }
                    }
                    // En pause, la suite attend la reprise : rien à te demander.
                    if state.paused && known.is_none() {
                        return Some(Situation::Active);
                    }
                    let (text, v) = known.unwrap_or((attention, false));
                    return held(text, v);
                }
                if koudmen_agents::is_quota_warning(&attention) {
                    return Some(Situation::Active);
                }
                // Fin de tour avec une PR : le relevé en cours décidera.
                if s.pr.is_some() && koudmen_agents::is_idle_notice(&attention) {
                    return Some(Situation::Active);
                }
                held(attention, false)
            }
            Stopped if super::interrupted(&attention) => {
                if state.paused {
                    return held(attention, false);
                }
                let (d, id, pr) = (self.clone(), s.id.clone(), s.pr.is_some());
                self.act(&s.id, format!("reprise {}", s.updated_at), async move {
                    d.resume_interrupted(&id, pr).await;
                });
                Some(Situation::Active)
            }
            Stopped => held(format!("Session arrêtée : {attention}"), false),
            Done if s.pr.as_ref().is_none_or(|p| !p.merged)
                && fiche.state == FicheState::Running =>
            {
                held("Session terminée sans PR mergée".into(), false)
            }
            Done | Failed => None,
        }
    }

    fn turn_is_over(&self, attention: &str) -> bool {
        attention == koudmen_agents::FICHE_DONE_NOTICE || koudmen_agents::is_idle_notice(attention)
    }

    /// Session coupée par l'arrêt du daemon : reprise, et relance de l'agent s'il travaillait.
    async fn resume_interrupted(self: &Arc<Self>, id: &str, has_pr: bool) {
        if let Ok(s) = self.record(id).map(|r| r.summary)
            && worktree::is_parked(&s.worktree)
        {
            return self.wake_parked(&s).await;
        }
        if let Err(e) = self.resume_session(id, 120, 40).await {
            self.hold(id, format!("Reprise impossible : {e}"), false);
            return;
        }
        if has_pr {
            if let Err(e) = self.refresh_pr(id).await {
                tracing::warn!(%id, "relevé de la PR : {e}");
            }
            return;
        }
        // Il attend la réponse à sa question : lui dire de continuer le ferait trancher seul.
        if let Some((Status::Blocked | Status::AwaitingDecision, _)) =
            self.committed_fiche(id).await
        {
            return;
        }
        let generation = lock(&self.sessions).get(id).map(|e| e.generation);
        if let Some(g) = generation {
            self.type_prompt_when_ready(id, g, CONTINUE).await;
        }
    }

    /// Statut de la fiche dans le dernier commit de la session, et question posée.
    pub(super) async fn committed_fiche(&self, id: &str) -> Option<(Status, Option<String>)> {
        let s = self.record(id).ok()?.summary;
        let fiche = s.fiche.as_deref()?;
        let (path, dir, format) = {
            let plans = lock(&self.plans);
            let c = plans.get(&s.project_id)?;
            let projet = c.config.projet.clone().unwrap_or_default();
            (
                c.plan.fiche(fiche)?.path.clone(),
                projet.fiches,
                projet.format,
            )
        };
        let wt = s.worktree.clone();
        let (path, text) = tokio::task::spawn_blocking(move || {
            koudmen_git::tree::read_file(&wt, "HEAD", &path).map(|t| (path, t))
        })
        .await
        .ok()?
        .ok()?;
        let parsed = koudmen_orchestrator::fiches::parse(&path, &dir, &text, &format)?;
        Some((parsed.status, koudmen_orchestrator::fiches::question(&text)))
    }

    /// L'agent a fini son tour, sans PR : la fiche est faite, bloquée, ou il s'est arrêté court.
    async fn after_turn(self: &Arc<Self>, id: &str, config: &BoxConfig) {
        match self.committed_fiche(id).await {
            Some((Status::Done | Status::Reviewed | Status::Validated, _)) => {
                self.propose(id, config).await
            }
            Some((Status::Blocked | Status::AwaitingDecision, question)) => {
                let text = question.unwrap_or_else(|| "Fiche bloquée, sans question écrite".into());
                let question = Blocked {
                    question: text.clone(),
                    turn: self.record(id).map_or(0, |r| r.summary.updated_at),
                    answered: None,
                };
                lock(&self.pilots.run)
                    .blocked
                    .insert(id.to_owned(), question);
                self.hold(id, text, false);
            }
            _ => {
                self.ask_fix(id, NUDGE, "L'agent s'est arrêté avant la fin")
                    .await
            }
        }
    }

    /// Teste le travail si le projet le demande, puis ouvre la PR.
    async fn propose(self: &Arc<Self>, id: &str, config: &BoxConfig) {
        if let Some(test) = config.pilote.test.clone().filter(|t| !t.trim().is_empty()) {
            // Avec un bac à sable, lancer sur l'hôte du code écrit par l'agent en sortirait.
            if config.sandbox.is_some() {
                tracing::warn!(%id, "[pilote].test ignoré avec un bac à sable : la CI décide");
            } else if let Err(output) = self.run_command(id, &test).await {
                let text = format!(
                    "La commande de vérification du projet (`{test}`) échoue. Corrige et commite, \
                     sans pousser :\n{output}"
                );
                self.ask_fix(id, &text, &format!("`{test}` échoue")).await;
                return;
            }
        }
        match self.open_pr(id).await {
            Ok(_) => {}
            Err(e) if e.contains(super::NOT_COMMITTED) => {
                self.ask_fix(id, UNCOMMITTED, &e).await;
            }
            Err(e) => self.hold(id, format!("PR impossible à ouvrir : {e}"), false),
        }
    }

    /// Redonne la main à l'agent, ou te pose la question quand il a épuisé ses essais.
    async fn ask_fix(self: &Arc<Self>, id: &str, text: &str, why: &str) {
        let Ok(s) = self.record(id).map(|r| r.summary) else {
            return;
        };
        if !self.take_fix(&s).await {
            self.hold(id, format!("{why} (après {} relances)", s.fixes), false);
        } else if let Err(e) = self.tell(id, text).await {
            self.hold(id, format!("{why} ; relance impossible : {e}"), false);
        } else {
            // Un tour se reconnaît à sa seconde de fin : le prochain peut finir dans la même.
            lock(&self.pilots.run).tried.remove(id);
        }
    }

    /// Lance une commande du projet dans le worktree. Erreur : la fin de sa sortie.
    pub(super) async fn run_command(
        &self,
        id: &str,
        command: &str,
    ) -> std::result::Result<(), String> {
        let (wt, env): (PathBuf, Vec<(String, String)>) = lock(&self.sessions)
            .get(id)
            .map(|e| (e.record.summary.worktree.clone(), e.agent_env.clone()))
            .ok_or("session inconnue")?;
        self.journal_add(id, "commande", serde_json::json!({ "text": command }))
            .await;
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c")
            .arg(command)
            .current_dir(wt)
            .env("PATH", pty::agent_path())
            .envs(env)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = match tokio::time::timeout(TEST_TIMEOUT, cmd.output()).await {
            Ok(out) => out.map_err(err)?,
            Err(_) => return Err("délai de 30 minutes dépassé".into()),
        };
        if out.status.success() {
            return Ok(());
        }
        let text = [out.stdout, out.stderr].concat();
        let text = koudmen_agents::strip_ansi(&text);
        let lines: Vec<&str> = text.lines().collect();
        Err(lines[lines.len().saturating_sub(40)..].join("\n"))
    }

    /// PR prête : la merge si rien ne la retient, sinon dit ce qui t'attend.
    async fn merge_when_allowed(
        self: &Arc<Self>,
        s: &SessionSummary,
        fiche: &Fiche,
        plan: &Plan,
        config: &BoxConfig,
        state: &PilotState,
    ) -> Option<(String, bool)> {
        let pr = s.pr.clone()?;
        let mut title = format!("PR #{} prête", pr.number);
        if let Some(tag) = state.versions.get(&fiche.id) {
            title = format!("Version {tag} : PR #{} prête", pr.number);
        }
        let projet = config.projet.clone().unwrap_or_default();
        let validated = pilote::Validated {
            fiches: state.fiches.clone(),
            milestones: state.milestones.clone(),
        };
        if let Some(why) = pilote::hold(fiche, plan, projet.validation, &validated) {
            return Some((format!("{title} : {why}"), true));
        }
        let approved = state.fiches.contains(&fiche.id);
        if !approved {
            if pr.checks == Checks::None
                && (config.pilote.test.is_none() || config.sandbox.is_some())
            {
                return Some((
                    format!("{title}, mais rien ne l'a vérifiée (ni CI, ni `[pilote].test`)"),
                    true,
                ));
            }
            if config.review.is_some() {
                let review = s.review.as_ref().filter(|r| r.head == pr.head);
                match review.map(|r| r.status) {
                    Some(ReviewStatus::Approved) => {}
                    Some(ReviewStatus::Failed) => {
                        let (d, id, head) = (self.clone(), s.id.clone(), pr.head.clone());
                        self.act(&s.id, format!("relecture {head}"), async move {
                            d.spawn_review(&id, &head);
                        });
                        let why = review.map(|r| r.text.clone()).unwrap_or_default();
                        return Some((format!("{title}, relecture en échec : {why}"), true));
                    }
                    _ => return None,
                }
            }
        }
        let check = move |_: &Path, files: &[String]| {
            let f = files.iter().find(|f| pilote::sensitive(f))?;
            (!approved).then(|| format!("elle change `{f}`, qui protège le pilote"))
        };
        let base = plan.source.clone();
        self.merge_ready(s, title, base, projet.fusion, approved, state.paused, check)
    }

    /// Merge une PR prête si `check` (worktree, fichiers changés) n'y trouve rien qui doive
    /// attendre ta validation. Renvoie ce qui la retient.
    #[allow(clippy::too_many_arguments)]
    fn merge_ready(
        self: &Arc<Self>,
        s: &SessionSummary,
        title: String,
        base: String,
        method: koudmen_proto::MergeMethod,
        approved: bool,
        paused: bool,
        check: impl FnOnce(&Path, &[String]) -> Option<String> + Send + 'static,
    ) -> Option<(String, bool)> {
        let pr = s.pr.clone()?;
        if let Some((text, v)) = lock(&self.pilots.run).held.get(&s.id).cloned() {
            // Une erreur de merge se retente ; un fichier sensible attend ta validation.
            if v {
                return Some((text, v));
            }
        }
        if paused {
            return None;
        }
        let (d, id, branch) = (self.clone(), s.id.clone(), self.base_of(s));
        let key = format!("merge {} {} {approved}", pr.head, pr.behind);
        self.act(&s.id, key, async move {
            let wt = match d.record(&id) {
                Ok(r) => r.summary.worktree,
                Err(_) => return,
            };
            // GitHub a pu ramener une base plus récente dans la PR : la nôtre doit la suivre, ou
            // ses fichiers passeraient pour ceux de la branche.
            let dir = wt.clone();
            let _ =
                tokio::task::spawn_blocking(move || koudmen_git::tree::fetch(&dir, &branch)).await;
            let mut checked = d.pr_matches(&wt, &pr.head, &base).await;
            if matches!(checked, Ok((false, _))) {
                // Commits locaux pas encore poussés, ou base ramenée par GitHub dans la PR :
                // le relevé aligne les deux.
                if let Err(e) = d.refresh_pr(&id).await {
                    tracing::warn!(%id, "relevé de la PR : {e}");
                }
                let now = d.record(&id).ok().and_then(|r| r.summary.pr);
                if now.is_none_or(|p| p.head != pr.head) {
                    return; // Autre commit de tête : la CI décide à nouveau.
                }
                checked = d.pr_matches(&wt, &pr.head, &base).await;
            }
            let files = match checked {
                Ok((true, files)) => files,
                Ok((false, _)) => {
                    let text = format!("{title}, mais des commits locaux n'y sont pas encore");
                    return d.hold(&id, text, false);
                }
                Err(e) => return d.hold(&id, format!("{title} : {e}"), false),
            };
            let dir = wt.clone();
            let why = tokio::task::spawn_blocking(move || check(&dir, &files))
                .await
                .unwrap_or_else(|e| Some(e.to_string()));
            if let Some(why) = why {
                return d.hold(&id, format!("{title}, mais {why}"), true);
            }
            if pr.behind {
                let account = d
                    .record(&id)
                    .ok()
                    .and_then(|r| d.gh_account(&r.summary.project_id));
                let updated = tokio::task::spawn_blocking(move || {
                    koudmen_scm::update_branch(
                        &wt,
                        &pty::agent_path(),
                        account.as_deref(),
                        pr.number,
                    )
                })
                .await;
                match updated {
                    Ok(Ok(())) => {
                        d.set_state(
                            &id,
                            SessionState::PrOpen,
                            Some(format!("PR #{} mise à jour avec sa base", pr.number)),
                        )
                        .await
                    }
                    Ok(Err(e)) => {
                        d.hold(&id, format!("{title}, en retard sur sa base : {e}"), false)
                    }
                    Err(e) => d.hold(&id, e.to_string(), false),
                }
                return;
            }
            let _one = d.pilots.merges.lock().await;
            if let Err(e) = d.merge(&id, method, Some(pr.head)).await {
                d.hold(&id, format!("{title}, merge refusé : {e}"), false);
            }
        });
        let run = lock(&self.pilots.run);
        if run.busy.contains(&s.id) {
            return None;
        }
        run.held.get(&s.id).cloned()
    }

    /// Le relevé décrit-il le dernier commit de l'agent ? Et les fichiers que change la branche.
    async fn pr_matches(
        &self,
        worktree: &Path,
        head: &str,
        base: &str,
    ) -> Result<(bool, Vec<String>)> {
        let (dir, head, base) = (worktree.to_owned(), head.to_owned(), base.to_owned());
        tokio::task::spawn_blocking(move || {
            let same = koudmen_git::sync::head(&dir)? == head;
            Ok::<_, std::io::Error>((same, koudmen_git::sync::changed_files(&dir, &base)?))
        })
        .await
        .map_err(err)?
        .map_err(err)
    }

    // ---- Bureau ----

    /// Ce qu'il faut demander au bureau, du plus urgent au moins urgent. Ce qu'il ne peut pas
    /// (ou plus) traiter devient une question pour toi.
    async fn bureau_needs(
        self: &Arc<Self>,
        plan: &Plan,
        config: &BoxConfig,
        // Lu avant `plan` : un bureau absent d'ici a déjà son résultat dans le plan. Relu
        // maintenant, il pourrait avoir fini entre-temps, et sa question reviendrait vers toi.
        state: &PilotState,
        blocked: &[(SessionSummary, &Fiche)],
        questions: &mut Vec<PilotQuestion>,
    ) -> Vec<Need> {
        let caps = &config.pilote;
        let format = config.projet.clone().unwrap_or_default().format;
        let working = state.bureau.as_ref().map(|b| b.need.object());
        let open = state.bureau_today < caps.bureau_par_jour
            && caps.tokens_par_jour.is_none_or(|m| state.tokens_today < m);
        let (mut answers, mut asked) = (Vec::new(), Vec::new());

        // Fiches que la base dit bloquées, ou en attente d'une décision.
        for f in &plan.fiches {
            let status = format.status(&f.status);
            if !matches!(status, Status::Blocked | Status::AwaitingDecision) {
                continue;
            }
            let text = self
                .fiche_text(&plan.project_id, &f.id)
                .await
                .ok()
                .and_then(|t| fiches::question(&t))
                .unwrap_or_else(|| "Fiche en attente, sans question écrite".into());
            if let Some(answer) = state.answers.get(&f.id) {
                let need = Need::Answer {
                    fiche: f.id.clone(),
                    text: answer.clone(),
                };
                if working.as_deref() == Some(&need.object()) {
                    continue;
                }
                if state.tried(&need.object()) < BUREAU_TRIES {
                    answers.push(need);
                    continue;
                }
                self.update_pilot(&plan.project_id, |s| {
                    s.answers.remove(&f.id);
                })
                .await;
            }
            if status == Status::Blocked {
                let branch = f
                    .session_id
                    .as_ref()
                    .and_then(|s| self.record(s).ok())
                    .map(|r| r.summary)
                    .filter(|s| s.state != SessionState::Done)
                    .map(|s| s.branch);
                let need = Need::Blocked {
                    fiche: f.id.clone(),
                    question: text.clone(),
                    branch,
                };
                if working.as_deref() == Some(&need.object()) {
                    continue;
                }
                if open && state.tried(&need.object()) < BUREAU_TRIES {
                    asked.push(need);
                    continue;
                }
            }
            questions.push(PilotQuestion {
                fiche: f.id.clone(),
                text,
                decision: true,
                ..Default::default()
            });
        }

        // Questions écrites par les agents dans leur branche.
        for (s, f) in blocked {
            let question = lock(&self.pilots.run)
                .blocked
                .get(&s.id)
                .map(|b| b.question.clone())
                .unwrap_or_default();
            let mut ask = |text: String| {
                questions.push(PilotQuestion {
                    session_id: Some(s.id.clone()),
                    fiche: f.id.clone(),
                    text,
                    ..Default::default()
                });
            };
            match format.status(&f.status) {
                Status::Blocked | Status::AwaitingDecision => continue, // Traitée plus haut.
                Status::Abandoned => {
                    ask("Fiche abandonnée dans le plan : arrête sa session".into());
                    continue;
                }
                _ => {}
            }
            if self.answered(s, f, plan, config).await {
                if f.missing.iter().any(|m| m.ends_with("(introuvable)")) {
                    ask(format!("Fiche débloquée, mais : {}", f.missing.join(", ")));
                }
                continue;
            }
            let need = Need::Blocked {
                fiche: f.id.clone(),
                question: question.clone(),
                branch: Some(s.branch.clone()),
            };
            if working.as_deref() == Some(&need.object()) {
                continue;
            }
            if open && state.tried(&need.object()) < BUREAU_TRIES {
                asked.push(need);
            } else {
                ask(question);
            }
        }

        let mut needs = answers;
        needs.extend(asked);
        if fiches::stock(&plan.fiches) >= caps.seuil_fiches {
            self.update_pilot(&plan.project_id, |s| {
                s.tries.remove(STOCK);
            })
            .await;
        } else if working.as_deref() != Some(STOCK) && state.nothing != progress(plan) {
            let useful = caps.fiches_par_jour.is_none_or(|m| state.fiches_today < m);
            if state.tried(STOCK) >= BUREAU_TRIES {
                questions.push(PilotQuestion {
                    fiche: PLAN.into(),
                    text: format!(
                        "Le bureau n'a pas ajouté de fiches en {BUREAU_TRIES} essais : regarde \
                         sa dernière session, puis relance le pilote"
                    ),
                    ..Default::default()
                });
            } else if open && useful {
                // Un peu plus que le seuil : sinon il repartirait à chaque fiche.
                needs.push(Need::Stock {
                    ahead: caps.seuil_fiches + 2,
                });
            }
        }
        needs
    }

    /// Lance le bureau s'il est libre. Une erreur est retentée plus tard.
    async fn launch_next_need(self: &Arc<Self>, project_id: &str, need: Need) -> Result<()> {
        let open =
            |s: &SessionSummary| s.project_id == project_id && s.planning && !s.state.is_terminal();
        let target = format!("bureau {project_id}");
        let recent = lock(&self.pilots.run)
            .tried
            .get(&target)
            .filter(|(_, at)| now() < at + RETRY_SECS)
            .map(|(e, _)| e.clone());
        if let Some(e) = recent {
            return Err(e);
        }
        // Une session bureau à toi est ouverte : le pilote attend qu'elle se termine.
        if self.live_count() >= self.max_sessions() || self.sessions().iter().any(open) {
            return Ok(());
        }
        self.launch_bureau(project_id, need).await.map_err(|e| {
            let e = format!("bureau : {e}");
            lock(&self.pilots.run)
                .tried
                .insert(target, (e.clone(), now()));
            e
        })
    }

    async fn launch_bureau(self: &Arc<Self>, project_id: &str, need: Need) -> Result<()> {
        let open =
            |s: &SessionSummary| s.project_id == project_id && s.planning && !s.state.is_terminal();
        if self.sessions().iter().any(open) {
            return Err("Le bureau travaille déjà : réessaie quand il aura fini.".into());
        }
        let fiches = self.plan_of(project_id).map_or(0, |p| p.fiches.len());
        // Noté avant le lancement : les permissions de l'agent en dépendent.
        self.update_pilot(project_id, |s| {
            s.bureau = Some(Bureau {
                session: String::new(),
                need: need.clone(),
                fiches,
            });
        })
        .await;
        let started = self
            .start_planning(project_id, None, Some(&need), 120, 40)
            .await;
        self.update_pilot(project_id, |s| match &started {
            Ok(session) => {
                s.roll(today());
                s.bureau_today += 1;
                *s.tries.entry(need.object()).or_default() += 1;
                if let Some(b) = &mut s.bureau {
                    b.session = session.id.clone();
                }
            }
            Err(_) => s.bureau = None,
        })
        .await;
        let session = started?;
        tracing::info!(project = %project_id, session = %session.id, "pilote : {}", need.title());
        Ok(())
    }

    /// La base a-t-elle changé la fiche depuis que l'agent bloqué en est parti ?
    async fn answered(
        &self,
        s: &SessionSummary,
        f: &Fiche,
        plan: &Plan,
        config: &BoxConfig,
    ) -> bool {
        let format = config.projet.clone().unwrap_or_default().format;
        if !matches!(
            format.status(&f.status),
            Status::Todo | Status::InProgress | Status::Unknown
        ) {
            return false;
        }
        let known = lock(&self.pilots.run)
            .blocked
            .get(&s.id)
            .and_then(|b| b.answered);
        if let Some((at, answered)) = known
            && at == plan.read_at
        {
            return answered;
        }
        let (dir, base, path) = (s.worktree.clone(), plan.source.clone(), f.path.clone());
        let answered = tokio::task::spawn_blocking(move || {
            koudmen_git::sync::changed_in_base(&dir, &base, &path)
        })
        .await
        .is_ok_and(|r| r.unwrap_or(false));
        if let Some(b) = lock(&self.pilots.run).blocked.get_mut(&s.id) {
            b.answered = Some((plan.read_at, answered));
        }
        answered
    }

    /// Amène la réponse du bureau dans la branche de l'agent bloqué, puis le relance.
    fn resume_blocked(self: &Arc<Self>, s: &SessionSummary, f: &Fiche, plan: &Plan) {
        let (d, id, wt) = (self.clone(), s.id.clone(), s.worktree.clone());
        let (base, path) = (plan.source.clone(), f.path.clone());
        self.act(&s.id, format!("réponse {}", plan.read_at), async move {
            let (b, p) = (base.clone(), path.clone());
            let merged = tokio::task::spawn_blocking(move || {
                koudmen_git::sync::merge_base_into(&wt, &b, &p)
            })
            .await
            .map_err(err)
            .and_then(|r| r.map_err(err));
            lock(&d.pilots.run).blocked.remove(&id);
            // Comme pour ta réponse : ses essais d'avant la question ne comptent plus.
            d.set_fixes(&id, 0).await;
            match merged {
                Ok(()) => {
                    let text = format!(
                        "Ta question a sa réponse : ta branche est à jour avec `{base}`. Relis la \
                         fiche `{path}` en entier, puis reprends où tu en étais."
                    );
                    if let Err(e) = d.tell(&id, &text).await {
                        d.hold(
                            &id,
                            format!("Fiche débloquée ; relance impossible : {e}"),
                            false,
                        );
                    }
                }
                Err(e) => {
                    tracing::warn!(%id, "réponse du bureau : {e}");
                    let text = format!(
                        "Ta question a sa réponse dans `{base}`, mais Koudmen n'a pas pu la \
                         fusionner dans ta branche. Commite ton travail en cours, lance `git merge \
                         {base}`, résous les conflits en gardant la version de `{base}` pour la \
                         fiche `{path}`, relis-la en entier, puis reprends où tu en étais."
                    );
                    d.ask_fix(&id, &text, "La réponse du bureau ne s'intègre pas")
                        .await;
                }
            }
        });
    }

    /// Session bureau du projet : celle du pilote, sinon la dernière que tu as lancée.
    fn bureau_session(&self, plan: &Plan, state: &PilotState) -> Option<SessionSummary> {
        let id = match &state.bureau {
            Some(b) => &b.session,
            None => plan.planning_session.as_ref()?,
        };
        self.record(id).ok().map(|r| r.summary)
    }

    /// Fait avancer la session bureau : sa PR, son merge, son bilan. Renvoie si le bureau lancé
    /// par le pilote est occupé, et ce que la session attend de toi.
    async fn bureau_step(
        self: &Arc<Self>,
        project_id: &str,
        plan: &Plan,
        config: &BoxConfig,
        state: &PilotState,
    ) -> (bool, Option<PilotQuestion>) {
        let Some(s) = self.bureau_session(plan, state) else {
            // Aucune, ou session retirée.
            self.update_pilot(project_id, |s| s.bureau = None).await;
            return (false, None);
        };
        let alone = state.bureau.is_some();
        if lock(&self.pilots.run).busy.contains(&s.id) {
            return (alone, None);
        }
        let attention = s.attention.clone().unwrap_or_default();
        let ask = |text: String, can_validate| {
            let q = PilotQuestion {
                session_id: Some(s.id.clone()),
                fiche: PLAN.into(),
                text,
                can_validate,
                decision: false,
            };
            (alone, Some(q))
        };
        let url = s.pr.as_ref().map_or("", |p| p.url.as_str());
        let review = format!("Plan à relire : {url}");
        match s.state {
            SessionState::ReadyToMerge if alone && config.pilote.plan_auto => {
                match self.merge_plan(&s, review, plan, config, state) {
                    Some((text, v)) => ask(text, v),
                    None => (true, None),
                }
            }
            SessionState::ReadyToMerge => ask(review, true),
            SessionState::Created | SessionState::Preparing | SessionState::Running => {
                lock(&self.pilots.run).held.remove(&s.id);
                (alone, None)
            }
            SessionState::NeedsFix => {
                match self.needs_fix(&s, config.pilote.essais_par_fiche, state.paused) {
                    Some((text, v)) => ask(text, v),
                    None => (alone, None),
                }
            }
            SessionState::WaitingForUser if s.pr.is_none() && self.turn_is_over(&attention) => {
                if !state.paused {
                    let (d, id, project) = (self.clone(), s.id.clone(), project_id.to_owned());
                    self.act(&s.id, format!("tour {}", s.updated_at), async move {
                        d.after_bureau_turn(&project, &id, alone).await;
                    });
                    if lock(&self.pilots.run).busy.contains(&s.id) {
                        return (alone, None);
                    }
                }
                let known = lock(&self.pilots.run).held.get(&s.id).cloned();
                if alone && known.is_none() {
                    return (true, None); // Pause, ou bilan de son tour juste terminé.
                }
                ask(
                    known.map_or_else(
                        || "Le bureau attend ta réponse dans sa session".into(),
                        |(text, _)| text,
                    ),
                    false,
                )
            }
            // Fin de tour avec une PR : le relevé en cours décidera.
            SessionState::WaitingForUser
                if s.pr.is_some() && koudmen_agents::is_idle_notice(&attention) =>
            {
                (alone, None)
            }
            SessionState::WaitingForUser => ask(attention, false),
            SessionState::Stopped if alone && super::interrupted(&attention) => {
                if !state.paused {
                    let (d, id, pr) = (self.clone(), s.id.clone(), s.pr.is_some());
                    self.act(&s.id, format!("reprise {}", s.updated_at), async move {
                        d.resume_interrupted(&id, pr).await;
                    });
                }
                (true, None)
            }
            // Mergée : le bilan attend que le plan soit relu avec elle.
            SessionState::Done if alone => {
                let (d, project) = (self.clone(), project_id.to_owned());
                self.act(&format!("bilan {}", s.id), String::new(), async move {
                    let after = d.read_plan(&project, true).await.map(|p| p.fiches.len());
                    d.update_pilot(&project, |s| {
                        let Some(b) = s.bureau.take() else { return };
                        if let Need::Answer { fiche, .. } = &b.need {
                            s.answers.remove(fiche);
                        }
                        if after.is_ok_and(|n| n > b.fiches) {
                            s.tries.remove(STOCK);
                        }
                    })
                    .await;
                });
                (true, None)
            }
            // Arrêtée par toi, ou PR refusée : le pilote n'insiste pas.
            SessionState::Stopped if alone => {
                self.update_pilot(project_id, |s| {
                    let Some(b) = s.bureau.take() else { return };
                    if let Need::Answer { fiche, .. } = &b.need {
                        s.answers.remove(fiche);
                    }
                    s.tries.insert(b.need.object(), BUREAU_TRIES);
                })
                .await;
                (false, None)
            }
            SessionState::Failed if alone => {
                self.update_pilot(project_id, |s| s.bureau = None).await;
                (false, None)
            }
            _ => (alone, None),
        }
    }

    /// Le bureau a fini son tour : ouvre sa PR, ou prend acte qu'il n'a rien écrit.
    async fn after_bureau_turn(self: &Arc<Self>, project_id: &str, id: &str, alone: bool) {
        let e = match self.open_pr(id).await {
            Ok(_) => return,
            Err(e) => e,
        };
        if !alone {
            // Refusée tant que le bureau n'a rien commité : il pose une question.
            tracing::debug!(%id, "PR du plan : {e}");
            return;
        }
        if e.contains(super::NOT_COMMITTED) {
            return self.ask_fix(id, UNCOMMITTED, &e).await;
        }
        if !e.contains(super::NO_COMMIT) {
            return self.hold(id, format!("PR du plan impossible à ouvrir : {e}"), false);
        }
        let now = self.plan_of(project_id).map(|p| progress(&p));
        let mut why = None;
        self.update_pilot(project_id, |s| {
            let Some(b) = s.bureau.take() else { return };
            match &b.need {
                Need::Stock { .. } => {
                    s.nothing = now.unwrap_or_default();
                    s.tries.remove(STOCK);
                    why = Some("Rien à publier pour l'instant");
                }
                Need::Blocked { .. } => why = Some("Question laissée sans réponse"),
                // Ta demande est restée sans effet : la session t'attend, ouverte.
                Need::Answer { fiche, .. } => {
                    s.answers.remove(fiche);
                }
                Need::Correct { .. } => {}
            }
        })
        .await;
        if let Some(why) = why
            && let Err(e) = self.stop_session(id, why).await
        {
            tracing::warn!(%id, "arrêt du bureau : {e}");
        }
    }

    /// PR « Plan » du bureau lancé par le pilote : mergée si la CI est verte, qu'elle ne touche
    /// que ce que le bureau peut écrire et n'affaiblit aucun garde-fou.
    fn merge_plan(
        self: &Arc<Self>,
        s: &SessionSummary,
        title: String,
        plan: &Plan,
        config: &BoxConfig,
        state: &PilotState,
    ) -> Option<(String, bool)> {
        let pr = s.pr.clone()?;
        if pr.checks == Checks::None {
            return Some((format!("{title} (aucune CI ne l'a vérifiée)"), true));
        }
        if config.review.is_some() {
            let review = s.review.as_ref().filter(|r| r.head == pr.head);
            match review.map(|r| r.status) {
                Some(ReviewStatus::Approved) => {}
                Some(ReviewStatus::Failed) => {
                    return Some((format!("{title} (relecture en échec)"), true));
                }
                _ => return None,
            }
        }
        let projet = config.projet.clone().unwrap_or_default();
        let (base, method) = (plan.source.clone(), projet.fusion);
        let check = move |dir: &Path, files: &[String]| {
            let allowed = || {
                [projet.plan.as_str(), projet.fiches.as_str()]
                    .into_iter()
                    .chain(projet.chemins_bureau.iter().map(String::as_str))
            };
            if let Some(f) = files.iter().find(|f| !fiches::bureau_writes(f, allowed())) {
                return Some(format!("elle change `{f}`, hors du plan et des fiches"));
            }
            let read = |rev: &str| koudmen_git::tree::read_files(dir, rev, &projet.fiches, ".md");
            let both = koudmen_git::sync::merge_base(dir, &base)
                .and_then(|from| Ok((read(&from)?, read("HEAD")?)));
            match both {
                Ok((before, after)) => {
                    fiches::weakened(&before, &after, &projet.fiches, &projet.format)
                }
                Err(e) => Some(format!("ses fiches sont illisibles : {e}")),
            }
        };
        let source = plan.source.clone();
        self.merge_ready(s, title, source, method, false, state.paused, check)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_is_the_next_occurrence() {
        let at = |s: &str| {
            let t = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").expect("date");
            Local.from_local_datetime(&t).earliest().expect("locale")
        };
        // Mardi 22 décembre 2026, 15 h.
        let from = at("2026-12-22 15:00");
        let r = |day, hour| {
            let reset = Reset {
                day,
                hour,
                minute: 0,
            };
            reset_time(reset, from).expect("reprise") as i64
        };
        assert_eq!(r(ResetDay::Next, 17), at("2026-12-22 17:00").timestamp());
        assert_eq!(r(ResetDay::Next, 3), at("2026-12-23 03:00").timestamp());
        assert_eq!(
            r(ResetDay::Weekday(0), 9),
            at("2026-12-28 09:00").timestamp()
        );
        assert_eq!(
            r(ResetDay::Weekday(1), 9),
            at("2026-12-29 09:00").timestamp()
        );
        assert_eq!(
            r(ResetDay::Date(1, 2), 9),
            at("2027-01-02 09:00").timestamp()
        );
        let bad = Reset {
            day: ResetDay::Date(2, 30),
            hour: 1,
            minute: 0,
        };
        assert_eq!(reset_time(bad, from), None);
    }

    #[test]
    fn counters_restart_each_day() {
        let mut s = PilotState {
            day: "2026-12-21".into(),
            fiches_today: 4,
            tokens_today: 9,
            ..Default::default()
        };
        s.roll("2026-12-22".into());
        assert_eq!((s.fiches_today, s.tokens_today), (0, 0));
        s.fiches_today = 1;
        s.roll("2026-12-22".into());
        assert_eq!(s.fiches_today, 1);
        // Un état d'une version plus ancienne se relit avec ses valeurs par défaut.
        assert!(serde_json::from_str::<PilotState>("{\"on\":true}").is_ok_and(|s| s.on));
    }
}
