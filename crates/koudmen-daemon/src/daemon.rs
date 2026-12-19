//! État du daemon : projets, sessions et leurs agents, persistance, événements poussés.
//!
//! Le daemon est la seule source de vérité. Tout changement d'état passe par
//! [`Daemon::set_state`], qui l'enregistre dans `koudmen-store` et le pousse aux abonnés.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use koudmen_agents::{
    AgentAdapter, Generic, LaunchContext, adapter_for, hook_transition, shell_quote,
};
use koudmen_proto::{Event, Project, SessionState, SessionSummary};
use koudmen_store::{SessionRecord, Store};
use tokio::sync::broadcast;

use crate::pty::{self, Pty, lock, now};
use crate::worktree;

pub type Result<T> = std::result::Result<T, String>;

/// Inactivité au-delà de laquelle un agent sans hooks est considéré en attente.
pub const IDLE_SECS: u64 = 30;

pub struct Config {
    pub addr: String,
    pub max_sessions: usize,
    /// Commande imposée à toutes les sessions (`koudmend -- bash`), pour les tests et démos.
    pub agent_override: Option<(String, Vec<String>)>,
}

struct Entry {
    record: SessionRecord,
    pty: Option<Arc<Pty>>,
    /// Distingue les lancements successifs : la fin d'un ancien agent est ignorée.
    generation: u64,
    reports_state: bool,
}

pub struct Daemon {
    store: Store,
    config: Config,
    projects: Mutex<Vec<Project>>,
    sessions: Mutex<BTreeMap<String, Entry>>,
    events: broadcast::Sender<Event>,
    generations: AtomicU64,
    /// Binaire `koudmend` appelé par les hooks des agents.
    exe: PathBuf,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Transition due à l'inactivité d'un agent sans hooks, s'il y en a une.
pub fn idle_transition(
    state: SessionState,
    idle_secs: u64,
) -> Option<(SessionState, Option<String>)> {
    match state {
        SessionState::Running if idle_secs >= IDLE_SECS => Some((
            SessionState::WaitingForUser,
            Some(format!("Aucune sortie depuis {IDLE_SECS} s")),
        )),
        SessionState::WaitingForUser if idle_secs < 2 => Some((SessionState::Running, None)),
        _ => None,
    }
}

impl Daemon {
    /// Ouvre la base ; les sessions qui tournaient au dernier arrêt passent en « Arrêtée ».
    pub async fn open(store: Store, config: Config) -> Result<Arc<Self>> {
        let projects = store.projects().await.map_err(err)?;
        let mut sessions = BTreeMap::new();
        for mut record in store.sessions().await.map_err(err)? {
            if !record.summary.state.is_terminal() {
                let why = "Interrompue : koudmend s'est arrêté. Reprends-la.";
                record.summary.state = SessionState::Stopped;
                record.summary.attention = Some(why.into());
                record.summary.updated_at = now();
                store
                    .update_state(&record.summary.id, SessionState::Stopped, Some(why), now())
                    .await
                    .map_err(err)?;
            }
            let reports_state = adapter_for(&record.summary.agent).reports_state();
            sessions.insert(
                record.summary.id.clone(),
                Entry {
                    record,
                    pty: None,
                    generation: 0,
                    reports_state,
                },
            );
        }
        let exe = std::env::current_exe().map_err(err)?;
        Ok(Arc::new(Self {
            store,
            config,
            projects: Mutex::new(projects),
            sessions: Mutex::new(sessions),
            events: broadcast::channel(256).0,
            generations: AtomicU64::new(1),
            exe,
        }))
    }

    pub fn max_sessions(&self) -> usize {
        self.config.max_sessions
    }

    pub fn projects(&self) -> Vec<Project> {
        lock(&self.projects).clone()
    }

    pub fn sessions(&self) -> Vec<SessionSummary> {
        lock(&self.sessions)
            .values()
            .map(|e| e.record.summary.clone())
            .collect()
    }

    /// L'état complet, puis les changements.
    pub fn subscribe(&self) -> (Event, broadcast::Receiver<Event>) {
        // Abonnement avant l'instantané : aucun changement ne passe entre les deux.
        let rx = self.events.subscribe();
        let snapshot = Event::Snapshot {
            projects: self.projects(),
            sessions: self.sessions(),
        };
        (snapshot, rx)
    }

    fn publish(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub fn pty(&self, id: &str) -> Option<Arc<Pty>> {
        lock(&self.sessions).get(id).and_then(|e| e.pty.clone())
    }

    fn live_count(&self) -> usize {
        lock(&self.sessions)
            .values()
            .filter(|e| !e.record.summary.state.is_terminal())
            .count()
    }

    fn check_capacity(&self) -> Result<()> {
        let max = self.config.max_sessions;
        if self.live_count() >= max {
            return Err(format!(
                "{max} sessions actives au maximum : arrête ou termine une session d'abord \
                 (koudmend --max-sessions N pour changer la limite)."
            ));
        }
        Ok(())
    }

    fn adapter(&self, agent: &str) -> Box<dyn AgentAdapter> {
        match &self.config.agent_override {
            Some((program, args)) => Box::new(Generic {
                program: program.clone(),
                args: args.clone(),
            }),
            None => adapter_for(agent),
        }
    }

    // ---- Projets ----

    pub async fn add_project(&self, path: PathBuf) -> Result<Project> {
        let root = tokio::task::spawn_blocking(move || worktree::toplevel(&path))
            .await
            .map_err(err)?
            .map_err(|e| format!("pas un dépôt Git : {e}"))?;
        let root = root.canonicalize().unwrap_or(root);
        if let Some(p) = self.projects().into_iter().find(|p| p.path == root) {
            return Err(format!(
                "{} est déjà le projet « {} »",
                root.display(),
                p.name
            ));
        }
        let name = root
            .file_name()
            .map_or_else(|| "projet".into(), |n| n.to_string_lossy().into_owned());
        let base = worktree::slugify(&name);
        let ids: Vec<String> = self.projects().into_iter().map(|p| p.id).collect();
        let id = (1..)
            .map(|n| {
                if n == 1 {
                    base.clone()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find(|id| !ids.contains(id))
            .unwrap_or(base);
        let r = root.clone();
        let base_branch = tokio::task::spawn_blocking(move || worktree::default_branch(&r))
            .await
            .map_err(err)?;
        let project = Project {
            id,
            name,
            path: root,
            base_branch,
            agent: "claude".into(),
        };
        self.store.add_project(&project).await.map_err(err)?;
        let projects = {
            let mut projects = lock(&self.projects);
            projects.push(project.clone());
            projects.sort_by(|a, b| a.name.cmp(&b.name));
            projects.clone()
        };
        self.publish(Event::Projects { projects });
        tracing::info!(id = %project.id, path = %project.path.display(), "projet ajouté");
        Ok(project)
    }

    pub async fn remove_project(&self, id: &str) -> Result<()> {
        if self.sessions().iter().any(|s| s.project_id == id) {
            return Err("Ce projet a encore des sessions : retire-les d'abord.".into());
        }
        self.store.remove_project(id).await.map_err(err)?;
        let projects = {
            let mut projects = lock(&self.projects);
            projects.retain(|p| p.id != id);
            projects.clone()
        };
        self.publish(Event::Projects { projects });
        Ok(())
    }

    // ---- Sessions ----

    pub async fn create_session(
        self: &Arc<Self>,
        project_id: &str,
        title: &str,
        prompt: Option<String>,
        base_branch: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        let project = self
            .projects()
            .into_iter()
            .find(|p| p.id == project_id)
            .ok_or_else(|| format!("projet inconnu : {project_id}"))?;
        self.check_capacity()?;
        let adapter = self.adapter(&project.agent);
        let path = pty::agent_path();
        let program = pty::find_in_path(adapter.program(), &path).ok_or_else(|| {
            format!(
                "agent introuvable : `{}` n'est pas dans le PATH du daemon. Installe-le (pour \
                 Claude Code : https://claude.com/claude-code) ou lance koudmend avec `-- <commande>`.",
                adapter.program()
            )
        })?;
        let ids: Vec<String> = lock(&self.sessions).keys().cloned().collect();
        let (repo, t) = (project.path.clone(), title.to_owned());
        let base = base_branch
            .filter(|b| !b.trim().is_empty())
            .unwrap_or_else(|| project.base_branch.clone());
        let wt = tokio::task::spawn_blocking(move || {
            worktree::create(&repo, &base, &t, |slug| ids.iter().any(|id| id == slug))
        })
        .await
        .map_err(err)?
        .map_err(err)?;

        let at = now();
        let record = SessionRecord {
            summary: SessionSummary {
                id: wt.slug.clone(),
                project_id: project.id.clone(),
                title: title.to_owned(),
                branch: wt.branch.clone(),
                worktree: wt.path.clone(),
                state: SessionState::Running,
                agent: adapter.name().to_owned(),
                started_at: at,
                updated_at: at,
                attention: None,
            },
            prompt: prompt.filter(|p| !p.trim().is_empty()),
            agent_session_id: adapter
                .reports_state()
                .then(|| uuid::Uuid::new_v4().to_string()),
        };
        let discard = |reason: String| {
            let (repo, wt) = (project.path.clone(), wt.clone());
            if let Err(e) = worktree::discard(&repo, &wt) {
                tracing::warn!("nettoyage du worktree : {e}");
            }
            reason
        };
        if let Err(e) = self.store.insert_session(&record).await {
            return Err(discard(e.to_string()));
        }
        let id = record.summary.id.clone();
        lock(&self.sessions).insert(
            id.clone(),
            Entry {
                record: record.clone(),
                pty: None,
                generation: 0,
                reports_state: adapter.reports_state(),
            },
        );
        if let Err(e) = self.launch(&id, adapter.as_ref(), &program, false, cols, rows) {
            lock(&self.sessions).remove(&id);
            if let Err(e) = self.store.remove_session(&id).await {
                tracing::warn!("suppression de la session : {e}");
            }
            return Err(discard(e));
        }
        self.publish(Event::Session {
            session: record.summary.clone(),
        });
        tracing::info!(%id, path = %wt.path.display(), "session créée");
        Ok(record.summary)
    }

    /// Lance (ou relance) l'agent de la session dans son worktree.
    fn launch(
        self: &Arc<Self>,
        id: &str,
        adapter: &dyn AgentAdapter,
        program: &std::path::Path,
        resume: bool,
        cols: u16,
        rows: u16,
    ) -> Result<()> {
        let record = lock(&self.sessions)
            .get(id)
            .map(|e| e.record.clone())
            .ok_or_else(|| format!("session inconnue : {id}"))?;
        let hook_command = format!(
            "{} hook --addr {} {}",
            shell_quote(&self.exe.to_string_lossy()),
            shell_quote(&self.config.addr),
            shell_quote(id)
        );
        let agent_session_id = record.agent_session_id.clone().unwrap_or_default();
        let ctx = LaunchContext {
            session_id: id,
            agent_session_id: &agent_session_id,
            title: &record.summary.title,
            prompt: record.prompt.as_deref(),
            hook_command: &hook_command,
        };
        let args = if resume {
            adapter.resume_args(&ctx)
        } else {
            adapter.start_args(&ctx)
        };
        let generation = self.generations.fetch_add(1, Ordering::Relaxed);
        let weak: Weak<Self> = Arc::downgrade(self);
        let handle = tokio::runtime::Handle::current();
        let exit_id = id.to_owned();
        let path = pty::agent_path();
        let pty = Pty::spawn(
            pty::Command {
                program,
                args: &args,
                cwd: &record.summary.worktree,
                path: &path,
                cols,
                rows,
            },
            move |success| {
                handle.spawn(async move {
                    if let Some(d) = weak.upgrade() {
                        d.on_exit(&exit_id, generation, success).await;
                    }
                });
            },
        )
        .map_err(err)?;
        if let Some(entry) = lock(&self.sessions).get_mut(id) {
            entry.pty = Some(pty);
            entry.generation = generation;
            entry.reports_state = adapter.reports_state();
        }
        Ok(())
    }

    async fn on_exit(&self, id: &str, generation: u64, success: bool) {
        let state = {
            let mut sessions = lock(&self.sessions);
            let Some(entry) = sessions.get_mut(id).filter(|e| e.generation == generation) else {
                return;
            };
            entry.pty = None;
            entry.record.summary.state
        };
        if state == SessionState::Stopped {
            return;
        }
        let (next, why) = if success {
            (SessionState::Done, None)
        } else {
            (
                SessionState::Failed,
                Some("L'agent s'est arrêté avec une erreur."),
            )
        };
        self.set_state(id, next, why.map(str::to_owned)).await;
        tracing::info!(%id, ?next, "agent terminé");
    }

    pub async fn resume_session(
        self: &Arc<Self>,
        id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        let (record, project_agent) = {
            let sessions = lock(&self.sessions);
            let entry = sessions
                .get(id)
                .ok_or_else(|| format!("session inconnue : {id}"))?;
            (entry.record.clone(), entry.record.summary.agent.clone())
        };
        if !record.summary.state.can_resume() {
            return Err("Seule une session arrêtée ou en erreur se reprend.".into());
        }
        if !record.summary.worktree.exists() {
            return Err(format!(
                "worktree introuvable : {}",
                record.summary.worktree.display()
            ));
        }
        self.check_capacity()?;
        let adapter = self.adapter(&project_agent);
        let path = pty::agent_path();
        let program = pty::find_in_path(adapter.program(), &path)
            .ok_or_else(|| format!("agent introuvable : `{}`", adapter.program()))?;
        self.launch(id, adapter.as_ref(), &program, true, cols, rows)?;
        self.set_state(id, SessionState::Running, None).await;
        self.sessions()
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("session inconnue : {id}"))
    }

    pub async fn stop_session(&self, id: &str, why: &str) -> Result<()> {
        let pty = {
            let sessions = lock(&self.sessions);
            let entry = sessions
                .get(id)
                .ok_or_else(|| format!("session inconnue : {id}"))?;
            if entry.record.summary.state.is_terminal() {
                return Ok(());
            }
            entry.pty.clone()
        };
        // L'état d'abord : la fin du processus ne doit pas le changer en Done ou Failed.
        self.set_state(id, SessionState::Stopped, Some(why.to_owned()))
            .await;
        if let Some(pty) = pty {
            pty.kill();
        }
        Ok(())
    }

    pub async fn stop_all(&self) {
        let ids: Vec<String> = self
            .sessions()
            .into_iter()
            .filter(|s| !s.state.is_terminal())
            .map(|s| s.id)
            .collect();
        for id in ids {
            let _ = self
                .stop_session(&id, "koudmend arrêté : reprends la session.")
                .await;
        }
    }

    pub async fn remove_session(&self, id: &str) -> Result<()> {
        let (summary, repo) = {
            let sessions = lock(&self.sessions);
            let entry = sessions
                .get(id)
                .ok_or_else(|| format!("session inconnue : {id}"))?;
            let repo = self
                .projects()
                .into_iter()
                .find(|p| p.id == entry.record.summary.project_id)
                .map(|p| p.path);
            (entry.record.summary.clone(), repo)
        };
        if !summary.state.is_terminal() {
            return Err("Arrête la session avant de la retirer.".into());
        }
        if let Some(repo) = repo {
            let path = summary.worktree.clone();
            tokio::task::spawn_blocking(move || worktree::remove(&repo, &path))
                .await
                .map_err(err)?
                .map_err(|e| {
                    format!(
                        "Le worktree contient sans doute des modifications non commitées : \
                         commite-les ou annule-les d'abord ({e})."
                    )
                })?;
        }
        self.store.remove_session(id).await.map_err(err)?;
        lock(&self.sessions).remove(id);
        self.publish(Event::SessionRemoved { id: id.to_owned() });
        tracing::info!(%id, "session retirée (branche conservée)");
        Ok(())
    }

    /// Événement de hook envoyé par l'agent (`koudmend hook`).
    pub async fn hook(&self, id: &str, event: &str, message: Option<&str>) -> Result<()> {
        let alive = lock(&self.sessions)
            .get(id)
            .is_some_and(|e| e.pty.is_some() && !e.record.summary.state.is_terminal());
        if !alive {
            return Ok(());
        }
        let content = serde_json::json!({ "event": event, "message": message });
        if let Err(e) = self.store.add_event(id, "hook", &content, now()).await {
            tracing::warn!("journal : {e}");
        }
        if let Some((state, why)) = hook_transition(event, message) {
            self.set_state(id, state, why).await;
        }
        Ok(())
    }

    /// Fait suivre l'inactivité des agents qui n'ont pas de hooks.
    pub fn watch_idle(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tick.tick().await;
                let Some(d) = weak.upgrade() else { return };
                let changes: Vec<_> = lock(&d.sessions)
                    .iter()
                    .filter(|(_, e)| !e.reports_state)
                    .filter_map(|(id, e)| {
                        let idle = now().saturating_sub(e.pty.as_ref()?.last_output());
                        idle_transition(e.record.summary.state, idle).map(|t| (id.clone(), t))
                    })
                    .collect();
                for (id, (state, why)) in changes {
                    d.set_state(&id, state, why).await;
                }
            }
        });
    }

    /// Seul chemin de changement d'état : vérifie la transition, enregistre, publie.
    async fn set_state(&self, id: &str, state: SessionState, attention: Option<String>) {
        let at = now();
        let summary = {
            let mut sessions = lock(&self.sessions);
            let Some(entry) = sessions.get_mut(id) else {
                return;
            };
            let s = &mut entry.record.summary;
            let unchanged = s.state == state && s.attention == attention;
            if unchanged || (s.state != state && !s.state.can_transition_to(state)) {
                return;
            }
            s.state = state;
            s.attention = attention;
            s.updated_at = at;
            s.clone()
        };
        if let Err(e) = self
            .store
            .update_state(id, state, summary.attention.as_deref(), at)
            .await
        {
            tracing::warn!(%id, "enregistrement de l'état : {e}");
        }
        self.publish(Event::Session { session: summary });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_heuristic() {
        use SessionState::*;
        assert_eq!(idle_transition(Running, 5), None);
        assert_eq!(
            idle_transition(Running, IDLE_SECS).map(|t| t.0),
            Some(WaitingForUser)
        );
        assert_eq!(idle_transition(WaitingForUser, 0), Some((Running, None)));
        assert_eq!(idle_transition(WaitingForUser, 10), None);
        assert_eq!(idle_transition(Stopped, 100), None);
    }

    async fn daemon(agent: Option<(&str, &[&str])>) -> (Arc<Daemon>, PathBuf) {
        let store = Store::open_in_memory().await.expect("base");
        let d = Daemon::open(
            store,
            Config {
                addr: "127.0.0.1:1".into(),
                max_sessions: 1,
                agent_override: agent
                    .map(|(p, a)| (p.to_owned(), a.iter().map(|s| (*s).to_owned()).collect())),
            },
        )
        .await
        .expect("daemon");
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let repo = worktree::temp_repo(&format!("daemon-{}", N.fetch_add(1, Ordering::Relaxed)));
        (d, repo)
    }

    #[tokio::test]
    async fn projects_are_detected_and_unique() {
        let (d, repo) = daemon(None).await;
        let p = d.add_project(repo.join(".")).await.expect("projet");
        assert_eq!(
            (p.name.as_str(), p.base_branch.as_str(), p.agent.as_str()),
            ("repo", "main", "claude")
        );
        assert!(d.add_project(repo.clone()).await.is_err(), "déjà ajouté");
        assert!(
            d.add_project(std::env::temp_dir().join("koudmen-pas-un-repo"))
                .await
                .is_err()
        );
        d.remove_project(&p.id).await.expect("retrait");
        assert!(d.projects().is_empty());
    }

    #[tokio::test]
    async fn missing_agent_is_a_clear_error_and_leaves_no_worktree() {
        let (d, repo) = daemon(Some(("koudmen-agent-qui-n-existe-pas", &[]))).await;
        let p = d.add_project(repo.clone()).await.expect("projet");
        let e = d
            .create_session(&p.id, "x", None, None, 80, 24)
            .await
            .expect_err("agent absent");
        assert!(e.contains("introuvable"), "{e}");
        assert!(
            !repo
                .parent()
                .expect("parent")
                .join(".koudmen-worktrees/x")
                .exists()
        );
        assert!(d.sessions().is_empty());
    }

    #[tokio::test]
    async fn capacity_stop_resume_and_remove() {
        let (d, repo) = daemon(Some(("sleep", &["30"]))).await;
        let p = d.add_project(repo).await.expect("projet");
        let s = d
            .create_session(&p.id, "Un", None, None, 80, 24)
            .await
            .expect("session");
        let e = d
            .create_session(&p.id, "Deux", None, None, 80, 24)
            .await
            .expect_err("limite de 1");
        assert!(e.contains("maximum"), "{e}");

        assert!(d.remove_session(&s.id).await.is_err(), "session active");
        d.stop_session(&s.id, "test").await.expect("arrêt");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let state = |d: &Daemon| d.sessions()[0].state;
        assert_eq!(
            state(&d),
            SessionState::Stopped,
            "la fin du processus ne l'écrase pas"
        );

        let (_, mut rx) = d.subscribe();
        d.resume_session(&s.id, 80, 24).await.expect("reprise");
        assert_eq!(state(&d), SessionState::Running);
        assert!(matches!(rx.recv().await, Ok(Event::Session { .. })));

        // Les hooks ne comptent que pour une session vivante.
        d.hook(&s.id, "Notification", Some("permission"))
            .await
            .expect("hook");
        assert_eq!(state(&d), SessionState::WaitingForUser);
        assert_eq!(d.sessions()[0].attention.as_deref(), Some("permission"));
        d.stop_session(&s.id, "test").await.expect("arrêt");
        d.hook(&s.id, "PostToolUse", None)
            .await
            .expect("hook tardif");
        assert_eq!(state(&d), SessionState::Stopped);

        d.remove_session(&s.id).await.expect("retrait");
        assert!(d.sessions().is_empty());
        assert!(!s.worktree.exists());
    }
}
