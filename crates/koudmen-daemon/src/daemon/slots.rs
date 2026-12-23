//! Worktrees fixes (`[worktrees].fixes`) : un par acteur, à côté du dépôt (`<dépôt>-atelier`,
//! `<dépôt>-bureau`, `<dépôt>-atelier-<nom>`), réutilisé d'une session à l'autre et jamais supprimé.
//! Une session qui attend la CI ou ta validation laisse la place : elle est mise de côté dans un worktree ordinaire, sans
//! agent, et revient dans le sien si l'agent doit y retravailler (Claude Code ne reprend une
//! conversation que depuis le dossier où elle a commencé).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use koudmen_agents::TURN_NOTICE;
use koudmen_box::config::Worktrees;
use koudmen_git::worktree;
use koudmen_proto::{FREE_PROJECT, ReviewStatus, SessionState, SessionSummary};

use super::{Daemon, PR_CHECK, Result, err};
use crate::pty::lock;

impl Daemon {
    /// `[worktrees]` de la branche de base : un agent ne peut pas le changer.
    pub(super) async fn worktree_config(&self, project_id: &str) -> Worktrees {
        if project_id == FREE_PROJECT {
            return Worktrees::default();
        }
        if let Err(e) = self.read_plan_or_cached(project_id, false).await {
            tracing::warn!(project = %project_id, "koudmen.toml : {e}");
        }
        self.base_config(project_id).unwrap_or_default().worktrees
    }

    /// Worktree fixe des sessions bureau (`planning`) ou de fiche du projet, dans l'atelier `named`.
    pub(super) fn slot(
        &self,
        project_id: &str,
        planning: bool,
        named: Option<&str>,
    ) -> Result<PathBuf> {
        let repo = self
            .projects()
            .into_iter()
            .find(|p| p.id == project_id)
            .ok_or_else(|| format!("projet inconnu : {project_id}"))?
            .path;
        let actor = match named {
            _ if planning => "bureau".to_owned(),
            Some(name) => format!("atelier-{name}"),
            None => "atelier".to_owned(),
        };
        worktree::fixed_path(&repo, &actor).map_err(err)
    }

    /// Worktree où travaille l'agent de la session, même mise de côté.
    pub(super) fn home(&self, s: &SessionSummary) -> Result<PathBuf> {
        match worktree::parked_from(&s.worktree) {
            Some(from) => {
                let named = Some(from).filter(|f| !f.is_empty());
                self.slot(&s.project_id, s.planning, named)
            }
            None => Ok(s.worktree.clone()),
        }
    }

    /// PR en CI, plus rien à faire pour l'agent : s'il faut corriger, il reviendra.
    fn in_ci(&self, s: &SessionSummary) -> bool {
        s.state == SessionState::PrOpen
            && s.pr.is_some()
            // Un relevé en cours pousse les commits, et le relecteur lit ce dossier.
            && s.attention.as_deref() != Some(PR_CHECK)
            && s.review
                .as_ref()
                .is_none_or(|r| r.status != ReviewStatus::Running)
    }

    fn occupant(&self, slot: &Path, except: &str) -> Option<SessionSummary> {
        self.sessions()
            .into_iter()
            .find(|s| s.worktree == slot && s.state != SessionState::Done && s.id != except)
    }

    /// Le worktree fixe peut-il accueillir une autre session que `except` ?
    pub(super) async fn slot_ready(&self, slot: &Path, except: &str) -> Result<()> {
        let occupant = self.occupant(slot, except);
        let busy = |s: &SessionSummary| {
            format!(
                "Le worktree {} est occupé par la session {}.",
                slot.display(),
                s.id
            )
        };
        let mut pushed = None;
        if let Some(s) = &occupant {
            let ci = self.in_ci(s);
            if self.is_busy(&s.id) || !(s.state.is_terminal() || self.waits_for_you(s) || ci) {
                return Err(busy(s));
            }
            // En CI, elle ne part qu'une fois tous ses commits sur GitHub.
            pushed = s.pr.as_ref().filter(|_| ci).map(|p| p.head.clone());
        }
        let dir = slot.to_owned();
        let (clean, head) = tokio::task::spawn_blocking(move || {
            (worktree::ensure_clean(&dir), koudmen_git::sync::head(&dir))
        })
        .await
        .map_err(err)?;
        if let (Some(s), Some(pushed)) = (&occupant, pushed)
            && head.ok() != Some(pushed)
        {
            return Err(busy(s));
        }
        clean.map_err(|e| match occupant {
            // Rien à faire pour toi : ce brouillon attend la suite de sa propre session.
            Some(s) => format!(
                "La session {} garde la place : son travail n'est pas commité.",
                s.id
            ),
            None => err(e),
        })
    }

    /// Met de côté la session qui occupe le worktree fixe, si elle n'y travaille plus.
    /// `pilots.slots` doit être pris.
    pub(super) async fn free_slot(&self, slot: &Path, except: &str) -> Result<()> {
        self.slot_ready(slot, except).await?;
        let Some(s) = self.occupant(slot, except) else {
            return Ok(());
        };
        let repo = self.project(&s.project_id).await?.path;
        self.kill_shells(&s.id);
        // L'agent n'a plus de dossier où travailler : sa conversation reprendra à son retour.
        let pty = lock(&self.sessions).get_mut(&s.id).and_then(|e| {
            e.generation = 0; // Sa fin ne change pas l'état de la session.
            e.pty.take()
        });
        if let Some(pty) = pty {
            pty.kill();
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let (dir, branch, id) = (slot.to_owned(), s.branch.clone(), s.id.clone());
        let parked = tokio::task::spawn_blocking(move || worktree::park(&repo, &dir, &branch, &id))
            .await
            .map_err(err)?;
        match parked {
            Ok(path) => {
                self.moved(
                    &s.id,
                    path,
                    "Mise de côté : son worktree sert à une autre session",
                )
                .await
            }
            Err(e) => {
                let why = format!("Agent arrêté pour laisser la place, mais : {e}");
                self.set_state(&s.id, SessionState::Stopped, Some(why.clone()))
                    .await;
                Err(why)
            }
        }
    }

    async fn moved(&self, id: &str, path: PathBuf, why: &str) -> Result<()> {
        self.store.update_worktree(id, &path).await.map_err(err)?;
        if let Some(e) = lock(&self.sessions).get_mut(id) {
            e.record.summary.worktree = path;
        }
        self.journal_add(id, "worktree", serde_json::json!({ "text": why }))
            .await;
        self.publish_session(id);
        Ok(())
    }

    /// Ramène une session mise de côté dans le worktree fixe où sa conversation a commencé.
    pub(super) async fn bring_back(&self, id: &str) -> Result<()> {
        let s = self.record(id)?.summary;
        if !worktree::is_parked(&s.worktree) {
            return Ok(());
        }
        let _one = self.pilots.slots.lock().await;
        let slot = self.home(&s)?;
        self.free_slot(&slot, id).await?;
        self.kill_shells(id);
        let repo = self.project(&s.project_id).await?.path;
        let (dir, parked, branch) = (slot.clone(), s.worktree.clone(), s.branch.clone());
        tokio::task::spawn_blocking(move || worktree::unpark(&repo, &parked, &dir, &branch))
            .await
            .map_err(err)?
            .map_err(err)?;
        self.moved(id, slot, "De retour dans son worktree").await
    }

    /// Un message peut-il atteindre l'agent ? Mis de côté, il lui faut son worktree libre.
    pub(super) async fn reachable(&self, s: &SessionSummary) -> Result<()> {
        if s.state.is_terminal() || !worktree::is_parked(&s.worktree) {
            return Ok(());
        }
        self.check_capacity()?;
        self.slot_ready(&self.home(s)?, &s.id).await
    }

    /// Écrit à l'agent, après l'avoir ramené dans son worktree s'il était mis de côté.
    pub(super) async fn tell(self: &Arc<Self>, id: &str, text: &str) -> Result<()> {
        let s = self.record(id)?.summary;
        if s.state.is_terminal() || !worktree::is_parked(&s.worktree) {
            return self.send_message(id, text).await;
        }
        self.reachable(&s).await?;
        // Le pilote n'y touche pas tant que la consigne n'est pas partie.
        let owned = self.set_busy(id);
        let back = async {
            self.bring_back(id).await?;
            let why = Some("De retour dans son worktree".to_owned());
            self.set_state(id, SessionState::Stopped, why).await;
            self.resume_session(id, 120, 40).await
        }
        .await;
        if let Err(e) = back {
            if owned {
                self.clear_busy(id);
            }
            return Err(e);
        }
        let (d, id, text) = (self.clone(), id.to_owned(), text.to_owned());
        let typed = tokio::spawn(async move {
            let launched = loop {
                let known = lock(&d.sessions)
                    .get(&id)
                    .map(|e| (e.record.summary.state, e.generation));
                match known {
                    Some((SessionState::Preparing, _)) => {
                        tokio::time::sleep(Duration::from_millis(500)).await
                    }
                    Some((_, generation)) => break Some(generation),
                    None => break None,
                }
            };
            if let Some(generation) = launched {
                d.type_prompt_when_ready(&id, generation, &text).await;
            }
            if owned {
                d.clear_busy(&id);
            }
        });
        // Appelé par le pilote, qui tient déjà la session : il la garde jusqu'au bout.
        if !owned {
            typed.await.map_err(err)?;
        }
        Ok(())
    }

    /// Au redémarrage du daemon, une session mise de côté n'a pas d'agent à relancer : sa PR est
    /// suivie de nouveau, ou sa question reposée.
    pub(super) async fn wake_parked(self: &Arc<Self>, s: &SessionSummary) {
        self.set_state(&s.id, SessionState::Running, None).await;
        if s.pr.is_none() {
            let why = Some(TURN_NOTICE.to_owned());
            return self
                .set_state(&s.id, SessionState::WaitingForUser, why)
                .await;
        }
        let why = Some(PR_CHECK.to_owned());
        self.set_state(&s.id, SessionState::PrOpen, why).await;
        if let Err(e) = self.refresh_pr(&s.id).await {
            tracing::warn!(id = %s.id, "relevé de la PR : {e}");
        }
    }
}
