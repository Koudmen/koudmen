//! État du daemon : projets, sessions et leurs agents, persistance, événements poussés.
//!
//! Le daemon est la seule source de vérité. Tout changement d'état passe par
//! [`Daemon::set_state`], qui l'enregistre dans `koudmen-store` et le pousse aux abonnés.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use koudmen_agents::{AgentAdapter, Catalog, Generic, LaunchContext, hook_transition, shell_quote};
use koudmen_proto::{Event, Project, SessionState, SessionSummary};
use koudmen_store::{Pinnable, SessionRecord, Store};
use tokio::sync::broadcast;

use crate::pty::{self, Pty, lock, now};
use crate::services::Services;
use koudmen_git::{diff, worktree};
use koudmen_proto::{AgentInfo, FREE_PROJECT, Review, ReviewStatus};
use koudmen_proto::{DiffFile, Goal, GoalStatus, JournalEntry, PullRequest, Task};
use koudmen_proto::{ServiceInfo, ServiceState};

mod pilot;
mod plan;
mod slots;
mod tableau;

pub type Result<T> = std::result::Result<T, String>;

/// Fin de tour avec une PR : Koudmen pousse les commits et relit son état.
const PR_CHECK: &str = "Relevé de la PR…";
/// Refus d'ouvrir une PR quand l'agent a laissé du travail hors de ses commits.
const NOT_COMMITTED: &str = "Des modifications ne sont pas commitées";
/// Refus d'ouvrir une PR vide.
const NO_COMMIT: &str = "Aucun commit par rapport à";
const REVIEW_FIX: &str = "Le relecteur demande des corrections";
/// Un relecteur figé retiendrait la PR sans fin.
const REVIEW_TIMEOUT: Duration = Duration::from_secs(1800);

/// Motifs d'arrêt dus au daemon, pas à l'utilisateur ni à l'agent.
const INTERRUPTED: &str = "Interrompue : koudmend s'est arrêté. Reprends-la.";
const DAEMON_STOPPED: &str = "koudmend arrêté : reprends la session.";

fn interrupted(attention: &str) -> bool {
    attention == INTERRUPTED || attention == DAEMON_STOPPED
}

/// Inactivité au-delà de laquelle un agent sans hooks est considéré en attente.
pub const IDLE_SECS: u64 = 30;

pub struct Config {
    pub addr: String,
    pub max_sessions: usize,
    /// Commande imposée à toutes les sessions (`koudmend -- bash`), pour les tests et démos.
    pub agent_override: Option<(String, Vec<String>)>,
    /// Découpeur imposé (`koudmend --planner "cmd args"`), qui reçoit la consigne en dernier
    /// argument ; sinon `claude -p` en lecture seule.
    pub planner: Option<(String, Vec<String>)>,
    /// Relecteur imposé (`koudmend --reviewer "cmd args"`), même convention ; sinon `claude -p`.
    pub reviewer: Option<(String, Vec<String>)>,
    /// Dossier de koudmen-box : images, volumes, bundles, journaux des services.
    pub box_dir: PathBuf,
}

/// Ajoute les adresses locales vues dans `screen` (les 5 dernières) ; `true` si ça change.
fn add_previews(previews: &mut Vec<String>, screen: &str) -> bool {
    let mut changed = false;
    for url in koudmen_agents::local_urls(screen) {
        if !previews.contains(&url) {
            previews.push(url);
            changed = true;
        }
    }
    if previews.len() > 5 {
        previews.drain(..previews.len() - 5);
    }
    changed
}

/// Transcript d'une conversation de Claude Code, d'après son identifiant : les hooks ne
/// l'annoncent qu'au premier tour, donc pas encore après un redémarrage du daemon. Cherché dans
/// `projects/*/<identifiant>.jsonl` du dossier de configuration de Claude Code.
fn find_transcript(config: &std::path::Path, session: &str) -> Option<PathBuf> {
    // L'identifiant est un UUID que nous avons tiré ; vide, il désignerait « .jsonl ».
    uuid::Uuid::parse_str(session).ok()?;
    std::fs::read_dir(config.join("projects"))
        .ok()?
        .flatten()
        .map(|d| d.path().join(format!("{session}.jsonl")))
        .find(|p| p.is_file())
}

fn claude_config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".claude")))
}

/// Navigateur sans fenêtre pour les captures : Chromium ou Chrome.
fn headless_browser() -> Option<PathBuf> {
    let path = pty::agent_path();
    [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "google-chrome-stable",
    ]
    .iter()
    .find_map(|b| pty::find_in_path(b, &path))
    .or_else(|| {
        let mac = PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
        mac.exists().then_some(mac)
    })
}

/// Fichiers sous `root` (chemins relatifs), sans `.git` ni `node_modules`.
fn walk(root: &std::path::Path, max: usize) -> Vec<String> {
    let mut files = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            let name = e.file_name();
            if name == ".git" || name == "node_modules" {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(path),
                Ok(t) if t.is_file() => {
                    if let Ok(rel) = path.strip_prefix(root) {
                        files.push(rel.to_string_lossy().into_owned());
                    }
                    if files.len() >= max {
                        return files;
                    }
                }
                _ => {}
            }
        }
    }
    files
}

/// Ce qu'une session du mode projet ajoute à une session ordinaire.
#[derive(Debug, Clone, Default)]
struct Extra {
    /// Point de départ du worktree (`origin/main`) quand il diffère de la branche de base.
    start: Option<String>,
    fiche: Option<String>,
    planning: bool,
}

/// Agent, modèle et effort demandés pour une session ; vides : ceux du projet.
#[derive(Debug, Clone, Default)]
pub struct AgentChoice {
    pub agent: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

struct Entry {
    record: SessionRecord,
    pty: Option<Arc<Pty>>,
    /// Distingue les lancements successifs : la fin d'un ancien agent est ignorée.
    generation: u64,
    reports_state: bool,
    /// L'agent a pris une consigne depuis la dernière tapée par Koudmen (hook `UserPromptSubmit`).
    prompted: bool,
    /// Dernier relevé de PR pris en compte : ce qui a déjà été signalé au worker.
    evaluated: Option<PullRequest>,
    /// Transcript de la conversation, annoncé par les hooks de Claude Code.
    transcript: Option<PathBuf>,
    /// Sortie de l'agent déjà examinée par la veille du quota (octets).
    output_seen: u64,
    /// Variables d'accès aux services de dev, données à l'agent.
    agent_env: Vec<(String, String)>,
    /// Bac à sable de l'agent (`[sandbox]`), image prête.
    sandbox: Option<(koudmen_box::config::Sandbox, koudmen_box::image::Image)>,
    /// Terminaux ouverts dans le worktree : identifiant `<session>:<n>`.
    shells: Vec<(String, Arc<Pty>)>,
    /// Sortie des terminaux déjà examinée (adresses locales à prévisualiser).
    shells_seen: std::collections::HashMap<String, u64>,
}

pub struct Daemon {
    store: Store,
    config: Config,
    projects: Mutex<Vec<Project>>,
    sessions: Mutex<BTreeMap<String, Entry>>,
    goals: Mutex<Vec<Goal>>,
    /// Plans du mode projet, par projet (relus dans le dépôt).
    plans: plan::Plans,
    pilots: pilot::Pilots,
    /// Un seul pas de pilote à la fois, et pas de fiche lancée à la main pendant ce temps.
    pilot_lock: tokio::sync::Mutex<()>,
    events: broadcast::Sender<Event>,
    generations: AtomicU64,
    /// Binaire `koudmend` appelé par les hooks des agents.
    exe: PathBuf,
    services: Services,
    /// Agents connus : `agents.toml` intégré et celui du dossier de données.
    catalog: Catalog,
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
            Some(format!(
                "{} depuis {IDLE_SECS} s",
                koudmen_agents::IDLE_NOTICE
            )),
        )),
        SessionState::WaitingForUser if idle_secs < 2 => Some((SessionState::Running, None)),
        _ => None,
    }
}

impl Daemon {
    /// Ouvre la base ; les sessions qui tournaient au dernier arrêt passent en « Arrêtée ».
    pub async fn open(store: Store, config: Config) -> Result<Arc<Self>> {
        let user_agents = koudmen_proto::data_dir().map(|d| d.join("agents.toml"));
        let catalog = Catalog::load(user_agents.as_deref()).unwrap_or_else(|e| {
            tracing::warn!("agents.toml ignoré : {e}");
            Catalog::builtin()
        });
        let projects = store.projects().await.map_err(err)?;
        let mut sessions = BTreeMap::new();
        for mut record in store.sessions().await.map_err(err)? {
            if !record.summary.state.is_terminal() {
                let why = INTERRUPTED;
                record.summary.state = SessionState::Stopped;
                record.summary.attention = Some(why.into());
                record.summary.updated_at = now();
                store
                    .update_state(&record.summary.id, SessionState::Stopped, Some(why), now())
                    .await
                    .map_err(err)?;
            }
            let reports_state = catalog.adapter(&record.summary.agent).reports_state();
            sessions.insert(
                record.summary.id.clone(),
                Entry {
                    record,
                    pty: None,
                    generation: 0,
                    reports_state,
                    prompted: false,
                    evaluated: None,
                    transcript: None,
                    output_seen: 0,
                    agent_env: Vec::new(),
                    sandbox: None,
                    shells: Vec::new(),
                    shells_seen: Default::default(),
                },
            );
        }
        let goals = store.goals().await.map_err(err)?;
        let pilots = pilot::Pilots::load(store.pilots().await.map_err(err)?);
        let exe = std::env::current_exe().map_err(err)?;
        let services = Services::new(config.box_dir.clone());
        Ok(Arc::new(Self {
            store,
            config,
            projects: Mutex::new(projects),
            sessions: Mutex::new(sessions),
            goals: Mutex::new(goals),
            plans: Default::default(),
            pilots,
            pilot_lock: Default::default(),
            events: broadcast::channel(256).0,
            generations: AtomicU64::new(1),
            exe,
            services,
            catalog,
        }))
    }

    pub fn max_sessions(&self) -> usize {
        self.config.max_sessions
    }

    /// Projets visibles (le projet réservé aux sessions hors projet n'en fait pas partie).
    pub fn projects(&self) -> Vec<Project> {
        lock(&self.projects)
            .iter()
            .filter(|p| p.id != FREE_PROJECT)
            .cloned()
            .collect()
    }

    /// Dossier des sessions hors projet.
    fn free_root(&self) -> PathBuf {
        self.config.box_dir.with_file_name("libre")
    }

    /// Projet d'une session ; le projet réservé est créé au premier usage.
    async fn project(&self, id: &str) -> Result<Project> {
        if let Some(p) = lock(&self.projects).iter().find(|p| p.id == id) {
            return Ok(p.clone());
        }
        if id != FREE_PROJECT {
            return Err(format!("projet inconnu : {id}"));
        }
        let p = Project {
            id: FREE_PROJECT.into(),
            name: "Hors projet".into(),
            path: self.free_root(),
            base_branch: String::new(),
            agent: "claude".into(),
            pinned: false,
        };
        self.store.add_project(&p).await.map_err(err)?;
        lock(&self.projects).push(p.clone());
        Ok(p)
    }

    pub async fn pin_project(&self, id: &str, pinned: bool) -> Result<()> {
        self.store
            .set_pinned(Pinnable::Project, id, pinned)
            .await
            .map_err(err)?;
        for p in lock(&self.projects).iter_mut().filter(|p| p.id == id) {
            p.pinned = pinned;
        }
        self.publish(Event::Projects {
            projects: self.projects(),
        });
        Ok(())
    }

    pub async fn pin_session(&self, id: &str, pinned: bool) -> Result<()> {
        self.record(id)?;
        self.store
            .set_pinned(Pinnable::Session, id, pinned)
            .await
            .map_err(err)?;
        if let Some(e) = lock(&self.sessions).get_mut(id) {
            e.record.summary.pinned = pinned;
        }
        self.publish_session(id);
        Ok(())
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
            goals: self.goals(),
            plans: self.plans(),
        };
        (snapshot, rx)
    }

    fn publish(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub fn goals(&self) -> Vec<Goal> {
        lock(&self.goals).clone()
    }

    /// Terminal de l'agent (`<session>`) ou d'un shell ouvert dans son worktree (`<session>:<n>`).
    pub fn pty(&self, id: &str) -> Option<Arc<Pty>> {
        let session = id.split(':').next().unwrap_or(id);
        let sessions = lock(&self.sessions);
        let e = sessions.get(session)?;
        if session == id {
            return e.pty.clone();
        }
        e.shells
            .iter()
            .find(|(s, _)| s == id)
            .map(|(_, p)| p.clone())
    }

    /// Ouvre un shell dans le worktree de la session (avec l'accès aux services de dev).
    pub fn open_shell(self: &Arc<Self>, id: &str, cols: u16, rows: u16) -> Result<String> {
        let (record, env, n) = {
            let sessions = lock(&self.sessions);
            let e = sessions
                .get(id)
                .ok_or_else(|| format!("session inconnue : {id}"))?;
            let n = e
                .shells
                .iter()
                .filter_map(|(s, _)| s.rsplit(':').next()?.parse::<u32>().ok())
                .max()
                .unwrap_or(0)
                + 1;
            (e.record.clone(), e.agent_env.clone(), n)
        };
        if !record.summary.worktree.exists() {
            return Err("Le worktree n'existe plus.".into());
        }
        let shell_id = format!("{id}:{n}");
        // Sous Windows natif (tests seulement : le daemon tourne dans WSL2), `cmd.exe`.
        let (program, args) = if cfg!(windows) {
            let comspec = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
            (PathBuf::from(comspec), Vec::new())
        } else {
            let shell = std::env::var_os("SHELL")
                .map(PathBuf::from)
                .filter(|p| p.exists())
                .unwrap_or_else(|| PathBuf::from("/bin/sh"));
            (shell, vec!["-l".to_owned()])
        };
        let weak: Weak<Self> = Arc::downgrade(self);
        let handle = tokio::runtime::Handle::current();
        let exit_id = shell_id.clone();
        let path = pty::agent_path();
        let pty = Pty::spawn(
            pty::Command {
                program: &program,
                args: &args,
                cwd: &record.summary.worktree,
                path: &path,
                env: &env,
                cols,
                rows,
            },
            move |_| {
                handle.spawn(async move {
                    if let Some(d) = weak.upgrade() {
                        d.forget_shell(&exit_id);
                    }
                });
            },
        )
        .map_err(err)?;
        if let Some(e) = lock(&self.sessions).get_mut(id) {
            e.shells.push((shell_id.clone(), pty));
            e.record.summary.shells.push(shell_id.clone());
        }
        self.publish_session(id);
        Ok(shell_id)
    }

    /// Ferme un shell (SIGHUP) ; il disparaît de la session à sa sortie.
    pub fn close_shell(&self, shell_id: &str) -> Result<()> {
        let pty = self.pty(shell_id).ok_or("terminal inconnu")?;
        pty.kill();
        self.forget_shell(shell_id);
        Ok(())
    }

    fn forget_shell(&self, shell_id: &str) {
        let session = shell_id.split(':').next().unwrap_or(shell_id).to_owned();
        if let Some(e) = lock(&self.sessions).get_mut(&session) {
            e.shells.retain(|(s, _)| s != shell_id);
            e.record.summary.shells.retain(|s| s != shell_id);
        }
        self.publish_session(&session);
    }

    fn kill_shells(&self, id: &str) {
        let shells = lock(&self.sessions)
            .get_mut(id)
            .map(|e| {
                e.record.summary.shells.clear();
                std::mem::take(&mut e.shells)
            })
            .unwrap_or_default();
        for (_, pty) in shells {
            pty.kill();
        }
    }

    /// Conversation de l'agent, d'après son transcript (Claude Code) : annoncé par ses hooks,
    /// sinon retrouvé par l'identifiant de sa conversation.
    pub async fn conversation(&self, id: &str) -> Result<Vec<koudmen_proto::ChatMessage>> {
        let (announced, session) = lock(&self.sessions)
            .get(id)
            .map(|e| (e.transcript.clone(), e.record.agent_session_id.clone()))
            .ok_or_else(|| format!("session inconnue : {id}"))?;
        let path = announced
            .or_else(|| find_transcript(&claude_config_dir()?, &session?))
            .ok_or(
                "Pas encore de conversation (Claude Code seulement, après sa première réponse).",
            )?;
        let text = tokio::fs::read_to_string(&path).await.map_err(err)?;
        let mut messages = koudmen_agents::transcript_messages(&text);
        if messages.len() > 400 {
            messages.drain(..messages.len() - 400);
        }
        Ok(messages)
    }

    /// Capture PNG (base64) d'une adresse locale, par un navigateur sans fenêtre.
    pub async fn screenshot(&self, id: &str, url: &str) -> Result<String> {
        use base64::Engine;
        self.record(id)?;
        if koudmen_agents::local_urls(url) != [url.to_owned()] {
            return Err("seules les adresses locales (localhost) se capturent".into());
        }
        let browser = headless_browser().ok_or(
            "pas de navigateur pour la capture : installe chromium (ou Google Chrome) là où \
             tourne koudmend",
        )?;
        let url = url.to_owned();
        let png = tokio::task::spawn_blocking(move || koudmen_capture::capture(&browser, &url))
            .await
            .map_err(err)?
            .map_err(err)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(png))
    }

    /// Fichiers du worktree : suivis, et nouveaux non ignorés.
    pub async fn list_files(&self, id: &str) -> Result<Vec<String>> {
        let wt = self.record(id)?.summary.worktree;
        let mut files = tokio::task::spawn_blocking(move || {
            match koudmen_git::git(&wt, &["ls-files", "-co", "--exclude-standard"]) {
                Ok(out) => out.lines().take(20_000).map(str::to_owned).collect(),
                // Hors Git (session hors projet) : parcours du dossier.
                Err(_) => walk(&wt, 20_000),
            }
        })
        .await
        .map_err(err)?;
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// Contenu d'un fichier du worktree, sans sortir du worktree.
    pub async fn read_file(&self, id: &str, path: &str) -> Result<String> {
        const MAX: u64 = 512 * 1024;
        let wt = self.record(id)?.summary.worktree;
        let rel = std::path::Path::new(path);
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err("chemin refusé".into());
        }
        let root = wt.canonicalize().map_err(err)?;
        let file = root.join(rel).canonicalize().map_err(err)?;
        if !file.starts_with(&root) {
            return Err("chemin refusé".into());
        }
        let len = std::fs::metadata(&file).map_err(err)?.len();
        if len > MAX {
            return Err(format!("fichier trop grand ({} Kio)", len / 1024));
        }
        let bytes = tokio::fs::read(&file).await.map_err(err)?;
        if bytes.contains(&0) {
            return Err("fichier binaire".into());
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn live_count(&self) -> usize {
        lock(&self.sessions)
            .values()
            .map(|e| &e.record.summary)
            // Mise de côté, une session n'a plus d'agent.
            .filter(|s| !s.state.is_terminal() && !worktree::is_parked(&s.worktree))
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
            None => self.catalog.adapter(agent),
        }
    }

    /// Agents du catalogue, et s'ils sont installés.
    pub fn agents(&self) -> Vec<AgentInfo> {
        let path = pty::agent_path();
        self.catalog
            .iter()
            .map(|(id, spec)| AgentInfo {
                id: id.clone(),
                name: spec.name.clone(),
                program: spec.program.clone(),
                installed: pty::find_in_path(&spec.program, &path).is_some(),
                models: spec.models.clone(),
                efforts: spec.efforts.clone(),
            })
            .collect()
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
            pinned: false,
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
        if let Err(e) = self.read_plan(&project.id, false).await {
            tracing::warn!(id = %project.id, "lecture du plan : {e}");
        }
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
            lock(&self.plans).remove(id);
            self.pilots.forget(id);
            projects.clone()
        };
        self.publish(Event::Projects { projects });
        Ok(())
    }

    // ---- Sessions ----

    #[allow(clippy::too_many_arguments)]
    pub async fn create_session(
        self: &Arc<Self>,
        project_id: &str,
        title: &str,
        prompt: Option<String>,
        base_branch: Option<String>,
        choice: AgentChoice,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        let extra = Extra::default();
        self.create_session_with(
            project_id,
            title,
            prompt,
            base_branch,
            choice,
            extra,
            cols,
            rows,
        )
        .await
    }

    /// Comme [`Self::create_session`], avec le point de départ du worktree et le lien au plan.
    #[allow(clippy::too_many_arguments)]
    async fn create_session_with(
        self: &Arc<Self>,
        project_id: &str,
        title: &str,
        prompt: Option<String>,
        base_branch: Option<String>,
        choice: AgentChoice,
        extra: Extra,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        let project = self.project(project_id).await?;
        self.check_capacity()?;
        let agent = choice
            .agent
            .clone()
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| project.agent.clone());
        let adapter = self.adapter(agent.trim());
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
        let b = extra.start.clone().unwrap_or_else(|| base.clone());
        let free = project.id == FREE_PROJECT;
        let trees = self.worktree_config(project_id).await;
        let mut prepare = true;
        // Pris jusqu'à ce que la session soit enregistrée : deux ne se partagent pas la place.
        let _one = self.pilots.slots.lock().await;
        let slot = if trees.fixes && (extra.fiche.is_some() || extra.planning) {
            let named = extra
                .fiche
                .as_deref()
                .and_then(|f| self.atelier_of(project_id, f));
            // La préparation vise l'atelier principal : une pile n'a qu'un dossier.
            prepare &= named.is_none();
            let slot = self.slot(project_id, extra.planning, named.as_deref())?;
            self.free_slot(&slot, "").await?;
            Some(slot)
        } else {
            None
        };
        let wt = tokio::task::spawn_blocking(move || {
            if free {
                // Hors projet : un dossier vide, sans Git.
                let base_slug = worktree::slugify(&t);
                let slug = (1..)
                    .map(|n| match n {
                        1 => base_slug.clone(),
                        n => format!("{base_slug}-{n}"),
                    })
                    .find(|s| !ids.iter().any(|id| id == s) && !repo.join(s).exists())
                    .unwrap_or(base_slug);
                let path = repo.join(&slug);
                std::fs::create_dir_all(&path)?;
                return Ok(worktree::Worktree {
                    slug,
                    branch: String::new(),
                    path,
                });
            }
            let taken = |slug: &str| ids.iter().any(|id| id == slug);
            match slot {
                Some(slot) => worktree::take(&repo, &slot, &b, &t, taken),
                None => worktree::create(&repo, &b, &t, taken),
            }
        })
        .await
        .map_err(err)?
        .map_err(err)?;

        // Fichiers ignorés par Git à copier, et services de dev déclarés dans koudmen.toml :
        // préparés avant l'agent, en tâche de fond.
        let (repo, dir, list) = (project.path.clone(), wt.path.clone(), trees.copier);
        let ready = tokio::task::spawn_blocking(move || {
            let missing = worktree::copy_ignored(&repo, &dir, &list).map_err(err)?;
            if !missing.is_empty() {
                tracing::warn!("[worktrees].copier, absents : {}", missing.join(", "));
            }
            koudmen_box::config::load(&dir)
        })
        .await
        .map_err(err)?;
        let box_config = match ready {
            Ok(c) => c.unwrap_or_default(),
            Err(e) => {
                if let Err(err) = worktree::discard(&project.path, &wt) {
                    tracing::warn!("nettoyage du worktree : {err}");
                }
                return Err(e);
            }
        };
        // Jamais pour le bureau, qui n'écrit que des fiches ; ni, avec `fixes`, hors du worktree
        // de l'atelier : une pile au nom fixe s'attacherait à un autre dossier.
        let command = trees.preparation.filter(|c| {
            prepare
                && !c.trim().is_empty()
                && !extra.planning
                && (!trees.fixes || extra.fiche.is_some())
        });
        let preparing =
            !box_config.services.is_empty() || box_config.sandbox.is_some() || command.is_some();
        let at = now();
        let record = SessionRecord {
            summary: SessionSummary {
                id: wt.slug.clone(),
                project_id: project.id.clone(),
                title: title.to_owned(),
                branch: wt.branch.clone(),
                worktree: wt.path.clone(),
                state: if preparing {
                    SessionState::Preparing
                } else {
                    SessionState::Running
                },
                agent: adapter.name().to_owned(),
                started_at: at,
                updated_at: at,
                attention: preparing.then(|| "Préparation des services…".to_owned()),
                base_branch: base.clone(),
                pr: None,
                usage: None,
                services: Vec::new(),
                sandbox: None,
                model: choice.model.filter(|m| !m.trim().is_empty()),
                effort: choice.effort.filter(|e| !e.trim().is_empty()),
                review: None,
                prompt: prompt.clone().filter(|p| !p.trim().is_empty()),
                shells: Vec::new(),
                pinned: false,
                previews: Vec::new(),
                fiche: extra.fiche.clone(),
                planning: extra.planning,
                fixes: 0,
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
                prompted: false,
                evaluated: None,
                transcript: None,
                output_seen: 0,
                agent_env: Vec::new(),
                sandbox: None,
                shells: Vec::new(),
                shells_seen: Default::default(),
            },
        );
        if preparing {
            self.publish_session(&id);
            let (d, sid) = (self.clone(), id.clone());
            tokio::spawn(async move {
                if let Some(command) = command
                    && !d.prepare_worktree(&sid, &command).await
                {
                    return;
                }
                d.prepare_and_launch(&sid, false, cols, rows).await
            });
            tracing::info!(%id, "session créée, en préparation");
            return self.record(&id).map(|r| r.summary);
        }
        if let Err(e) = self.launch(&id, adapter.as_ref(), &program, false, cols, rows) {
            lock(&self.sessions).remove(&id);
            if let Err(e) = self.store.remove_session(&id).await {
                tracing::warn!("suppression de la session : {e}");
            }
            return Err(discard(e));
        }
        self.publish(Event::Session {
            session: Box::new(record.summary.clone()),
        });
        tracing::info!(%id, path = %wt.path.display(), "session créée");
        Ok(record.summary)
    }

    /// Commande de préparation du projet, dans un worktree neuf : l'agent n'y a encore rien écrit.
    async fn prepare_worktree(&self, id: &str, command: &str) -> bool {
        let why = Some(format!("Préparation : {command}"));
        self.set_state(id, SessionState::Preparing, why).await;
        let Err(output) = self.run_command(id, command).await else {
            return true;
        };
        let why = format!("La préparation du worktree (`{command}`) a échoué :\n{output}");
        self.set_state(id, SessionState::Failed, Some(why)).await;
        false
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
        let (agent_env, sandbox) = lock(&self.sessions)
            .get(id)
            .map(|e| (e.agent_env.clone(), e.sandbox.clone()))
            .unwrap_or_default();
        // Dans le bac à sable, les hooks appellent le koudmend monté par Koudmen.
        let hook_exe = match &sandbox {
            Some(_) => format!("{}/koudmend", koudmen_box::sandbox::BIN),
            None => self.exe.to_string_lossy().into_owned(),
        };
        let hook_command = format!(
            "{} hook --addr {} {}",
            shell_quote(&hook_exe),
            shell_quote(&self.config.addr),
            shell_quote(id)
        );
        let agent_session_id = record.agent_session_id.clone().unwrap_or_default();
        let permissions = self.permissions(&record.summary, sandbox.is_some());
        // Configuration illisible : l'erreur est déjà signalée ailleurs, les rôles restent.
        let roles = koudmen_box::config::load(&record.summary.worktree)
            .ok()
            .flatten()
            .and_then(|c| c.agent.roles)
            .unwrap_or(true);
        let ctx = LaunchContext {
            session_id: id,
            agent_session_id: &agent_session_id,
            title: &record.summary.title,
            prompt: record.prompt.as_deref(),
            hook_command: &hook_command,
            model: record.summary.model.as_deref(),
            effort: record.summary.effort.as_deref(),
            permissions: permissions.as_ref(),
            roles,
        };
        let args = if resume {
            adapter.resume_args(&ctx)
        } else {
            adapter.start_args(&ctx)
        };
        // Bac à sable : le PTY lance `koudmend box-run`, qui lance l'agent dans le conteneur.
        let (program, args, agent_env) = match sandbox {
            Some((sbx, image)) => {
                let run = self.sandbox_command(
                    id, &record, adapter, program, &args, &agent_env, &sbx, &image,
                )?;
                let (program, args) = self.services.box_run(&self.exe, run);
                let path = pty::agent_path();
                let program =
                    pty::find_in_path(&program.to_string_lossy(), &path).unwrap_or(program);
                (program, args, Vec::new())
            }
            None => (program.to_path_buf(), args, agent_env),
        };
        let generation = self.generations.fetch_add(1, Ordering::Relaxed);
        let weak: Weak<Self> = Arc::downgrade(self);
        let handle = tokio::runtime::Handle::current();
        let exit_id = id.to_owned();
        let path = pty::agent_path();
        let pty = Pty::spawn(
            pty::Command {
                program: &program,
                args: &args,
                cwd: &record.summary.worktree,
                path: &path,
                env: &agent_env,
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
            // Nouvelle sortie : la veille (dialogues, quota) la lit depuis son début, pas depuis
            // la position atteinte dans celle de l'agent précédent.
            entry.output_seen = 0;
            entry.generation = generation;
            entry.reports_state = adapter.reports_state();
        }
        // Agent sans argument de consigne : on la tape quand il est prêt.
        if !resume
            && adapter.types_prompt()
            && let Some(prompt) = record.prompt.clone()
        {
            let d = self.clone();
            let id = id.to_owned();
            tokio::spawn(async move { d.type_prompt_when_ready(&id, generation, &prompt).await });
        }
        Ok(())
    }

    /// Attend que l'agent ait fini d'afficher son accueil (1,5 s sans sortie), puis tape la
    /// consigne. Si l'écran montre un dialogue (confiance, choix), la consigne n'en est pas la
    /// réponse : on attend que l'utilisateur y réponde, puis un nouveau silence. Abandonne si
    /// l'agent a été relancé ou s'est arrêté entre-temps.
    async fn type_prompt_when_ready(&self, id: &str, generation: u64, prompt: &str) {
        // Début de la sortie où chercher un dialogue : ceux déjà répondus ne comptent plus.
        let mut mark = 0u64;
        loop {
            let Some(pty) = self.wait_quiet(id, generation).await else {
                return;
            };
            let (fresh, total) = pty.output_since(mark);
            let screen = koudmen_agents::strip_ansi(&fresh);
            if koudmen_agents::trust_prompt(&screen)
                .or_else(|| koudmen_agents::pending_choice(&screen))
                .is_none()
            {
                break;
            }
            let shown = now();
            mark = total;
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                let Some(pty) = self.live_pty(id, generation) else {
                    return;
                };
                if pty.last_input() >= shown {
                    break;
                }
            }
        }
        let hooks = lock(&self.sessions).get_mut(id).is_some_and(|e| {
            e.prompted = false;
            e.reports_state
        });
        if let Err(e) = self.send_message(id, prompt).await {
            tracing::warn!(%id, "consigne : {e}");
            return;
        }
        if !hooks {
            return;
        }
        // Un agent qui finit de démarrer peut perdre l'Entrée : la consigne reste alors dans sa
        // zone de saisie. On la redonne tant qu'il n'a rien pris, sauf si quelqu'un tape.
        for _ in 0..5 {
            let Some(typed) = self.live_pty(id, generation).map(|p| p.last_input()) else {
                return;
            };
            tokio::time::sleep(Duration::from_secs(3)).await;
            let Some(pty) = self.live_pty(id, generation) else {
                return;
            };
            let prompted = lock(&self.sessions).get(id).is_none_or(|e| e.prompted);
            if prompted || pty.last_input() != typed {
                return;
            }
            if let Err(e) = pty.write(b"\r") {
                tracing::warn!(%id, "consigne : {e}");
                return;
            }
        }
        tracing::warn!(%id, "consigne tapée, mais l'agent ne l'a pas prise");
    }

    /// PTY de la session tant qu'elle tourne avec cette génération d'agent.
    fn live_pty(&self, id: &str, generation: u64) -> Option<Arc<Pty>> {
        lock(&self.sessions)
            .get(id)
            .filter(|e| e.generation == generation && !e.record.summary.state.is_terminal())
            .and_then(|e| e.pty.clone())
    }

    /// Attend 1,5 s sans sortie de l'agent (15 s au plus).
    async fn wait_quiet(&self, id: &str, generation: u64) -> Option<Arc<Pty>> {
        let (mut seen, mut quiet) = (0u64, 0u32);
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let pty = self.live_pty(id, generation)?;
            let (fresh, now_seen) = pty.output_since(seen);
            seen = now_seen;
            quiet = if fresh.is_empty() { quiet + 1 } else { 0 };
            if seen > 0 && quiet >= 6 {
                break;
            }
        }
        self.live_pty(id, generation)
    }

    /// Prépare le bundle du bac à sable ; renvoie les arguments de `koudmend box-run`.
    #[allow(clippy::too_many_arguments)]
    #[cfg(target_os = "linux")]
    fn sandbox_command(
        &self,
        id: &str,
        record: &SessionRecord,
        adapter: &dyn AgentAdapter,
        program: &std::path::Path,
        args: &[String],
        env: &[(String, String)],
        sandbox: &koudmen_box::config::Sandbox,
        image: &koudmen_box::image::Image,
    ) -> Result<Vec<String>> {
        let wt = &record.summary.worktree;
        let git_dir = koudmen_git::git(
            wt,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .map_err(err)?;
        let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME absent")?);
        let host = koudmen_box::runner::host()?;
        // Claude Code : le binaire de l'hôte est monté ; un autre agent vient de l'image.
        let binary = (adapter.name() == "claude")
            .then(|| program.canonicalize().unwrap_or(program.to_path_buf()));
        let data = koudmen_proto::data_dir().ok_or("dossier de données introuvable")?;
        // Le binaire monté est en lecture seule : Claude Code ne doit pas tenter de se mettre à
        // jour (« Auto-update failed » à chaque lancement). L'hôte s'en charge.
        let mut env = env.to_vec();
        if binary.is_some() {
            env.push(("DISABLE_AUTOUPDATER".into(), "1".into()));
        }
        let ctx = koudmen_box::sandbox::Context {
            worktree: wt,
            git_dir: std::path::Path::new(&git_dir),
            home: &home,
            agent_binary: binary.as_deref(),
            koudmend: &self.exe,
            token: &data.join("token"),
            program: adapter.program(),
            args,
            env: &env,
        };
        let spec = koudmen_box::sandbox::plan(sandbox, image, &host, &ctx);
        let container = format!("agent-{id}");
        let bundle = self.config.box_dir.join("bundles").join(&container);
        koudmen_box::bundle::write(&bundle, &spec).map_err(err)?;
        Ok(vec![
            "box-run".into(),
            bundle.to_string_lossy().into_owned(),
            container,
            self.config
                .box_dir
                .join("state")
                .to_string_lossy()
                .into_owned(),
        ])
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg(not(target_os = "linux"))]
    fn sandbox_command(
        &self,
        _: &str,
        _: &SessionRecord,
        _: &dyn AgentAdapter,
        _: &std::path::Path,
        _: &[String],
        _: &[(String, String)],
        _: &koudmen_box::config::Sandbox,
        _: &koudmen_box::image::Image,
    ) -> Result<Vec<String>> {
        Err("bac à sable disponible sous Linux et WSL2 seulement".into())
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
        // `next` n'est qu'une proposition : l'état a pu être fixé avant (PR mergée, nettoyage).
        let state = self.record(id).map(|r| r.summary.state).ok();
        tracing::info!(%id, ?state, "agent terminé");
    }

    pub async fn resume_session(
        self: &Arc<Self>,
        id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        self.relaunch(id, true, cols, rows).await
    }

    /// Change l'agent, le modèle ou l'effort d'une session, puis la relance dans son worktree.
    /// Même agent : la conversation est reprise avec les nouveaux réglages. Autre agent : il
    /// repart de la consigne d'origine et de l'état du worktree.
    pub async fn switch_agent(
        self: &Arc<Self>,
        id: &str,
        choice: AgentChoice,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        let mut record = self.record(id)?;
        if record.summary.state == SessionState::Done {
            return Err("Session terminée : crée-en une nouvelle.".into());
        }
        let agent = choice
            .agent
            .filter(|a| !a.trim().is_empty())
            .map(|a| a.trim().to_owned())
            .unwrap_or_else(|| record.summary.agent.clone());
        let adapter = self.adapter(&agent);
        let path = pty::agent_path();
        pty::find_in_path(adapter.program(), &path)
            .ok_or_else(|| format!("agent introuvable : `{}`", adapter.program()))?;
        let same = adapter.name() == record.summary.agent;
        if !record.summary.state.is_terminal() {
            self.stop_session(id, "Changement d'agent…").await?;
        }
        record.summary.agent = adapter.name().to_owned();
        record.summary.model = choice.model.filter(|m| !m.trim().is_empty());
        record.summary.effort = choice.effort.filter(|e| !e.trim().is_empty());
        if !same {
            let base = self.base_of(&record.summary);
            record.prompt = Some(handoff_prompt(
                &record.summary.branch,
                &base,
                record.prompt.as_deref().unwrap_or_default(),
            ));
            record.agent_session_id = adapter
                .reports_state()
                .then(|| uuid::Uuid::new_v4().to_string());
        }
        self.store.update_agent(&record).await.map_err(err)?;
        if let Some(e) = lock(&self.sessions).get_mut(id) {
            e.record.summary.agent = record.summary.agent.clone();
            e.record.summary.model = record.summary.model.clone();
            e.record.summary.effort = record.summary.effort.clone();
            e.record.prompt = record.prompt.clone();
            e.record.summary.prompt = record.prompt.clone();
            e.record.agent_session_id = record.agent_session_id.clone();
            e.transcript = None;
        }
        self.journal_add(
            id,
            "agent",
            serde_json::json!({
                "agent": record.summary.agent,
                "model": record.summary.model,
                "effort": record.summary.effort,
            }),
        )
        .await;
        self.relaunch(id, same, cols, rows).await
    }

    /// Relance l'agent d'une session arrêtée : reprise de la conversation, ou nouveau départ.
    async fn relaunch(
        self: &Arc<Self>,
        id: &str,
        resume: bool,
        cols: u16,
        rows: u16,
    ) -> Result<SessionSummary> {
        if self.record(id)?.summary.state.can_resume() {
            self.check_capacity()?;
            self.bring_back(id).await?;
        }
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
        let box_config = koudmen_box::config::load(&record.summary.worktree)?.unwrap_or_default();
        if !box_config.services.is_empty() || box_config.sandbox.is_some() {
            self.set_state(
                id,
                SessionState::Preparing,
                Some("Préparation des services…".into()),
            )
            .await;
            let (d, sid) = (self.clone(), id.to_owned());
            tokio::spawn(async move { d.prepare_and_launch(&sid, resume, cols, rows).await });
            return self.record(id).map(|r| r.summary);
        }
        self.launch(id, adapter.as_ref(), &program, resume, cols, rows)?;
        self.mark_launched(id, resume, adapter.reports_state(), None)
            .await;
        self.sessions()
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("session inconnue : {id}"))
    }

    /// État d'un agent qui vient d'être lancé. Toujours par Running : depuis Stopped, Failed ou
    /// Preparing, c'est le seul passage permis.
    async fn mark_launched(
        &self,
        id: &str,
        resume: bool,
        reports_state: bool,
        note: Option<String>,
    ) {
        let (state, why) = launched_state(resume, reports_state, note.clone());
        self.set_state(id, SessionState::Running, note).await;
        if state != SessionState::Running {
            self.set_state(id, state, why).await;
        }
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

    /// Démarre les services de la session, puis lance (ou relance) l'agent avec leur accès.
    async fn prepare_and_launch(self: &Arc<Self>, id: &str, resume: bool, cols: u16, rows: u16) {
        let Ok(record) = self.record(id) else { return };
        let s = record.summary;
        let box_config = match koudmen_box::config::load(&s.worktree) {
            Ok(c) => c.unwrap_or_default(),
            Err(e) => {
                self.set_state(id, SessionState::Failed, Some(e)).await;
                return;
            }
        };
        let wanted = box_config.services;
        let set_services = |d: &Self, list: Vec<ServiceInfo>| {
            if let Some(e) = lock(&d.sessions).get_mut(id) {
                e.record.summary.services = list;
            }
            d.publish_session(id);
        };
        let mut infos: Vec<ServiceInfo> = wanted
            .iter()
            .map(|(name, svc)| ServiceInfo {
                name: name.clone(),
                container: crate::services::container_id(name, id),
                image: svc.image.clone(),
                port: None,
                shared: svc.scope == koudmen_box::config::Scope::Project,
                state: ServiceState::Starting,
                error: None,
            })
            .collect();
        set_services(self, infos.clone());
        let mut env = Vec::new();
        let mut note = None;
        for (i, (name, svc)) in wanted.iter().enumerate() {
            let why = format!("Démarrage de {name} ({})…", svc.image);
            self.set_state(id, SessionState::Preparing, Some(why)).await;
            let weak = Arc::downgrade(self);
            let on_exit = move |container: String, code: Option<i32>| {
                if let Some(d) = weak.upgrade() {
                    d.service_exited(&container, code);
                }
            };
            match self
                .services
                .start(id, &s.project_id, name, svc, on_exit)
                .await
            {
                Ok(started) => {
                    env.extend(started.env);
                    infos[i] = started.info;
                }
                Err(e) if !koudmen_box::supported() => {
                    infos[i].state = ServiceState::Failed;
                    infos[i].error = Some(e.clone());
                    note = Some(format!("Services ignorés : {e}"));
                }
                Err(e) => {
                    infos[i].state = ServiceState::Failed;
                    infos[i].error = Some(e.clone());
                    set_services(self, infos);
                    self.services.release(id);
                    self.set_state(
                        id,
                        SessionState::Failed,
                        Some(format!("Service {name} : {e}")),
                    )
                    .await;
                    return;
                }
            }
            set_services(self, infos.clone());
        }
        // Bac à sable de l'agent : son image doit être là avant le lancement.
        let mut sandbox = None;
        if let Some(sbx) = box_config.sandbox {
            if koudmen_box::sandbox_supported() {
                let why = format!("Préparation du bac à sable ({})…", sbx.image);
                self.set_state(id, SessionState::Preparing, Some(why)).await;
                match self.services.image(&sbx.image).await {
                    Ok(image) => sandbox = Some((sbx, image)),
                    Err(e) => {
                        self.services.release(id);
                        self.set_state(
                            id,
                            SessionState::Failed,
                            Some(format!("Bac à sable : {e}")),
                        )
                        .await;
                        return;
                    }
                }
            } else {
                note = Some("Bac à sable ignoré : Linux et WSL2 seulement".into());
            }
        }
        if let Some(e) = lock(&self.sessions).get_mut(id) {
            e.agent_env = env;
            e.record.summary.sandbox = sandbox.as_ref().map(|(sbx, _)| sbx.image.clone());
            e.sandbox = sandbox;
        }
        let adapter = self.adapter(&s.agent);
        let path = pty::agent_path();
        let launched = pty::find_in_path(adapter.program(), &path)
            .ok_or_else(|| format!("agent introuvable : `{}`", adapter.program()))
            .and_then(|program| self.launch(id, adapter.as_ref(), &program, resume, cols, rows));
        match launched {
            Ok(()) => {
                self.mark_launched(id, resume, adapter.reports_state(), note)
                    .await
            }
            Err(e) => {
                self.services.release(id);
                self.set_state(id, SessionState::Failed, Some(e)).await;
            }
        }
    }

    /// Un conteneur de service s'est arrêté.
    fn service_exited(&self, container: &str, code: Option<i32>) {
        self.services.forget(container);
        let mut touched = Vec::new();
        for (id, e) in lock(&self.sessions).iter_mut() {
            let live = !e.record.summary.state.is_terminal();
            for info in e
                .record
                .summary
                .services
                .iter_mut()
                .filter(|i| i.container == container)
            {
                // Arrêt voulu (session finie, code 0) ou panne pendant que la session tourne.
                let failed = live && code != Some(0);
                info.state = if failed {
                    ServiceState::Failed
                } else {
                    ServiceState::Stopped
                };
                if failed {
                    info.error = Some(format!(
                        "arrêté (code {})",
                        code.map_or("?".into(), |c| c.to_string())
                    ));
                }
                touched.push(id.clone());
            }
        }
        for id in touched {
            self.publish_session(&id);
        }
    }

    /// Contenu de `koudmen.toml` du projet.
    pub fn box_config(&self, project_id: &str) -> Result<String> {
        let project = self
            .projects()
            .into_iter()
            .find(|p| p.id == project_id)
            .ok_or_else(|| format!("projet inconnu : {project_id}"))?;
        Ok(std::fs::read_to_string(project.path.join("koudmen.toml")).unwrap_or_default())
    }

    pub async fn stop_all(&self) {
        let ids: Vec<String> = self
            .sessions()
            .into_iter()
            .filter(|s| !s.state.is_terminal())
            .map(|s| s.id)
            .collect();
        for id in ids {
            let _ = self.stop_session(&id, DAEMON_STOPPED).await;
        }
        self.services.release_all();
    }

    pub async fn remove_session(&self, id: &str) -> Result<()> {
        self.kill_shells(id);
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
        if summary.project_id == FREE_PROJECT {
            // Dossier hors projet : retiré s'il est vide, gardé sinon (rien ne s'y perd).
            let _ = std::fs::remove_dir(&summary.worktree);
        } else if let Some(repo) = repo {
            let (path, branch) = (summary.worktree.clone(), summary.branch.clone());
            tokio::task::spawn_blocking(move || worktree::remove(&repo, &path, &branch))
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
        if summary.fiche.is_some() || summary.planning {
            self.rebuild_plan(&summary.project_id);
        }
        tracing::info!(%id, "session retirée (branche conservée)");
        Ok(())
    }

    /// Événement de hook envoyé par l'agent (`koudmend hook`).
    pub async fn hook(
        self: &Arc<Self>,
        id: &str,
        event: &str,
        message: Option<&str>,
        transcript: Option<&str>,
    ) -> Result<()> {
        let alive = lock(&self.sessions)
            .get(id)
            .is_some_and(|e| e.pty.is_some() && !e.record.summary.state.is_terminal());
        if !alive {
            return Ok(());
        }
        if let Some(t) = transcript
            && let Some(e) = lock(&self.sessions).get_mut(id)
        {
            e.transcript = Some(PathBuf::from(t));
        }
        if matches!(event, "Stop" | "Notification") {
            self.refresh_usage(id).await;
            // Claude Code écrit la ligne finale de la réponse juste après le hook : second relevé.
            let (d, sid) = (self.clone(), id.to_owned());
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                d.refresh_usage(&sid).await;
            });
        }
        if event == "UserPromptSubmit"
            && let Some(e) = lock(&self.sessions).get_mut(id)
        {
            e.prompted = true;
        }
        let content = serde_json::json!({ "event": event, "message": message });
        if let Err(e) = self.store.add_event(id, "hook", &content, now()).await {
            tracing::warn!("journal : {e}");
        }
        // Limite d'usage : l'agent attend l'heure de reprise. La fin de son tour et ses rappels
        // d'inactivité ne disent rien de plus, et masqueraient cette attente.
        if matches!(event, "Stop" | "Notification") && self.quota_pending(id) {
            return Ok(());
        }
        let has_pr = lock(&self.sessions)
            .get(id)
            .is_some_and(|e| e.record.summary.pr.is_some());
        // Fin de tour, ou rappel d'inactivité de Claude Code, avec une PR : le relevé de la PR
        // dira où en est la session (sinon elle resterait « attend ton action »).
        let turn_over = event == "Stop"
            || event == "Notification" && message.is_some_and(koudmen_agents::is_idle_notice);
        if turn_over && has_pr {
            self.set_state(id, SessionState::PrOpen, Some(PR_CHECK.into()))
                .await;
            let (d, id) = (self.clone(), id.to_owned());
            tokio::spawn(async move {
                if let Err(e) = d.refresh_pr(&id).await {
                    tracing::warn!(%id, "relevé de la PR : {e}");
                }
            });
            return Ok(());
        }
        if let Some((state, mut why)) = hook_transition(event, message) {
            // Fin de tour d'une fiche sans PR : si l'agent l'a passée à « faite » et commitée,
            // c'est la suite qu'on annonce, plutôt qu'une réponse attendue.
            if event == "Stop" && self.fiche_committed(id).await {
                why = Some(koudmen_agents::FICHE_DONE_NOTICE.into());
            }
            self.set_state(id, state, why).await;
        }
        Ok(())
    }

    /// Recompte les tokens de la session dans son transcript.
    async fn refresh_usage(&self, id: &str) {
        let Some(path) = lock(&self.sessions)
            .get(id)
            .and_then(|e| e.transcript.clone())
        else {
            return;
        };
        let read = tokio::task::spawn_blocking(move || read_transcripts(&path)).await;
        let Ok(Ok(text)) = read else { return };
        let usage = koudmen_agents::transcript_usage(&text);
        let changed = match lock(&self.sessions).get_mut(id) {
            Some(e) if e.record.summary.usage != Some(usage) => {
                let before = e.record.summary.usage.replace(usage);
                Some((e.record.summary.project_id.clone(), before))
            }
            _ => None,
        };
        if let Some((project_id, before)) = changed {
            self.count_tokens(&project_id, before, usage).await;
            if let Err(e) = self.store.set_usage(id, &usage, now()).await {
                tracing::warn!(%id, "tokens : {e}");
            }
            self.publish_session(id);
        }
    }

    /// Suit l'inactivité des agents sans hooks, et guette les annonces de limite d'usage.
    pub fn watch_idle(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tick.tick().await;
                let Some(d) = weak.upgrade() else { return };
                let mut changes: Vec<_> = lock(&d.sessions)
                    .iter()
                    .filter(|(_, e)| !e.reports_state)
                    .filter_map(|(id, e)| {
                        let pty = e.pty.as_ref()?;
                        let idle = now().saturating_sub(pty.last_output());
                        let s = &e.record.summary;
                        // Un dialogue (confiance, choix, quota) attend une saisie : une interface
                        // qui se redessine ne veut pas dire que l'agent est reparti.
                        let dialog = s.state == SessionState::WaitingForUser
                            && s.attention
                                .as_deref()
                                .is_some_and(|a| !a.starts_with(koudmen_agents::IDLE_NOTICE));
                        if dialog && pty.last_input() < s.updated_at {
                            return None;
                        }
                        idle_transition(s.state, idle).map(|t| (id.clone(), t))
                    })
                    .collect();
                // Adresses locales des terminaux ajoutés (serveur de dev lancé à la main).
                let mut previews: Vec<String> = Vec::new();
                for (id, e) in lock(&d.sessions).iter_mut() {
                    for (sid, pty) in &e.shells {
                        let seen = e.shells_seen.get(sid).copied().unwrap_or(0);
                        let (fresh, now_seen) = pty.output_since(seen);
                        e.shells_seen.insert(sid.clone(), now_seen);
                        let screen = koudmen_agents::strip_ansi(&fresh);
                        if add_previews(&mut e.record.summary.previews, &screen) {
                            previews.push(id.clone());
                        }
                    }
                }
                // Limite d'usage de l'abonnement annoncée par l'agent : la session t'attend.
                for (id, e) in lock(&d.sessions).iter_mut() {
                    let Some(pty) = e
                        .pty
                        .as_ref()
                        .filter(|_| !e.record.summary.state.is_terminal())
                    else {
                        continue;
                    };
                    let (fresh, seen) = pty.output_since(e.output_seen);
                    e.output_seen = seen;
                    if fresh.is_empty() {
                        continue;
                    }
                    let screen = koudmen_agents::strip_ansi(&fresh);
                    if add_previews(&mut e.record.summary.previews, &screen) {
                        previews.push(id.clone());
                    }
                    if let Some(notice) = koudmen_agents::quota_notice(&screen)
                        .or_else(|| koudmen_agents::trust_prompt(&screen))
                        .or_else(|| koudmen_agents::pending_choice(&screen))
                        && e.record.summary.attention.as_deref() != Some(notice.as_str())
                    {
                        changes.push((id.clone(), (SessionState::WaitingForUser, Some(notice))));
                    }
                }
                for (id, (state, why)) in changes {
                    let quota = why
                        .clone()
                        .filter(|w| koudmen_agents::quota_notice(w).is_some());
                    // Notée d'abord : après, le pilote aurait pu déjà relancer l'agent, et la fin de
                    // son tour serait prise pour celle de la limite.
                    if let Some(notice) = quota {
                        d.note_quota(&id, &notice);
                    }
                    d.set_state(&id, state, why).await;
                }
                previews.dedup();
                for id in previews {
                    d.publish_session(&id);
                }
                d.advance_goals().await;
            }
        });
    }

    // ---- Objectifs ----

    fn goal(&self, id: &str) -> Result<Goal> {
        lock(&self.goals)
            .iter()
            .find(|g| g.id == id)
            .cloned()
            .ok_or_else(|| format!("objectif inconnu : {id}"))
    }

    /// Enregistre l'objectif (nouveau ou modifié) et le publie.
    async fn put_goal(&self, goal: Goal) {
        {
            let mut goals = lock(&self.goals);
            match goals.iter_mut().find(|g| g.id == goal.id) {
                Some(g) => *g = goal.clone(),
                None => goals.push(goal.clone()),
            }
        }
        if let Err(e) = self.store.save_goal(&goal).await {
            tracing::warn!(id = %goal.id, "enregistrement de l'objectif : {e}");
        }
        self.publish(Event::Goal {
            goal: Box::new(goal),
        });
    }

    pub async fn create_goal(
        self: &Arc<Self>,
        project_id: &str,
        text: &str,
        plan: bool,
    ) -> Result<Goal> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Décris l'objectif.".into());
        }
        if !self.projects().iter().any(|p| p.id == project_id) {
            return Err(format!("projet inconnu : {project_id}"));
        }
        let base = worktree::slugify(text);
        let ids: Vec<String> = self.goals().into_iter().map(|g| g.id).collect();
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
        let goal = Goal {
            id: id.clone(),
            project_id: project_id.to_owned(),
            text: text.to_owned(),
            status: if plan {
                GoalStatus::Planning
            } else {
                GoalStatus::Draft
            },
            tasks: Vec::new(),
            max_parallel: 2.min(self.config.max_sessions),
            error: None,
            created_at: now(),
        };
        self.put_goal(goal.clone()).await;
        if plan {
            self.spawn_planner(id);
        }
        Ok(goal)
    }

    pub async fn plan_goal(self: &Arc<Self>, id: &str) -> Result<()> {
        let mut goal = self.goal(id)?;
        if !matches!(goal.status, GoalStatus::Draft | GoalStatus::Failed) {
            return Err("Seul un objectif pas encore lancé se redécoupe.".into());
        }
        goal.status = GoalStatus::Planning;
        goal.error = None;
        self.put_goal(goal).await;
        self.spawn_planner(id.to_owned());
        Ok(())
    }

    /// Fait découper l'objectif par l'orchestrateur, en tâche de fond.
    fn spawn_planner(self: &Arc<Self>, id: String) {
        let d = self.clone();
        tokio::spawn(async move {
            let Ok(mut goal) = d.goal(&id) else { return };
            let Some(repo) = d
                .projects()
                .into_iter()
                .find(|p| p.id == goal.project_id)
                .map(|p| p.path)
            else {
                return;
            };
            let prompt = koudmen_orchestrator::planner_prompt(&goal.text);
            let (program, mut args) = d.config.planner.clone().unwrap_or_else(|| {
                (
                    "claude".into(),
                    ["--output-format", "json", "--permission-mode", "plan", "-p"]
                        .map(str::to_owned)
                        .to_vec(),
                )
            });
            args.push(prompt);
            let path = pty::agent_path();
            let result =
                tokio::task::spawn_blocking(move || -> std::result::Result<Vec<Task>, String> {
                    let program = pty::find_in_path(&program, &path)
                        .ok_or_else(|| format!("orchestrateur introuvable : `{program}`"))?;
                    let out = std::process::Command::new(program)
                        .args(&args)
                        .current_dir(&repo)
                        .env("PATH", &path)
                        .stdin(std::process::Stdio::null())
                        .output()
                        .map_err(err)?;
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    koudmen_orchestrator::parse_plan(&stdout).map_err(|e| {
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        let detail = stderr.lines().last().unwrap_or("").trim();
                        if detail.is_empty() {
                            e
                        } else {
                            format!("{e} ({detail})")
                        }
                    })
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            // L'objectif a pu être retiré pendant le découpage.
            if d.goal(&id).is_err() {
                return;
            }
            match result {
                Ok(tasks) => {
                    goal.tasks = tasks;
                    goal.status = GoalStatus::Draft;
                    goal.error = None;
                }
                Err(e) => {
                    goal.status = GoalStatus::Failed;
                    goal.error = Some(e);
                }
            }
            d.put_goal(goal).await;
        });
    }

    pub async fn update_goal(
        &self,
        id: &str,
        tasks: Vec<Task>,
        max_parallel: usize,
    ) -> Result<Goal> {
        let mut goal = self.goal(id)?;
        if goal.status == GoalStatus::Running || goal.status == GoalStatus::Done {
            return Err("Objectif déjà lancé : ses tâches ne changent plus.".into());
        }
        if !tasks.is_empty() {
            koudmen_orchestrator::validate(&tasks)?;
        }
        goal.tasks = tasks
            .into_iter()
            .map(|t| Task {
                session_id: None,
                ..t
            })
            .collect();
        goal.max_parallel = max_parallel.clamp(1, self.config.max_sessions);
        if goal.status == GoalStatus::Failed && !goal.tasks.is_empty() {
            goal.status = GoalStatus::Draft;
            goal.error = None;
        }
        self.put_goal(goal.clone()).await;
        Ok(goal)
    }

    pub async fn launch_goal(self: &Arc<Self>, id: &str) -> Result<()> {
        let mut goal = self.goal(id)?;
        if goal.status != GoalStatus::Draft {
            return Err("Seul un objectif découpé et pas encore lancé se lance.".into());
        }
        koudmen_orchestrator::validate(&goal.tasks)?;
        goal.status = GoalStatus::Running;
        self.put_goal(goal).await;
        self.advance_goals().await;
        Ok(())
    }

    pub async fn remove_goal(&self, id: &str) -> Result<()> {
        self.goal(id)?;
        self.store.remove_goal(id).await.map_err(err)?;
        lock(&self.goals).retain(|g| g.id != id);
        self.publish(Event::GoalRemoved { id: id.to_owned() });
        Ok(())
    }

    /// Lance les tâches prêtes des objectifs en cours ; marque les objectifs atteints.
    pub async fn advance_goals(self: &Arc<Self>) {
        let states: std::collections::HashMap<String, SessionState> = self
            .sessions()
            .into_iter()
            .map(|s| (s.id, s.state))
            .collect();
        for mut goal in self
            .goals()
            .into_iter()
            .filter(|g| g.status == GoalStatus::Running)
        {
            if koudmen_orchestrator::finished(&goal.tasks, &states) {
                goal.status = GoalStatus::Done;
                self.put_goal(goal).await;
                continue;
            }
            let active = koudmen_orchestrator::active(&goal.tasks, &states);
            let global_free = self.config.max_sessions.saturating_sub(self.live_count());
            let free = goal.max_parallel.saturating_sub(active).min(global_free);
            let ready = koudmen_orchestrator::ready(&goal.tasks, &states, free);
            if ready.is_empty() {
                continue;
            }
            for i in ready {
                let t = goal.tasks[i].clone();
                match self
                    .create_session(
                        &goal.project_id,
                        &t.title,
                        Some(t.prompt.clone()),
                        None,
                        AgentChoice {
                            agent: t.agent.clone(),
                            model: t.model.clone(),
                            effort: t.effort.clone(),
                        },
                        100,
                        30,
                    )
                    .await
                {
                    Ok(s) => goal.tasks[i].session_id = Some(s.id),
                    Err(e) => {
                        goal.error = Some(format!("tâche {} : {e}", i + 1));
                        break;
                    }
                }
            }
            self.put_goal(goal).await;
        }
    }

    // ---- Diff, messages, PR ----

    fn record(&self, id: &str) -> Result<SessionRecord> {
        lock(&self.sessions)
            .get(id)
            .map(|e| e.record.clone())
            .ok_or_else(|| format!("session inconnue : {id}"))
    }

    /// Branche de base de la session (celle du projet pour les sessions d'avant la 0.3).
    fn base_of(&self, s: &SessionSummary) -> String {
        if !s.base_branch.is_empty() {
            return s.base_branch.clone();
        }
        self.projects()
            .into_iter()
            .find(|p| p.id == s.project_id)
            .map_or_else(|| "main".into(), |p| p.base_branch)
    }

    async fn journal_add(&self, id: &str, kind: &str, content: serde_json::Value) {
        if let Err(e) = self.store.add_event(id, kind, &content, now()).await {
            tracing::warn!(%id, "journal : {e}");
        }
    }

    pub async fn diff(&self, id: &str) -> Result<Vec<DiffFile>> {
        let s = self.record(id)?.summary;
        if s.project_id == FREE_PROJECT {
            // Dossier sans Git : rien à comparer.
            return Ok(Vec::new());
        }
        let base = self.base_of(&s);
        tokio::task::spawn_blocking(move || diff::worktree_diff(&s.worktree, &base))
            .await
            .map_err(err)?
            .map_err(err)
    }

    /// Tape `text` dans le terminal de l'agent (collage encadré), puis Entrée.
    pub async fn send_message(&self, id: &str, text: &str) -> Result<()> {
        let pty = self
            .pty(id)
            .ok_or("L'agent ne tourne pas : reprends la session pour lui écrire.")?;
        let s = self.record(id)?.summary;
        // Une saisie dans le terminal depuis l'annonce : le dialogue a eu sa réponse (l'annonce
        // ne change qu'au prochain hook, qui peut tarder si aucune consigne n'est partie).
        if s.state == SessionState::WaitingForUser
            && s.attention
                .as_deref()
                .is_some_and(koudmen_agents::is_dialog_notice)
            && pty.last_input() < s.updated_at
        {
            // Texte puis Entrée validerait l'option par défaut (« No, exit » : l'agent s'arrête).
            return Err(
                "L'agent attend un choix dans son terminal (permission, confiance, réglage…) : \
                 un message validerait l'option par défaut. Réponds-y dans l'onglet Agent de \
                 l'interface."
                    .into(),
            );
        }
        let text = text.replace('\x1b', "");
        pty.write(format!("\x1b[200~{text}\x1b[201~").as_bytes())
            .map_err(err)?;
        // Laisse l'agent recevoir le collage avant la validation.
        tokio::time::sleep(Duration::from_millis(150)).await;
        pty.write(b"\r").map_err(err)?;
        // L'agent repart : « en cours » tout de suite, sans attendre son hook, pour qu'un
        // `koudmend session wait` lancé juste après ne lise pas l'état du tour précédent.
        if s.state == SessionState::WaitingForUser {
            self.set_state(id, SessionState::Running, None).await;
        }
        self.journal_add(id, "message", serde_json::json!({ "text": text }))
            .await;
        Ok(())
    }

    pub async fn journal(&self, id: &str) -> Result<Vec<JournalEntry>> {
        let events = self.store.events(id, 300).await.map_err(err)?;
        Ok(events
            .into_iter()
            .map(|(kind, c, at)| {
                let s = |k: &str| c.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                let text = match kind.as_str() {
                    "hook" if !s("message").is_empty() => {
                        format!("{} : {}", s("event"), s("message"))
                    }
                    "hook" => s("event"),
                    "état" if !s("attention").is_empty() => {
                        format!("{} — {}", s("state"), s("attention"))
                    }
                    "état" => s("state"),
                    _ => s("text"),
                };
                JournalEntry { kind, text, at }
            })
            .collect())
    }

    /// Compte GitHub dédié du projet (`[pilote].compte`), lu dans la branche de base ; sinon, le
    /// compte actif de `gh`.
    fn gh_account(&self, project_id: &str) -> Option<String> {
        self.base_config(project_id)
            .and_then(|c| c.pilote.compte)
            .filter(|a| !a.trim().is_empty())
    }

    /// Pousse la branche et ouvre la PR.
    pub async fn open_pr(self: &Arc<Self>, id: &str) -> Result<SessionSummary> {
        let record = self.record(id)?;
        let s = record.summary.clone();
        if s.project_id == FREE_PROJECT {
            return Err("Une session hors projet n'a ni Git ni PR.".into());
        }
        if s.pr.is_some() {
            return Err("La session a déjà une PR.".into());
        }
        if s.state.is_terminal() {
            return Err(
                "Reprends la session avant d'ouvrir sa PR : l'agent devra pouvoir corriger.".into(),
            );
        }
        let base = self.base_of(&s);
        let footer = format!(
            "---\nOuverte par Koudmen (session `{}`, agent {}).",
            s.id, s.agent
        );
        let fiche = s.fiche.clone();
        let planning = s.planning;
        let account = self.gh_account(&s.project_id);
        let (wt, branch, title, b) = (
            s.worktree.clone(),
            s.branch.clone(),
            s.title.clone(),
            base.clone(),
        );
        let (number, url) =
            tokio::task::spawn_blocking(move || -> std::io::Result<(u64, String)> {
                if !koudmen_git::git(&wt, &["status", "--porcelain"])?.is_empty() {
                    return Err(std::io::Error::other(format!(
                        "{NOT_COMMITTED} : demande à l'agent de commiter avant d'ouvrir la PR.",
                    )));
                }
                // La base telle que GitHub la voit : la branche locale peut être en retard, et la
                // PR montrerait alors des commits déjà mergés.
                let _ = koudmen_git::git(&wt, &["fetch", "origin", &b]);
                let remote = format!("origin/{b}");
                let against = if koudmen_git::git(
                    &wt,
                    &["rev-parse", "--verify", "--quiet", &remote],
                )
                .is_ok()
                {
                    remote
                } else {
                    b.clone()
                };
                let range = format!("{against}..HEAD");
                if koudmen_git::git(&wt, &["rev-list", "--count", &range])? == "0" {
                    return Err(std::io::Error::other(format!(
                        "{NO_COMMIT} {against} : rien à proposer."
                    )));
                }
                let commits = koudmen_git::git(&wt, &["log", "--reverse", "--format=%B", &range])?;
                let files = if planning {
                    koudmen_git::sync::changes(&wt, &against)?
                } else {
                    String::new()
                };
                let body = pr_body(&commits, fiche.as_deref(), &files, &footer);
                koudmen_git::git(&wt, &["push", "-u", "origin", &branch])?;
                koudmen_scm::open(
                    &wt,
                    &pty::agent_path(),
                    account.as_deref(),
                    &b,
                    &branch,
                    &title,
                    &body,
                )
            })
            .await
            .map_err(err)?
            .map_err(err)?;
        let pr = PullRequest {
            number,
            url: url.clone(),
            ..Default::default()
        };
        self.store.update_pr(id, Some(&pr)).await.map_err(err)?;
        if let Some(e) = lock(&self.sessions).get_mut(id) {
            e.record.summary.pr = Some(pr);
            e.evaluated = None;
        }
        self.journal_add(
            id,
            "pr",
            serde_json::json!({ "text": format!("PR #{number} ouverte : {url}") }),
        )
        .await;
        self.set_state(
            id,
            SessionState::PrOpen,
            Some(format!("PR #{number} · CI en cours")),
        )
        .await;
        let (d, sid) = (self.clone(), id.to_owned());
        tokio::spawn(async move {
            if let Err(e) = d.refresh_pr(&sid).await {
                tracing::warn!(id = %sid, "relevé de la PR : {e}");
            }
        });
        self.record(id).map(|r| r.summary)
    }

    /// Merge la PR ; le relevé suivant voit « mergée » et nettoie.
    pub async fn merge_pr(self: &Arc<Self>, id: &str) -> Result<()> {
        let project = self.record(id)?.summary.project_id;
        let method = self
            .base_config(&project)
            .and_then(|c| c.projet)
            .unwrap_or_default()
            .fusion;
        self.merge(id, method, None).await
    }

    /// Merge avec la méthode du projet ; `head` : seulement si c'est encore le commit de tête.
    async fn merge(
        self: &Arc<Self>,
        id: &str,
        method: koudmen_proto::MergeMethod,
        head: Option<String>,
    ) -> Result<()> {
        let s = self.record(id)?.summary;
        let pr = s.pr.ok_or("La session n'a pas de PR.")?;
        let (wt, account) = (s.worktree.clone(), self.gh_account(&s.project_id));
        tokio::task::spawn_blocking(move || {
            koudmen_scm::merge(
                &wt,
                &pty::agent_path(),
                account.as_deref(),
                pr.number,
                method,
                head.as_deref(),
            )
        })
        .await
        .map_err(err)?
        .map_err(err)?;
        self.journal_add(
            id,
            "pr",
            serde_json::json!({ "text": format!("PR #{} mergée par Koudmen", pr.number) }),
        )
        .await;
        self.refresh_pr(id).await
    }

    /// Relève la PR et applique la décision de `koudmen-scm`.
    pub async fn refresh_pr(self: &Arc<Self>, id: &str) -> Result<()> {
        let s = self.record(id)?.summary;
        let Some(number) = s.pr.as_ref().map(|p| p.number) else {
            return Ok(());
        };
        if s.state.is_terminal() {
            return Ok(());
        }
        let at_rest = |state: SessionState, attention: Option<&str>| match state {
            SessionState::PrOpen | SessionState::ReadyToMerge | SessionState::NeedsFix => true,
            // Fin de tour, inactivité, ou approbation attendue : rien de précis n'est demandé.
            SessionState::WaitingForUser => attention
                .is_some_and(|a| koudmen_agents::is_idle_notice(a) || koudmen_scm::is_pr_notice(a)),
            _ => false,
        };
        // L'agent commite, Koudmen pousse : ses commits partent dès qu'il est au repos.
        let resting = at_rest(s.state, s.attention.as_deref()) && !self.quota_pending(id);
        let known = s.pr.as_ref().map(|p| p.head.clone()).unwrap_or_default();
        let (wt, branch) = (s.worktree.clone(), s.branch.clone());
        let (pr, pushed) = tokio::task::spawn_blocking(move || {
            let head = koudmen_git::sync::head(&wt).unwrap_or_default();
            let mut pushed = None;
            if resting && !head.is_empty() && head != known {
                match koudmen_git::sync::sync(&wt, &branch) {
                    Ok(true) => pushed = koudmen_git::sync::head(&wt).ok(),
                    Ok(false) => {}
                    Err(e) => tracing::warn!(%branch, "push : {e}"),
                }
            }
            koudmen_scm::view(&wt, &pty::agent_path(), number).map(|pr| (pr, pushed))
        })
        .await
        .map_err(err)?
        .map_err(err)?;
        if let Some(head) = pushed {
            self.journal_add(
                id,
                "pr",
                serde_json::json!({ "text": format!("Commits poussés par Koudmen sur la PR #{number}") }),
            )
            .await;
            // GitHub met un instant à voir le push : ce relevé décrit encore l'ancien commit.
            if !pr.merged && !pr.closed && pr.head != head {
                self.set_state(
                    id,
                    SessionState::PrOpen,
                    Some(format!("PR #{number} · commits poussés, CI en cours")),
                )
                .await;
                return Ok(());
            }
        }
        if let Err(e) = self.store.update_pr(id, Some(&pr)).await {
            tracing::warn!(%id, "enregistrement de la PR : {e}");
        }
        let base = self.base_of(&s);
        let (state, last) = {
            let mut sessions = lock(&self.sessions);
            let Some(e) = sessions.get_mut(id) else {
                return Ok(());
            };
            e.record.summary.pr = Some(pr.clone());
            (e.record.summary.state, e.evaluated.clone())
        };
        let mut decision = koudmen_scm::decide(&pr, last.as_ref(), &base);
        // Relecteur (`[review]` de koudmen.toml) : chaque nouveau commit est relu, et la PR
        // n'est « prête » qu'une fois approuvée par lui.
        let review = self.review_config(&s);
        if review.is_some() && !pr.merged && !pr.closed && !pr.head.is_empty() {
            let current = s.review.as_ref().filter(|r| r.head == pr.head);
            let status = match current.map(|r| r.status) {
                None => {
                    self.spawn_review(id, &pr.head);
                    Some(ReviewStatus::Running)
                }
                status => status,
            };
            match status {
                Some(ReviewStatus::Running) if decision.state == SessionState::ReadyToMerge => {
                    decision.state = SessionState::PrOpen;
                    decision.attention = "Relecture en cours".into();
                }
                Some(ReviewStatus::ChangesRequested)
                    if decision.state == SessionState::ReadyToMerge =>
                {
                    decision.state = SessionState::NeedsFix;
                    decision.attention = REVIEW_FIX.into();
                }
                _ => {}
            }
        }
        // L'agent travaille ou attend une réponse : on n'interrompt pas, on réévaluera. Une
        // attente de simple fin de tour (ou d'inactivité) n'attend rien de précis : la PR décide.
        let idle = at_rest(state, s.attention.as_deref()) && !self.quota_pending(id);
        let final_state = matches!(decision.state, SessionState::Done | SessionState::Stopped);
        if !idle && !final_state {
            self.publish_session(id);
            return Ok(());
        }
        if decision.state == SessionState::NeedsFix {
            let attention = s.attention.as_deref().unwrap_or_default();
            // Son tour est fini, et la PR a toujours le même défaut.
            let over = attention == PR_CHECK || koudmen_agents::is_idle_notice(attention);
            self.fix_checked(id, decision.message.is_none() && over);
        }
        // Pilote en pause : aucun nouveau tour. Le problème reste à signaler à la reprise.
        if decision.message.is_some() && self.pilot_paused(&s) {
            self.set_state(id, decision.state, Some(decision.attention))
                .await;
            return Ok(());
        }
        // Mise de côté, et son worktree sert encore : la consigne partira à un prochain relevé.
        if decision.message.is_some()
            && let Err(e) = self.reachable(&s).await
        {
            let why = format!("{} ; en attente : {e}", decision.attention);
            self.set_state(id, decision.state, Some(why)).await;
            return Ok(());
        }
        if let Some(e) = lock(&self.sessions).get_mut(id) {
            e.evaluated = Some(pr.clone());
        }
        // Le worker repart : la session redevient « En cours » au prochain hook.
        if let Some(message) = &decision.message
            && self.take_fix(&s).await
            && let Err(e) = self.tell(id, message).await
        {
            tracing::warn!(%id, "message au worker : {e}");
        }
        match decision.state {
            SessionState::Done => self.cleanup_merged(id).await,
            SessionState::Stopped => {
                self.set_state(id, SessionState::Stopped, Some(decision.attention))
                    .await;
                if let Some(pty) = self.pty(id) {
                    pty.kill();
                }
            }
            state => self.set_state(id, state, Some(decision.attention)).await,
        }
        self.publish_session(id);
        Ok(())
    }

    /// `[review]` de la branche de base (un agent ne peut pas s'en dispenser), sinon du worktree.
    fn review_config(&self, s: &SessionSummary) -> Option<koudmen_box::config::Review> {
        if let Some(review) = self.base_config(&s.project_id).and_then(|c| c.review) {
            return Some(review);
        }
        koudmen_box::config::load(&s.worktree)
            .ok()
            .flatten()?
            .review
    }

    /// Relance le relecteur sur le commit de tête de la PR (action de l'interface).
    pub async fn review_session(self: &Arc<Self>, id: &str) -> Result<()> {
        let s = self.record(id)?.summary;
        let head =
            s.pr.as_ref()
                .map(|p| p.head.clone())
                .filter(|h| !h.is_empty())
                .ok_or("Pas de PR à relire : ouvre-la d'abord.")?;
        self.spawn_review(id, &head);
        Ok(())
    }

    /// Lance le relecteur headless sur `head`, en tâche de fond. Son avis est rangé dans la
    /// session ; des corrections demandées partent au worker s'il est au repos.
    fn spawn_review(self: &Arc<Self>, id: &str, head: &str) {
        let Ok(s) = self.record(id).map(|r| r.summary) else {
            return;
        };
        let config = self.review_config(&s).unwrap_or_default();
        let running = Review {
            head: head.to_owned(),
            status: ReviewStatus::Running,
            text: String::new(),
            at: now(),
        };
        if let Some(e) = lock(&self.sessions).get_mut(id) {
            e.record.summary.review = Some(running);
        }
        self.publish_session(id);
        let base = self.base_of(&s);
        let prompt = koudmen_orchestrator::review_prompt(&base, config.instructions.as_deref());
        let (program, mut args) = self.config.reviewer.clone().unwrap_or_else(|| {
            let mut args: Vec<String> = ["--output-format", "json", "--permission-mode", "plan"]
                .map(str::to_owned)
                .to_vec();
            if let Some(model) = &config.model {
                args.extend(["--model".to_owned(), model.clone()]);
            }
            args.push("-p".into());
            ("claude".to_owned(), args)
        });
        args.push(prompt);
        let (d, id, head, wt) = (self.clone(), id.to_owned(), head.to_owned(), s.worktree);
        tokio::spawn(async move {
            let path = pty::agent_path();
            let (status, text) = if let Some(program) = pty::find_in_path(&program, &path) {
                let run = tokio::process::Command::new(program)
                    .args(&args)
                    .current_dir(&wt)
                    .env("PATH", &path)
                    .stdin(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .output();
                match tokio::time::timeout(REVIEW_TIMEOUT, run).await {
                    Ok(Ok(out)) => {
                        koudmen_orchestrator::parse_review(&String::from_utf8_lossy(&out.stdout))
                    }
                    Ok(Err(e)) => (ReviewStatus::Failed, e.to_string()),
                    Err(_) => (
                        ReviewStatus::Failed,
                        "relecteur arrêté après 30 minutes sans avis".into(),
                    ),
                }
            } else {
                (
                    ReviewStatus::Failed,
                    format!("relecteur introuvable : `{program}`"),
                )
            };
            let review = Review {
                head: head.clone(),
                status,
                text: text.clone(),
                at: now(),
            };
            // Un commit plus récent a pu arriver : seul l'avis sur la tête courante compte.
            let state = {
                let mut sessions = lock(&d.sessions);
                let Some(e) = sessions.get_mut(&id) else {
                    return;
                };
                let current = e.record.summary.pr.as_ref().map(|p| p.head.as_str());
                if current != Some(head.as_str()) {
                    return;
                }
                e.record.summary.review = Some(review.clone());
                e.record.summary.state
            };
            if let Err(e) = d.store.update_review(&id, Some(&review)).await {
                tracing::warn!(%id, "enregistrement de la relecture : {e}");
            }
            d.journal_add(
                &id,
                "review",
                serde_json::json!({ "status": format!("{status:?}"), "text": text }),
            )
            .await;
            let idle = matches!(
                state,
                SessionState::PrOpen | SessionState::ReadyToMerge | SessionState::NeedsFix
            );
            if status == ReviewStatus::ChangesRequested && idle {
                let message = format!(
                    "Le relecteur de Koudmen demande des corrections sur ta PR. Corrige, \
                     vérifie et commite, sans pousser (Koudmen pousse à la fin de ton tour) :\n{text}"
                );
                // Mise de côté : son worktree se libère quand l'autre session a fini.
                while let Ok(s) = d.record(&id).map(|r| r.summary)
                    && d.reachable(&s).await.is_err()
                {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                let record = d.record(&id).map(|r| r.summary);
                if let Ok(s) = record
                    && d.take_fix(&s).await
                    && let Err(e) = d.tell(&id, &message).await
                {
                    tracing::warn!(%id, "message au worker : {e}");
                }
                d.set_state(&id, SessionState::NeedsFix, Some(REVIEW_FIX.into()))
                    .await;
            } else if status == ReviewStatus::Approved && state == SessionState::PrOpen {
                // Relecture finie : la décision PR/CI reprend la main.
                if let Err(e) = d.refresh_pr(&id).await {
                    tracing::warn!(%id, "PR : {e}");
                }
            }
            d.publish_session(&id);
        });
    }

    /// PR mergée : arrête l'agent, retire le worktree (s'il est propre) et la branche locale.
    async fn cleanup_merged(&self, id: &str) {
        let Ok(record) = self.record(id) else { return };
        let s = record.summary;
        // Marquée Done avant l'arrêt : la fin du processus ne la passera pas en erreur.
        self.set_state(id, SessionState::Done, Some("PR mergée, nettoyage…".into()))
            .await;
        if let Some(pty) = self.pty(id) {
            pty.kill();
        }
        let repo = self
            .projects()
            .into_iter()
            .find(|p| p.id == s.project_id)
            .map(|p| p.path);
        let Some(repo) = repo else { return };
        let (path, branch) = (s.worktree.clone(), s.branch.clone());
        let cleaned = tokio::task::spawn_blocking(move || {
            worktree::remove(&repo, &path, &branch)?;
            koudmen_git::git(&repo, &["branch", "-D", &branch])?;
            // La branche distante reste si le dépôt ne la supprime pas seul. Déjà supprimée :
            // sans effet.
            if let Err(e) = koudmen_git::git(&repo, &["push", "origin", "--delete", &branch]) {
                tracing::debug!(%branch, "branche distante : {e}");
            }
            Ok::<(), std::io::Error>(())
        })
        .await;
        let note = match cleaned {
            Ok(Ok(())) => "PR mergée, worktree et branche nettoyés".to_owned(),
            Ok(Err(e)) => format!("PR mergée ; worktree gardé : {e}"),
            Err(e) => format!("PR mergée ; nettoyage impossible : {e}"),
        };
        if let Some(e) = lock(&self.sessions).get_mut(id) {
            e.record.summary.attention = Some(note.clone());
        }
        let at = now();
        if let Err(e) = self
            .store
            .update_state(id, SessionState::Done, Some(&note), at)
            .await
        {
            tracing::warn!(%id, "{e}");
        }
        self.journal_add(id, "pr", serde_json::json!({ "text": note }))
            .await;
        // Une PR mergée change le plan (fiche faite, plan validé) : relu dans le dépôt.
        let known = lock(&self.plans).contains_key(&s.project_id);
        if known && let Err(e) = self.read_plan(&s.project_id, true).await {
            tracing::warn!(project = %s.project_id, "relecture du plan : {e}");
        }
    }

    fn publish_session(&self, id: &str) {
        if let Some(session) = lock(&self.sessions)
            .get(id)
            .map(|e| e.record.summary.clone())
        {
            self.publish(Event::Session {
                session: Box::new(session),
            });
        }
    }

    /// Relève les PR ouvertes chaque minute.
    pub fn watch_prs(self: &Arc<Self>, every: Duration) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            loop {
                tick.tick().await;
                let Some(d) = weak.upgrade() else { return };
                let ids: Vec<String> = d
                    .sessions()
                    .into_iter()
                    .filter(|s| s.pr.is_some() && !s.state.is_terminal())
                    .map(|s| s.id)
                    .collect();
                for id in ids {
                    if let Err(e) = d.refresh_pr(&id).await {
                        tracing::warn!(%id, "relevé de la PR : {e}");
                    }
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
        // Session finie : ses services s'arrêtent (les partagés, s'ils n'ont plus d'utilisateur).
        if state.is_terminal() {
            self.services.release(id);
        }
        // Terminée : le worktree s'en va, ses terminaux aussi.
        if state == SessionState::Done {
            self.kill_shells(id);
        }
        if let Err(e) = self
            .store
            .update_state(id, state, summary.attention.as_deref(), at)
            .await
        {
            tracing::warn!(%id, "enregistrement de l'état : {e}");
        }
        let state_name = serde_json::to_value(state).unwrap_or_default();
        self.journal_add(
            id,
            "état",
            serde_json::json!({ "state": state_name, "attention": summary.attention }),
        )
        .await;
        let linked = summary.fiche.is_some() || summary.planning;
        let project_id = summary.project_id.clone();
        self.publish(Event::Session {
            session: Box::new(summary),
        });
        if linked {
            self.rebuild_plan(&project_id);
        }
    }
}

const HANDOFF: &str = "Tu reprends une tâche commencée par un autre agent dans ce worktree";
const ORIGINAL: &str = "Consigne d'origine : ";

/// Consigne de l'agent qui reprend le travail du worktree. Celle qu'il reçoit garde la consigne
/// d'origine, pas la consigne de reprise d'un changement d'agent précédent.
/// État d'un agent qui vient d'être lancé. Une conversation reprise attend une consigne sans
/// rien faire, et un agent à hooks ne le signale qu'à son prochain tour : il est au repos, pas
/// « en cours » (sinon `koudmend session wait` attendrait pour rien). Les agents sans hooks
/// passent au repos par l'inactivité.
fn launched_state(
    resume: bool,
    reports_state: bool,
    note: Option<String>,
) -> (SessionState, Option<String>) {
    if resume && reports_state {
        let why = note.unwrap_or_else(|| koudmen_agents::RESUME_NOTICE.into());
        (SessionState::WaitingForUser, Some(why))
    } else {
        (SessionState::Running, note)
    }
}

/// Transcript de la conversation, suivi de ceux de ses sous-agents : Claude Code les écrit à part
/// (`<conversation>/subagents/agent-*.jsonl`), et leurs tokens comptent aussi.
fn read_transcripts(path: &std::path::Path) -> std::io::Result<String> {
    let mut text = std::fs::read_to_string(path)?;
    let Ok(dir) = std::fs::read_dir(path.with_extension("").join("subagents")) else {
        return Ok(text);
    };
    for file in dir.flatten().map(|f| f.path()) {
        if file.extension().is_some_and(|e| e == "jsonl")
            && let Ok(more) = std::fs::read_to_string(&file)
        {
            text.push('\n');
            text.push_str(&more);
        }
    }
    Ok(text)
}

fn handoff_prompt(branch: &str, base: &str, previous: &str) -> String {
    // Toutes les couches : une session peut en avoir accumulé plusieurs avant ce correctif.
    let mut original = previous;
    while let Some((_, inner)) = original
        .strip_prefix(HANDOFF)
        .and_then(|rest| rest.split_once(ORIGINAL))
    {
        original = inner;
    }
    format!(
        "{HANDOFF} (branche {branch}). Regarde où elle en est (`git status`, \
         `git log {base}..HEAD`, `git diff`) et termine-la. {ORIGINAL}{original}"
    )
}

/// Corps d'une PR ouverte par Koudmen : les messages de commit de la branche (pas la consigne
/// de l'agent), la fiche traitée, et pour la session bureau les fichiers du plan touchés.
fn pr_body(commits: &str, fiche: Option<&str>, files: &str, footer: &str) -> String {
    let mut body = String::new();
    if let Some(f) = fiche {
        body.push_str(&format!("Fiche `{f}`.\n\n"));
    }
    let commits = commits.trim();
    if !commits.is_empty() {
        body.push_str(commits);
        body.push_str("\n\n");
    }
    let files: Vec<String> = files
        .lines()
        .filter_map(|l| {
            let (status, path) = l.split_once('\t')?;
            let what = match status.chars().next()? {
                'A' => "ajouté",
                'D' => "supprimé",
                _ => "modifié",
            };
            Some(format!("- `{}` ({what})", path.replace('\t', " → ")))
        })
        .collect();
    if !files.is_empty() {
        body.push_str("Fichiers du plan :\n");
        body.push_str(&files.join("\n"));
        body.push_str("\n\nMerger cette PR vaut validation du plan.\n\n");
    }
    body.push_str(footer);
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_body_reads_the_commits() {
        let body = pr_body(
            "Écrire le plan\n\nTrois fiches.\n",
            None,
            "A\tdocs/taches/01-a.md\nM\tdocs/PLAN.md\n",
            "---\npied",
        );
        assert!(body.starts_with("Écrire le plan\n\nTrois fiches.\n\nFichiers du plan :"));
        assert!(body.contains("- `docs/taches/01-a.md` (ajouté)\n- `docs/PLAN.md` (modifié)"));
        assert!(body.ends_with("---\npied"));
        let body = pr_body("Faire A", Some("M00-01"), "", "pied");
        assert_eq!(body, "Fiche `M00-01`.\n\nFaire A\n\npied");
    }
    use koudmen_proto::FicheState;

    #[test]
    fn transcript_found_by_session_id() {
        let config = std::env::temp_dir().join(format!("koudmen-tr-{}", uuid::Uuid::new_v4()));
        let dir = config.join("projects/-home-moi-depot");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let id = uuid::Uuid::new_v4().to_string();
        let file = dir.join(format!("{id}.jsonl"));
        std::fs::write(&file, "{}").expect("transcript");
        assert_eq!(find_transcript(&config, &id), Some(file));
        assert_eq!(
            find_transcript(&config, &uuid::Uuid::new_v4().to_string()),
            None
        );
        assert_eq!(find_transcript(&config, ""), None);
        let _ = std::fs::remove_dir_all(config);
    }

    #[tokio::test]
    async fn resumed_session_really_waits() {
        let (d, repo) = daemon(Some(WAITING)).await;
        let p = d.add_project(repo).await.expect("projet");
        let s = d
            .create_session(&p.id, "Reprise", None, None, AgentChoice::default(), 80, 24)
            .await
            .expect("session");
        d.stop_session(&s.id, "essai").await.expect("arrêt");
        // La fin du processus arrêté arrive après coup ; elle ne doit pas tomber sur la reprise.
        tokio::time::sleep(Duration::from_millis(500)).await;
        // Depuis Stopped, le passage direct à WaitingForUser est refusé : il faut l'obtenir.
        d.mark_launched(&s.id, true, true, None).await;
        let after = d.record(&s.id).expect("session").summary;
        assert_eq!(after.state, SessionState::WaitingForUser);
        assert!(
            !after.state.can_resume(),
            "une seconde reprise lancerait un second agent"
        );
    }

    #[test]
    fn resumed_agent_with_hooks_is_idle() {
        let (state, why) = launched_state(true, true, None);
        assert_eq!(state, SessionState::WaitingForUser);
        assert!(why.is_some_and(|w| w.contains("Reprise")));
        // Nouveau départ (consigne tapée) ou agent sans hooks : en cours.
        assert_eq!(launched_state(false, true, None).0, SessionState::Running);
        assert_eq!(launched_state(true, false, None).0, SessionState::Running);
    }

    #[test]
    fn handoff_prompt_keeps_the_original_prompt() {
        let first = handoff_prompt("koudmen/x", "main", "Ajoute mul.");
        assert_eq!(
            first,
            "Tu reprends une tâche commencée par un autre agent dans ce worktree (branche \
             koudmen/x). Regarde où elle en est (`git status`, `git log main..HEAD`, `git diff`) \
             et termine-la. Consigne d'origine : Ajoute mul."
        );
        // Deuxième changement d'agent : la consigne n'est pas enveloppée deux fois.
        assert_eq!(handoff_prompt("koudmen/x", "main", &first), first);
        // Consigne déjà enveloppée plusieurs fois (enregistrée avant ce correctif).
        let nested = format!(
            "{HANDOFF} (branche b). {ORIGINAL}{HANDOFF} (branche b). {ORIGINAL}Ajoute mul."
        );
        assert_eq!(handoff_prompt("koudmen/x", "main", &nested), first);
        let quoted = "Cite « Consigne d'origine : » dans le README.";
        let again = handoff_prompt(
            "koudmen/x",
            "main",
            &handoff_prompt("koudmen/x", "main", quoted),
        );
        assert!(again.ends_with(&format!("{ORIGINAL}{quoted}")), "{again}");
    }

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

    /// Faux agent qui attend une saisie. `sort` existe partout ; `sleep` et `cat` manquent dans le
    /// PATH de Windows, sauf si les outils Unix de Git y sont.
    const WAITING: (&str, &[&str]) = ("sort", &[]);

    async fn daemon(agent: Option<(&str, &[&str])>) -> (Arc<Daemon>, PathBuf) {
        let store = Store::open_in_memory().await.expect("base");
        let d = Daemon::open(
            store,
            Config {
                addr: "127.0.0.1:1".into(),
                max_sessions: 1,
                agent_override: agent
                    .map(|(p, a)| (p.to_owned(), a.iter().map(|s| (*s).to_owned()).collect())),
                planner: None,
                reviewer: None,
                box_dir: std::env::temp_dir().join("koudmen-box-tests"),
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
            .create_session(&p.id, "x", None, None, AgentChoice::default(), 80, 24)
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
    async fn no_message_into_a_dialog() {
        let (d, repo) = daemon(Some(WAITING)).await;
        let p = d.add_project(repo).await.expect("projet");
        let s = d
            .create_session(
                &p.id,
                "Dialogue",
                None,
                None,
                AgentChoice::default(),
                80,
                24,
            )
            .await
            .expect("session");
        d.set_state(
            &s.id,
            SessionState::WaitingForUser,
            Some(koudmen_agents::TRUST_NOTICE.into()),
        )
        .await;
        let refus = d.send_message(&s.id, "bonjour").await.expect_err("refus");
        assert!(refus.contains("attend un choix"), "{refus}");
        // Réponse tapée dans le terminal (flèche bas) : le message part, même si l'annonce reste.
        d.pty(&s.id).expect("pty").write(b"\x1b[B").expect("saisie");
        d.send_message(&s.id, "bonjour")
            .await
            .expect("envoi après réponse");
        // Hors dialogue, le message part, et l'agent repart aussitôt.
        d.set_state(&s.id, SessionState::WaitingForUser, None).await;
        d.send_message(&s.id, "bonjour").await.expect("envoi");
        let after = d.record(&s.id).expect("session").summary;
        assert_eq!(after.state, SessionState::Running);
    }

    #[tokio::test]
    async fn free_sessions_and_pins() {
        let (d, repo) = daemon(Some(WAITING)).await;
        let p = d.add_project(repo).await.expect("projet");
        let s = d
            .create_session(
                FREE_PROJECT,
                "Question libre",
                None,
                None,
                AgentChoice::default(),
                80,
                24,
            )
            .await
            .expect("session hors projet");
        assert_eq!(s.project_id, FREE_PROJECT);
        assert!(s.branch.is_empty());
        assert!(s.worktree.is_dir());
        assert!(s.worktree.starts_with(d.free_root()));
        assert_eq!(d.projects().len(), 1, "le projet réservé reste caché");
        std::fs::write(s.worktree.join("notes.md"), "x").expect("écriture");
        assert_eq!(d.list_files(&s.id).await.expect("fichiers"), ["notes.md"]);
        // Ni Git ni PR : un diff vide, et un refus clair pour la PR.
        assert!(d.diff(&s.id).await.expect("diff").is_empty());
        let refus = d.open_pr(&s.id).await.expect_err("pas de PR");
        assert!(refus.contains("hors projet"), "{refus}");

        d.pin_session(&s.id, true).await.expect("épingle");
        assert!(d.sessions()[0].pinned);
        d.pin_project(&p.id, true).await.expect("épingle");
        assert!(d.projects()[0].pinned);

        d.stop_session(&s.id, "fin").await.expect("arrêt");
        d.remove_session(&s.id).await.expect("retrait");
        assert!(s.worktree.join("notes.md").exists(), "ses fichiers restent");
        let _ = std::fs::remove_dir_all(&s.worktree);
    }

    #[tokio::test]
    async fn shells_and_files() {
        let (d, repo) = daemon(Some(WAITING)).await;
        let p = d.add_project(repo).await.expect("projet");
        let s = d
            .create_session(&p.id, "Un", None, None, AgentChoice::default(), 80, 24)
            .await
            .expect("session");
        std::fs::write(s.worktree.join("nouveau.txt"), "bonjour\n").expect("écriture");

        let files = d.list_files(&s.id).await.expect("fichiers");
        assert!(files.contains(&"nouveau.txt".to_owned()), "{files:?}");
        assert_eq!(
            d.read_file(&s.id, "nouveau.txt").await.expect("lecture"),
            "bonjour\n"
        );
        for bad in ["../secret", "/etc/passwd", "a/../../b"] {
            assert!(d.read_file(&s.id, bad).await.is_err(), "{bad}");
        }

        let sh = d.open_shell(&s.id, 80, 24).expect("shell");
        assert_eq!(sh, format!("{}:1", s.id));
        assert!(d.pty(&sh).is_some());
        assert_eq!(d.sessions()[0].shells, vec![sh.clone()]);
        let sh2 = d.open_shell(&s.id, 80, 24).expect("shell 2");
        assert_eq!(sh2, format!("{}:2", s.id));
        d.close_shell(&sh).expect("fermeture");
        assert!(d.pty(&sh).is_none());
        assert_eq!(d.sessions()[0].shells, vec![sh2.clone()]);
        d.stop_session(&s.id, "fin").await.expect("arrêt");
        std::fs::remove_file(s.worktree.join("nouveau.txt")).expect("nettoyage");
        d.remove_session(&s.id).await.expect("retrait");
        assert!(d.pty(&sh2).is_none());
    }

    #[tokio::test]
    async fn agent_model_and_switch() {
        let (d, repo) = daemon(None).await;
        let p = d.add_project(repo).await.expect("projet");
        let choice = AgentChoice {
            agent: Some("git hash-object --stdin".into()),
            model: Some("m1".into()),
            effort: None,
        };
        let s = d
            .create_session(&p.id, "Un", Some("Fais X".into()), None, choice, 80, 24)
            .await
            .expect("session");
        assert_eq!((s.agent.as_str(), s.model.as_deref()), ("git", Some("m1")));

        // Autre agent : relancé dans le même worktree, avec une consigne de reprise.
        let s2 = d
            .switch_agent(
                &s.id,
                AgentChoice {
                    agent: Some("sort".into()),
                    model: None,
                    effort: Some("high".into()),
                },
                80,
                24,
            )
            .await
            .expect("changement");
        assert_eq!(s2.agent, "sort");
        assert_eq!((s2.model, s2.effort.as_deref()), (None, Some("high")));
        assert_eq!(s2.state, SessionState::Running);
        assert_eq!(s2.worktree, s.worktree);
        let record = d.record(&s.id).expect("session");
        assert!(record.prompt.unwrap_or_default().contains("Fais X"));
        assert!(d.pty(&s.id).is_some());

        // Agent absent : refus, la session continue.
        assert!(
            d.switch_agent(
                &s.id,
                AgentChoice {
                    agent: Some("pas-un-agent-koudmen".into()),
                    ..Default::default()
                },
                80,
                24
            )
            .await
            .is_err()
        );
        assert_eq!(d.sessions()[0].state, SessionState::Running);
        d.stop_session(&s.id, "fin").await.expect("arrêt");
    }

    #[tokio::test]
    async fn plan_fiches_and_bureau() {
        let (d, repo) = daemon(Some(WAITING)).await;
        let lot = repo.join("docs/taches/LOT1");
        std::fs::create_dir_all(&lot).expect("mkdir");
        let fiche = |id: &str, statut: &str, deps: &str| {
            format!(
                "---\nid: {id}\nlot: LOT1\ntitre: Fiche {id}\nstatut: {statut}\ndepend_de: [{deps}]\npoint_arret: non\n---\n## Objectif\n"
            )
        };
        std::fs::write(
            lot.join("00-plan.md"),
            "---\nlot: LOT1\nstatut: publie\n---\n",
        )
        .expect("plan");
        std::fs::write(lot.join("01-a.md"), fiche("LOT1-01", "faite", "")).expect("a");
        std::fs::write(lot.join("02-b.md"), fiche("LOT1-02", "a_faire", "LOT1-01")).expect("b");
        std::fs::write(lot.join("03-c.md"), fiche("LOT1-03", "a_faire", "LOT1-02")).expect("c");
        let git = |args: &[&str]| {
            let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t"];
            all.extend_from_slice(args);
            koudmen_git::git(&repo, &all).expect("git")
        };
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "fiches"]);
        let p = d.add_project(repo.clone()).await.expect("projet");
        let plan = d.plans().into_iter().next().expect("plan lu à l'ajout");
        assert_eq!(plan.fiches.len(), 3, "{:?}", plan.warnings);
        assert_eq!(plan.milestones, ["LOT1"]);
        assert_eq!(
            plan.fiche("LOT1-02").map(|f| f.state),
            Some(FicheState::Ready)
        );
        assert!(
            d.fiche_text(&p.id, "LOT1-03")
                .await
                .expect("texte")
                .contains("Objectif")
        );

        let err = d
            .start_fiche(&p.id, "LOT1-03", 80, 24)
            .await
            .expect_err("pas prête");
        assert!(err.contains("LOT1-02 (a_faire)"), "{err}");
        let s = d
            .start_fiche(&p.id, "LOT1-02", 80, 24)
            .await
            .expect("session");
        assert_eq!(s.fiche.as_deref(), Some("LOT1-02"));
        assert!(s.title.starts_with("LOT1-02 "));
        assert!(
            s.prompt
                .unwrap_or_default()
                .contains("docs/taches/LOT1/02-b.md")
        );
        let plan = d.read_plan_or_cached(&p.id, false).await.expect("plan");
        let f = plan.fiche("LOT1-02").expect("fiche");
        assert_eq!(
            (f.state, f.session_id.as_deref()),
            (FicheState::Running, Some(s.id.as_str()))
        );
        d.stop_session(&s.id, "fin").await.expect("arrêt");

        // Session bureau : une seule à la fois ; le lien survit à la relecture du dépôt.
        let b = d
            .start_planning(&p.id, Some("ajoute un export".into()), None, 80, 24)
            .await
            .expect("bureau");
        assert!(b.planning);
        assert!(b.prompt.unwrap_or_default().contains("ajoute un export"));
        let again = d
            .start_planning(&p.id, None, None, 80, 24)
            .await
            .expect_err("déjà ouverte");
        assert!(again.contains(&b.id), "{again}");
        let plan = d.read_plan(&p.id, true).await.expect("relecture");
        assert_eq!(plan.planning_session.as_deref(), Some(b.id.as_str()));
        assert!(
            plan.warnings.iter().any(|w| w.contains("non rapatriée")),
            "pas de remote"
        );
        d.stop_session(&b.id, "fin").await.expect("arrêt");
    }

    #[tokio::test]
    async fn capacity_stop_resume_and_remove() {
        let (d, repo) = daemon(Some(WAITING)).await;
        let p = d.add_project(repo).await.expect("projet");
        let s = d
            .create_session(&p.id, "Un", None, None, AgentChoice::default(), 80, 24)
            .await
            .expect("session");
        let e = d
            .create_session(&p.id, "Deux", None, None, AgentChoice::default(), 80, 24)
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
        d.hook(&s.id, "Notification", Some("permission"), None)
            .await
            .expect("hook");
        assert_eq!(state(&d), SessionState::WaitingForUser);
        assert_eq!(d.sessions()[0].attention.as_deref(), Some("permission"));
        d.stop_session(&s.id, "test").await.expect("arrêt");
        d.hook(&s.id, "PostToolUse", None, None)
            .await
            .expect("hook tardif");
        assert_eq!(state(&d), SessionState::Stopped);

        d.remove_session(&s.id).await.expect("retrait");
        assert!(d.sessions().is_empty());
        assert!(!s.worktree.exists());
    }
}
