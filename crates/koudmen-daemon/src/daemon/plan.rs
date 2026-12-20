//! Mode projet (1.6, « Bureau ») : plan et fiches lus dans la branche de base du dépôt, sessions
//! lancées sur une fiche, session bureau qui écrit plan et fiches.
//!
//! Le dépôt est la source de vérité du plan : les fiches sont relues au démarrage, à la demande
//! (`ListFiches { refresh }`) et après chaque merge. La base du daemon ne garde que le lien
//! entre une session et sa fiche.

use std::collections::HashMap;
use std::sync::Arc;

use koudmen_box::config::Projet;
use koudmen_git::tree;
use koudmen_orchestrator::fiches::{self, BureauContext, Link};
use koudmen_proto::{Event, FREE_PROJECT, Fiche, FicheState, Plan, SessionSummary};

use super::{AgentChoice, Daemon, Extra, Result, err};
use crate::pty::{lock, now};

/// Dernière lecture du plan d'un projet : de quoi recalculer les états sans relire le dépôt.
pub(super) struct PlanCache {
    plan: Plan,
    files: Vec<(String, String)>,
    projet: Projet,
    /// `[projet]` déclaré dans `koudmen.toml`.
    declared: bool,
}

pub(super) type Plans = std::sync::Mutex<HashMap<String, PlanCache>>;

/// Le plan mérite d'être montré : des fiches, un `[projet]` déclaré, ou une session bureau.
fn visible(c: &PlanCache) -> bool {
    c.declared || !c.plan.fiches.is_empty() || c.plan.planning_session.is_some()
}

/// Titre de carte : les titres de fiche d'app-erp font souvent plusieurs lignes. Coupé au
/// dernier mot qui tient dans `max` caractères.
fn short_title(title: &str, max: usize) -> String {
    if title.chars().count() <= max {
        return title.to_owned();
    }
    let cut: String = title.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end_matches([' ', ',', ';', '-', '(']))
}

fn state_name(s: FicheState) -> &'static str {
    match s {
        FicheState::Draft => "brouillon",
        FicheState::Waiting => "en attente de ses dépendances",
        FicheState::Ready => "prête",
        FicheState::Running => "en cours",
        FicheState::Blocked => "bloquée",
        FicheState::ToValidate => "à valider",
        FicheState::Done => "faite",
        FicheState::Abandoned => "abandonnée",
    }
}

impl Daemon {
    /// Plans à montrer (projets qui ont des fiches ou un `[projet]`).
    pub fn plans(&self) -> Vec<Plan> {
        let mut plans: Vec<Plan> = lock(&self.plans)
            .values()
            .filter(|c| visible(c))
            .map(|c| c.plan.clone())
            .collect();
        plans.sort_by(|a, b| a.project_id.cmp(&b.project_id));
        plans
    }

    /// Sessions du projet liées au plan, de la plus ancienne à la plus récente.
    fn plan_links(&self, project_id: &str) -> (Vec<Link>, Option<String>) {
        let mut sessions: Vec<SessionSummary> = self
            .sessions()
            .into_iter()
            .filter(|s| s.project_id == project_id)
            .collect();
        sessions.sort_by_key(|s| s.started_at);
        let links = sessions
            .iter()
            .filter_map(|s| {
                Some(Link {
                    fiche: s.fiche.clone()?,
                    session: s.id.clone(),
                    state: s.state,
                })
            })
            .collect();
        let planning = sessions
            .iter()
            .rev()
            .find(|s| s.planning)
            .map(|s| s.id.clone());
        (links, planning)
    }

    fn compute(&self, project_id: &str, c: &mut PlanCache) {
        let (links, planning) = self.plan_links(project_id);
        let built = fiches::build(&c.files, &c.projet.fiches, &c.projet.format, &links);
        c.plan.fiches = built.fiches;
        c.plan.milestones = built.milestones;
        c.plan.warnings = built.warnings;
        c.plan.planning_session = planning;
    }

    /// Recalcule les états après un changement de session, sans relire le dépôt.
    pub(super) fn rebuild_plan(&self, project_id: &str) {
        let Some(mut cache) = lock(&self.plans).remove(project_id) else {
            return;
        };
        let before = cache.plan.clone();
        self.compute(project_id, &mut cache);
        let (changed, show) = (cache.plan != before, visible(&cache));
        let plan = cache.plan.clone();
        lock(&self.plans).insert(project_id.to_owned(), cache);
        if changed && show {
            self.publish(Event::Plan {
                plan: Box::new(plan),
            });
        }
    }

    /// Relit le plan dans la branche de base (rapatriée d'abord avec `fetch`) et le publie.
    pub async fn read_plan(&self, project_id: &str, fetch: bool) -> Result<Plan> {
        if project_id == FREE_PROJECT {
            return Err("Le mode projet demande un dépôt Git : choisis un projet.".into());
        }
        let project = self.project(project_id).await?;
        let (repo, base) = (project.path.clone(), project.base_branch.clone());
        let read = tokio::task::spawn_blocking(move || {
            let mut warnings = Vec::new();
            if fetch && let Err(e) = tree::fetch(&repo, &base) {
                warnings.push(format!("branche {base} non rapatriée : {e}"));
            }
            let rev = tree::base_ref(&repo, &base);
            let (projet, declared) = match tree::read_file(&repo, &rev, "koudmen.toml") {
                Ok(text) => match koudmen_box::config::parse(&text) {
                    Ok(c) => (c.projet.clone().unwrap_or_default(), c.projet.is_some()),
                    Err(e) => {
                        warnings.push(e);
                        (Projet::default(), false)
                    }
                },
                Err(_) => (Projet::default(), false),
            };
            let files = tree::read_files(&repo, &rev, &projet.fiches, ".md");
            (rev, projet, declared, files, warnings)
        })
        .await
        .map_err(err)?;
        let (rev, projet, declared, files, warnings) = read;
        let (files, error) = match files {
            Ok(f) => (f, None),
            Err(e) => (Vec::new(), Some(format!("lecture de {rev} : {e}"))),
        };
        let mut cache = PlanCache {
            plan: Plan {
                project_id: project_id.to_owned(),
                dir: projet.fiches.clone(),
                source: rev,
                error,
                read_at: now(),
                ..Default::default()
            },
            files,
            projet,
            declared,
        };
        self.compute(project_id, &mut cache);
        cache.plan.warnings.splice(0..0, warnings);
        let (plan, show) = (cache.plan.clone(), visible(&cache));
        lock(&self.plans).insert(project_id.to_owned(), cache);
        if show {
            self.publish(Event::Plan {
                plan: Box::new(plan.clone()),
            });
        }
        Ok(plan)
    }

    /// Lit les plans de tous les projets, en tâche de fond (au démarrage).
    pub fn load_plans(self: &Arc<Self>) {
        let d = self.clone();
        tokio::spawn(async move {
            for p in d.projects() {
                if let Err(e) = d.read_plan(&p.id, false).await {
                    tracing::warn!(project = %p.id, "lecture du plan : {e}");
                }
            }
        });
    }

    /// Plan du projet : relu (et rapatrié) avec `refresh`, sinon celui du cache.
    pub async fn read_plan_or_cached(&self, project_id: &str, refresh: bool) -> Result<Plan> {
        if refresh {
            self.read_plan(project_id, true).await
        } else {
            self.plan_cached(project_id).await
        }
    }

    /// Plan en cache, sinon lu dans le dépôt.
    async fn plan_cached(&self, project_id: &str) -> Result<Plan> {
        if let Some(c) = lock(&self.plans).get(project_id) {
            return Ok(c.plan.clone());
        }
        self.read_plan(project_id, false).await
    }

    /// La session porte une fiche que l'agent a passée à « faite » (ou plus) dans un commit de
    /// sa branche : le travail est prêt pour une PR.
    pub(super) async fn fiche_committed(&self, session_id: &str) -> bool {
        let Ok(s) = self.record(session_id).map(|r| r.summary) else {
            return false;
        };
        let (Some(id), None) = (s.fiche.as_deref(), s.pr.as_ref()) else {
            return false;
        };
        let found = lock(&self.plans).get(&s.project_id).and_then(|c| {
            let path = c.plan.fiche(id)?.path.clone();
            Some((path, c.projet.fiches.clone(), c.projet.format.clone()))
        });
        let Some((path, dir, format)) = found else {
            return false;
        };
        let wt = s.worktree.clone();
        let text = tokio::task::spawn_blocking(move || {
            tree::read_file(&wt, "HEAD", &path).map(|t| (path, t))
        })
        .await;
        let Ok(Ok((path, text))) = text else {
            return false;
        };
        fiches::parse(&path, &dir, &text, &format).is_some_and(|p| {
            matches!(
                p.status,
                fiches::Status::Done | fiches::Status::Reviewed | fiches::Status::Validated
            )
        })
    }

    /// Texte d'une fiche, tel que lu dans la branche de base.
    pub async fn fiche_text(&self, project_id: &str, id: &str) -> Result<String> {
        self.plan_cached(project_id).await?;
        let plans = lock(&self.plans);
        let c = plans
            .get(project_id)
            .ok_or_else(|| format!("projet inconnu : {project_id}"))?;
        let path = &c
            .plan
            .fiche(id)
            .ok_or_else(|| format!("fiche inconnue : {id}"))?
            .path;
        c.files
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, t)| t.clone())
            .ok_or_else(|| format!("fiche illisible : {path}"))
    }

    /// Lance une session sur une fiche prête.
    pub async fn start_fiche(
        self: &Arc<Self>,
        project_id: &str,
        id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        let plan = self.plan_cached(project_id).await?;
        let fiche: Fiche = plan
            .fiche(id)
            .cloned()
            .ok_or_else(|| format!("fiche inconnue : {id}"))?;
        if fiche.state != FicheState::Ready {
            let why = if fiche.missing.is_empty() {
                String::new()
            } else {
                format!(" ; dépendances : {}", fiche.missing.join(", "))
            };
            return Err(format!(
                "La fiche {id} n'est pas prête : elle est {}{why}.",
                state_name(fiche.state)
            ));
        }
        let project = self.project(project_id).await?;
        let extra = Extra {
            start: (plan.source != project.base_branch).then(|| plan.source.clone()),
            fiche: Some(fiche.id.clone()),
            planning: false,
        };
        let title = format!("{} {}", fiche.id, short_title(&fiche.title, 60));
        let choice = AgentChoice {
            agent: fiche.agent.clone(),
            model: fiche.model.clone(),
            effort: fiche.effort.clone(),
        };
        let prompt = fiches::fiche_prompt(&fiche);
        let s = self
            .create_session_with(
                project_id,
                &title,
                Some(prompt),
                None,
                choice,
                extra,
                cols,
                rows,
            )
            .await?;
        self.rebuild_plan(project_id);
        Ok(s)
    }

    /// Nouveau projet depuis un dossier : dépôt créé, ajouté, puis session bureau si demandé.
    pub async fn new_project(
        self: &Arc<Self>,
        name: &str,
        source: std::path::PathBuf,
        parent: Option<std::path::PathBuf>,
        github: bool,
        plan: bool,
    ) -> Result<koudmen_proto::Project> {
        let name = name.trim().to_owned();
        let valid = !name.is_empty()
            && !name.starts_with('.')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !valid {
            return Err(format!(
                "nom de projet invalide « {name} » : lettres, chiffres, - _ . seulement"
            ));
        }
        let parent = parent
            .or_else(|| source.parent().map(std::path::Path::to_path_buf))
            .ok_or("dossier parent introuvable : précise-le")?;
        let dest = parent.join(&name);
        let (src, d, n) = (source.clone(), dest.clone(), name.clone());
        tokio::task::spawn_blocking(move || koudmen_git::init::create_project(&src, &d, &n))
            .await
            .map_err(err)?
            .map_err(err)?;
        let mut warning = None;
        if github {
            // Dépôt privé, créé et poussé avec les identifiants de `gh` (aucun jeton manipulé).
            let out = tokio::process::Command::new("gh")
                .args(["repo", "create", &name, "--private", "--source"])
                .arg(&dest)
                .args(["--remote", "origin", "--push"])
                .current_dir(&dest)
                .output()
                .await;
            warning = match out {
                Ok(o) if o.status.success() => None,
                Ok(o) => Some(String::from_utf8_lossy(&o.stderr).trim().to_owned()),
                Err(e) => Some(e.to_string()),
            };
        }
        let project = self.add_project(dest.clone()).await?;
        if let Some(w) = warning {
            return Err(format!(
                "Projet créé dans {} et ajouté, mais pas sur GitHub (gh repo create : {w}).",
                dest.display()
            ));
        }
        if plan && let Err(e) = self.start_planning(&project.id, None, 120, 40).await {
            tracing::warn!(id = %project.id, "session bureau : {e}");
        }
        Ok(project)
    }

    /// Lance la session bureau du projet (une seule à la fois).
    pub async fn start_planning(
        self: &Arc<Self>,
        project_id: &str,
        note: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        let plan = self.plan_cached(project_id).await?;
        if let Some(running) = self
            .sessions()
            .into_iter()
            .find(|s| s.project_id == project_id && s.planning && !s.state.is_terminal())
        {
            return Err(format!(
                "La session bureau « {} » est déjà ouverte : reprends-la.",
                running.id
            ));
        }
        let project = self.project(project_id).await?;
        let projet = lock(&self.plans)
            .get(project_id)
            .map(|c| c.projet.clone())
            .unwrap_or_default();
        // Sources absentes du dépôt (valeurs par défaut sans `koudmen.toml`) : la consigne
        // renvoie alors à la documentation du dépôt.
        let sources: Vec<String> = projet
            .sources
            .iter()
            .filter(|s| project.path.join(s).exists())
            .cloned()
            .collect();
        let prompt = fiches::bureau_prompt(&BureauContext {
            sources: &sources,
            plan: &projet.plan,
            dir: &projet.fiches,
            existing: &plan.fiches,
            note: note.as_deref(),
        });
        // Le plus fort des modèles de Claude Code, sauf réglage ; un autre agent garde le sien.
        let model = projet
            .modele_bureau
            .clone()
            .or_else(|| (project.agent == "claude").then(|| "opus".to_owned()));
        let extra = Extra {
            start: (plan.source != project.base_branch).then(|| plan.source.clone()),
            fiche: None,
            planning: true,
        };
        let choice = AgentChoice {
            agent: None,
            model,
            effort: None,
        };
        let s = self
            .create_session_with(
                project_id,
                "Plan",
                Some(prompt),
                None,
                choice,
                extra,
                cols,
                rows,
            )
            .await?;
        self.rebuild_plan(project_id);
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::short_title;

    #[test]
    fn titles_are_cut_on_a_word() {
        assert_eq!(short_title("Court", 60), "Court");
        assert_eq!(
            short_title(
                "Contrat et API - fenêtre de ré-authentification publiée",
                30
            ),
            "Contrat et API - fenêtre de…"
        );
    }
}
