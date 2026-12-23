//! Protocole interface ↔ daemon : un message JSON par ligne.
//!
//! Trois sortes de connexions TCP vers le daemon, toutes ouvertes par [`Request::Hello`]
//! (avec le jeton de session, voir [`read_token`]) :
//! - **commandes** : requêtes [`Request`] et réponses [`Response`], ligne à ligne ;
//! - **événements** : après [`Request::Subscribe`], le daemon n'envoie plus que des [`Event`] ;
//! - **terminal** : après [`Request::AttachTerminal`] et la réponse [`Response::Attached`],
//!   le daemon n'envoie plus que les octets bruts du PTY, et le client des [`TerminalInput`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Version du protocole, vérifiée à la connexion.
pub const PROTOCOL_VERSION: u32 = 11;

/// Projet réservé des sessions hors projet : chacune dans son propre dossier, sans Git.
pub const FREE_PROJECT: &str = "_libre";

/// Adresse TCP locale par défaut du daemon (Windows → WSL2).
pub const DEFAULT_ADDR: &str = "127.0.0.1:47321";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Hello {
        protocol: u32,
        token: String,
    },
    ListProjects,
    /// Ajoute un dépôt Git local comme projet (branche de base détectée).
    AddProject {
        path: PathBuf,
    },
    RemoveProject {
        id: String,
    },
    /// Nouveau projet depuis un dossier (mode projet) : dépôt Git neuf `<parent>/<name>` (parent
    /// du dossier source par défaut), besoins et maquettes copiés sous `docs/`, `koudmen.toml`,
    /// premier commit ; avec `github`, dépôt privé créé et poussé par `gh` ; avec `plan`, la
    /// session bureau démarre. Réponse : [`Response::ProjectAdded`].
    NewProject {
        name: String,
        source: PathBuf,
        #[serde(default)]
        parent: Option<PathBuf>,
        #[serde(default)]
        github: bool,
        #[serde(default)]
        plan: bool,
    },
    ListSessions,
    /// Crée un worktree `koudmen/<slug>` et y lance l'agent du projet.
    CreateSession {
        project_id: String,
        title: String,
        /// Consigne initiale transmise à l'agent.
        #[serde(default)]
        prompt: Option<String>,
        /// Branche de départ ; celle du projet si absente.
        #[serde(default)]
        base_branch: Option<String>,
        /// Agent (identifiant du catalogue ou commande) ; celui du projet si absent.
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        cols: u16,
        rows: u16,
    },
    StopSession {
        id: String,
    },
    /// Relance l'agent d'une session arrêtée, dans son worktree, en reprenant la conversation.
    ResumeSession {
        id: String,
        cols: u16,
        rows: u16,
    },
    /// Retire une session terminée et son worktree (la branche est conservée).
    RemoveSession {
        id: String,
    },
    /// Fait de cette connexion un flux terminal pour la session `id`.
    AttachTerminal {
        id: String,
    },
    /// Fait de cette connexion un flux d'événements ([`Event::Snapshot`] d'abord).
    Subscribe,
    /// Diff du worktree par rapport à sa branche de base (fichiers non suivis compris).
    GetDiff {
        id: String,
    },
    /// Tape un message dans le terminal de l'agent, puis Entrée (commentaire de revue…).
    SendMessage {
        id: String,
        text: String,
    },
    /// Pousse la branche et ouvre la PR (GitHub, par `gh`).
    OpenPr {
        id: String,
    },
    /// Merge la PR (squash), puis nettoie le worktree et la branche.
    MergePr {
        id: String,
    },
    /// Journal de la session : hooks, changements d'état, messages, PR.
    GetJournal {
        id: String,
    },
    /// Crée un objectif. Avec `plan`, l'orchestrateur le découpe en tâches (mode headless).
    CreateGoal {
        project_id: String,
        text: String,
        plan: bool,
    },
    /// Relance le découpage par l'orchestrateur.
    PlanGoal {
        id: String,
    },
    /// Remplace les tâches (avant lancement) et le parallélisme.
    UpdateGoal {
        id: String,
        tasks: Vec<Task>,
        max_parallel: usize,
    },
    /// Lance un worker par tâche prête, puis les suivantes au fil des merges.
    LaunchGoal {
        id: String,
    },
    RemoveGoal {
        id: String,
    },
    /// Plan du projet : fiches lues dans la branche de base. Avec `refresh`, la branche est
    /// d'abord rapatriée (`git fetch`) et les fiches relues ; la réponse est [`Response::Plan`].
    ListFiches {
        project_id: String,
        #[serde(default)]
        refresh: bool,
    },
    /// Texte d'une fiche (Markdown, en-tête compris), lu dans la branche de base.
    GetFiche {
        project_id: String,
        id: String,
    },
    /// Lance une session sur une fiche prête : la fiche sert de consigne ; agent, modèle et
    /// effort sont ceux de la fiche.
    StartFiche {
        project_id: String,
        id: String,
        cols: u16,
        rows: u16,
    },
    /// Lance la session « bureau » du projet : elle lit les sources et écrit plan et fiches,
    /// sans coder, puis ouvre la PR « Plan ». `note` s'ajoute à sa consigne.
    StartPlanning {
        project_id: String,
        #[serde(default)]
        note: Option<String>,
        cols: u16,
        rows: u16,
    },
    /// Mode pilote d'un projet : Koudmen enchaîne ses fiches sans clic. Réponse : [`Response::Plan`].
    Pilot {
        project_id: String,
        action: PilotAction,
    },
    /// Contenu de `koudmen.toml` du projet (vide s'il n'y en a pas).
    GetBoxConfig {
        project_id: String,
    },
    /// Agents du catalogue, avec ceux qui sont installés.
    ListAgents,
    /// Change l'agent, le modèle ou l'effort d'une session. Même agent : réglé dans la
    /// conversation quand il le permet ; sinon l'agent est relancé dans le même worktree.
    SwitchAgent {
        id: String,
        agent: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        cols: u16,
        rows: u16,
    },
    /// Relance l'agent relecteur sur la PR de la session.
    ReviewSession {
        id: String,
    },
    /// Ouvre un terminal (shell) dans le worktree de la session ; répond `Text` avec son
    /// identifiant, à passer à `AttachTerminal`.
    OpenShell {
        id: String,
        cols: u16,
        rows: u16,
    },
    /// Ferme un terminal ouvert par `OpenShell`.
    CloseShell {
        id: String,
    },
    /// Conversation de l'agent, lue dans son transcript (Claude Code).
    GetConversation {
        id: String,
    },
    /// Capture d'une adresse locale par un navigateur sans fenêtre, côté daemon.
    Screenshot {
        id: String,
        url: String,
    },
    /// Épingle (ou désépingle) un projet.
    PinProject {
        id: String,
        pinned: bool,
    },
    /// Épingle (ou désépingle) une session.
    PinSession {
        id: String,
        pinned: bool,
    },
    /// Fichiers du worktree (suivis et non ignorés).
    ListFiles {
        id: String,
    },
    /// Contenu d'un fichier du worktree (texte, 512 Kio au plus).
    ReadFile {
        id: String,
        path: String,
    },
    /// Envoyé par un hook de l'agent (`koudmend hook`).
    Hook {
        session_id: String,
        event: String,
        #[serde(default)]
        message: Option<String>,
        /// Transcript de la conversation (Claude Code), pour compter les tokens.
        #[serde(default)]
        transcript: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Welcome {
        protocol: u32,
        daemon_version: String,
        /// Nombre maximal de sessions actives en même temps.
        max_sessions: usize,
        /// Services de dev (koudmen-box) disponibles : Linux, WSL2, Mac à puce Apple (macOS 26).
        #[serde(default)]
        containers: bool,
        /// Description de l'hôte du daemon (« WSL2 · noyau 6.6 »).
        #[serde(default)]
        host: String,
    },
    Projects {
        projects: Vec<Project>,
    },
    ProjectAdded {
        project: Project,
    },
    Sessions {
        sessions: Vec<SessionSummary>,
    },
    SessionCreated {
        session: Box<SessionSummary>,
    },
    Ok,
    /// Suivie des octets bruts du PTY sur la même connexion.
    Attached {
        id: String,
    },
    /// Suivie des [`Event`] sur la même connexion.
    Subscribed,
    Diff {
        files: Vec<DiffFile>,
    },
    GoalCreated {
        goal: Box<Goal>,
    },
    Text {
        text: String,
    },
    Journal {
        entries: Vec<JournalEntry>,
    },
    Agents {
        agents: Vec<AgentInfo>,
    },
    Files {
        files: Vec<String>,
    },
    Conversation {
        messages: Vec<ChatMessage>,
    },
    /// Image PNG, en base64.
    Image {
        png: String,
    },
    Plan {
        plan: Box<Plan>,
    },
    Error {
        message: String,
    },
}

/// Ce que le daemon pousse aux abonnés.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// État complet, envoyé à l'abonnement.
    Snapshot {
        projects: Vec<Project>,
        sessions: Vec<SessionSummary>,
        #[serde(default)]
        goals: Vec<Goal>,
        /// Plans des projets qui ont des fiches.
        #[serde(default)]
        plans: Vec<Plan>,
    },
    Projects {
        projects: Vec<Project>,
    },
    Session {
        session: Box<SessionSummary>,
    },
    SessionRemoved {
        id: String,
    },
    Goal {
        goal: Box<Goal>,
    },
    GoalRemoved {
        id: String,
    },
    /// Plan d'un projet relu (fiches, états, session bureau).
    Plan {
        plan: Box<Plan>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    /// L'orchestrateur découpe l'objectif.
    Planning,
    /// Tâches proposées, à relire avant lancement.
    #[default]
    Draft,
    Running,
    /// Toutes les tâches ont leur PR mergée.
    Done,
    /// Découpage impossible (voir `error`).
    Failed,
}

/// Une tâche d'un objectif : une session (worker) une fois lancée.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Task {
    pub title: String,
    /// Consigne donnée à l'agent.
    pub prompt: String,
    /// Indices (à partir de 0) des tâches à merger avant celle-ci.
    #[serde(default)]
    pub depends_on: Vec<usize>,
    /// Agent, modèle et effort de la tâche ; ceux du projet si absents.
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Goal {
    pub id: String,
    pub project_id: String,
    pub text: String,
    pub status: GoalStatus,
    pub tasks: Vec<Task>,
    /// Workers de l'objectif actifs en même temps, au plus.
    pub max_parallel: usize,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at: u64,
}

/// État d'une fiche, calculé par Koudmen à partir de son statut, de ses dépendances et des
/// sessions qui la portent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FicheState {
    /// Brouillon : pas encore publiée.
    Draft,
    /// À faire, mais des dépendances ne sont pas satisfaites (voir `Fiche::missing`).
    #[default]
    Waiting,
    /// À faire, dépendances satisfaites : peut être lancée.
    Ready,
    /// Une session Koudmen la porte, ou son statut dit « en cours ».
    Running,
    /// Bloquée par une question, ou en attente d'une décision.
    Blocked,
    /// Faite, avec un point d'arrêt ou sensible : attend ta validation avant ses dépendantes.
    ToValidate,
    /// Faite, relue ou validée.
    Done,
    /// Abandonnée.
    Abandoned,
}

/// Une fiche de tâche : un fichier Markdown du dépôt, avec un en-tête YAML.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Fiche {
    pub id: String,
    pub title: String,
    /// Chemin relatif à la racine du dépôt.
    pub path: String,
    /// Jalon (ou lot) qui groupe la fiche.
    #[serde(default)]
    pub milestone: Option<String>,
    /// Statut tel qu'écrit dans la fiche.
    pub status: String,
    pub state: FicheState,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Dépendances non satisfaites, avec leur motif (« M00-L01-06 (en_cours) »).
    #[serde(default)]
    pub missing: Vec<String>,
    /// Point d'arrêt : ta validation est attendue avant les fiches qui en dépendent.
    #[serde(default)]
    pub stop: bool,
    /// Zone sensible (sécurité, droits, données) : sa PR attend ta validation, quel que soit
    /// `[projet].validation`.
    #[serde(default)]
    pub sensitive: bool,
    /// Fiche de publication : elle prépare la PR de version, et sa validation crée la release.
    /// Version demandée, ou vide pour la suivante.
    #[serde(default)]
    pub publication: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// Dernière session Koudmen qui porte la fiche.
    #[serde(default)]
    pub session_id: Option<String>,
}

impl Fiche {
    /// Pourquoi la fiche demande ta validation dans tous les modes, s'il y a lieu.
    pub fn gate(&self) -> Option<&'static str> {
        match (self.sensitive, self.stop) {
            (true, true) => Some("fiche sensible, point d'arrêt"),
            (true, false) => Some("fiche sensible"),
            (false, true) => Some("point d'arrêt"),
            (false, false) => None,
        }
    }
}

/// Plan d'un projet : ses fiches, dans l'ordre du dépôt.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Plan {
    pub project_id: String,
    /// Dossier des fiches (`[projet].fiches` de `koudmen.toml`).
    pub dir: String,
    /// Référence Git lue (`origin/main`…).
    #[serde(default)]
    pub source: String,
    pub fiches: Vec<Fiche>,
    /// Jalons dans l'ordre de leur première fiche.
    #[serde(default)]
    pub milestones: Vec<String>,
    /// Lecture impossible (dossier absent, référence inconnue…).
    #[serde(default)]
    pub error: Option<String>,
    /// Fichiers écartés (en-tête illisible, identifiant en double), avec la raison.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Dernière session bureau du projet (qui écrit plan et fiches).
    #[serde(default)]
    pub planning_session: Option<String>,
    /// Mode pilote (1.7) : où en est l'enchaînement des fiches.
    #[serde(default)]
    pub pilot: Pilot,
    pub read_at: u64,
}

/// Ce que tu valides toi-même (`[projet].validation`). La publication l'est toujours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Validation {
    /// Chaque PR de fiche, avant son merge.
    ChaqueFiche,
    /// Chaque jalon, et les fiches à point d'arrêt.
    #[default]
    Jalons,
    /// Seulement les fiches à point d'arrêt et la publication.
    Publication,
}

/// Façon de merger une PR (`[projet].fusion`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MergeMethod {
    #[default]
    Squash,
    Merge,
    Rebase,
}

/// Ordre donné au pilote d'un projet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum PilotAction {
    /// Enchaîne les fiches (ou reprend après une pause).
    On,
    /// Rend la main : plus rien n'est lancé, ouvert ni mergé sans toi.
    Off,
    /// Laisse finir les tours en cours, n'en démarre plus.
    Pause,
    /// Valide le jalon en attente ou, avec `id`, une fiche (sa PR est mergée) ; `plan` : la PR
    /// de la session bureau.
    Validate {
        #[serde(default)]
        id: Option<String>,
    },
    /// Demande des corrections : la session bureau en fait de nouvelles fiches.
    Correct { text: String },
    /// Répond à la question d'une fiche : à son agent, ou au bureau pour une décision.
    Answer { fiche: String, text: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PilotStatus {
    #[default]
    Off,
    Running,
    Paused,
    /// Un jalon ou une fiche attend ta validation, et rien d'autre n'avance.
    Validation,
    /// Une question attend ta réponse, et rien d'autre n'avance.
    Question,
    /// Plafond du jour atteint.
    Capped,
    /// Limite d'usage de l'abonnement : reprise à `resume_at`.
    Quota,
    /// Plus de fiche prête.
    Idle,
}

/// Ce que le pilote attend de toi.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PilotQuestion {
    #[serde(default)]
    pub session_id: Option<String>,
    /// Fiche concernée ; `plan` pour la session bureau.
    pub fiche: String,
    pub text: String,
    /// `PilotAction::Validate` y répond (la PR est alors mergée) ; sinon, réponds à l'agent.
    #[serde(default)]
    pub can_validate: bool,
    /// Décision que le bureau te laisse : `PilotAction::Answer` y répond, sans session.
    #[serde(default)]
    pub decision: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Pilot {
    pub status: PilotStatus,
    /// Précision à afficher (motif d'arrêt, plafond, erreur).
    #[serde(default)]
    pub detail: Option<String>,
    /// Jalon en cours.
    #[serde(default)]
    pub milestone: Option<String>,
    /// Jalon terminé (ou à court de fiches) qui attend ta validation.
    #[serde(default)]
    pub awaiting: Option<String>,
    #[serde(default)]
    pub questions: Vec<PilotQuestion>,
    /// Fiches lancées et tokens consommés aujourd'hui (hors lectures du cache), et plafonds.
    #[serde(default)]
    pub fiches_today: u32,
    #[serde(default)]
    pub fiches_max: Option<u32>,
    #[serde(default)]
    pub tokens_today: u64,
    #[serde(default)]
    pub tokens_max: Option<u64>,
    /// Reprise prévue après une limite d'usage (secondes Unix).
    #[serde(default)]
    pub resume_at: Option<u64>,
    /// Issue GitHub du tableau de bord.
    #[serde(default)]
    pub dashboard: Option<String>,
}

impl Pilot {
    pub fn is_on(&self) -> bool {
        self.status != PilotStatus::Off
    }
}

impl Plan {
    pub fn fiche(&self, id: &str) -> Option<&Fiche> {
        self.fiches.iter().find(|f| f.id == id)
    }
}

/// Ce que le client envoie sur une connexion terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalInput {
    Input { data: Vec<u8> },
    Resize { cols: u16, rows: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub base_branch: String,
    /// Agent par défaut : `claude`, ou la commande d'un autre agent.
    pub agent: String,
    /// Gardé en haut de la colonne latérale.
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub branch: String,
    pub worktree: PathBuf,
    pub state: SessionState,
    /// Commande de l'agent (`claude`, `codex`…).
    pub agent: String,
    /// Démarrage, en secondes depuis l'époque Unix.
    pub started_at: u64,
    /// Dernier changement d'état, en secondes depuis l'époque Unix.
    #[serde(default)]
    pub updated_at: u64,
    /// Ce que l'agent attend (permission, question) ou la cause d'un arrêt.
    #[serde(default)]
    pub attention: Option<String>,
    /// Branche de départ du worktree.
    #[serde(default)]
    pub base_branch: String,
    #[serde(default)]
    pub pr: Option<PullRequest>,
    /// Tokens consommés (lus dans le transcript de l'agent).
    #[serde(default)]
    pub usage: Option<Usage>,
    /// Services de dev (koudmen-box) de la session, partagés par projet compris.
    #[serde(default)]
    pub services: Vec<ServiceInfo>,
    /// Image du bac à sable où tourne l'agent, s'il y en a un.
    #[serde(default)]
    pub sandbox: Option<String>,
    /// Modèle et effort choisis (sinon ceux de l'agent).
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// Dernière relecture de la PR par l'agent relecteur.
    #[serde(default)]
    pub review: Option<Review>,
    /// Consigne donnée à l'agent.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Terminaux ouverts dans le worktree (`OpenShell`).
    #[serde(default)]
    pub shells: Vec<String>,
    /// Gardée en haut de la colonne latérale.
    #[serde(default)]
    pub pinned: bool,
    /// Adresses locales vues dans ses terminaux (serveur de dev à prévisualiser).
    #[serde(default)]
    pub previews: Vec<String>,
    /// Fiche que porte la session (mode projet).
    #[serde(default)]
    pub fiche: Option<String>,
    /// Session « bureau » : écrit plan et fiches, sans coder.
    #[serde(default)]
    pub planning: bool,
    /// Corrections demandées à l'agent par le pilote (voir `[pilote].essais_par_fiche`).
    #[serde(default)]
    pub fixes: u32,
}

/// Un message de la conversation de l'agent : `user`, `assistant` ou `tool`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub text: String,
}

/// Un agent du catalogue (`agents.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub program: String,
    /// Trouvé dans le PATH du daemon.
    pub installed: bool,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    #[default]
    Running,
    Approved,
    ChangesRequested,
    Failed,
}

/// Avis de l'agent relecteur sur un commit de la PR.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Review {
    /// Commit relu.
    pub head: String,
    pub status: ReviewStatus,
    /// Ce que le relecteur a écrit (ou l'erreur).
    #[serde(default)]
    pub text: String,
    pub at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    /// Image en cours de tirage, ou service qui démarre.
    Starting,
    Running,
    Stopped,
    Failed,
}

/// Un conteneur de service, tel que la vue Conteneurs l'affiche.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub name: String,
    /// Identifiant du conteneur (`postgres-devis-export`).
    pub container: String,
    pub image: String,
    /// Port de l'hôte où il écoute.
    pub port: Option<u16>,
    /// Partagé par les sessions du projet (sinon propre à la session).
    pub shared: bool,
    pub state: ServiceState,
    #[serde(default)]
    pub error: Option<String>,
}

/// Tokens consommés par une session. Décompte : quota de l'abonnement (mode interactif).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
}

impl Usage {
    /// Tokens traités par le modèle, cache compris.
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    /// Tokens comptés dans les plafonds : les lectures du cache, relues à chaque tour, les
    /// noieraient.
    pub fn counted(&self) -> u64 {
        self.input + self.output + self.cache_write
    }
}

/// État de la CI d'une PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Checks {
    /// Aucune vérification déclarée.
    #[default]
    None,
    Pending,
    Passing,
    Failing,
}

/// La PR d'une session, telle que la forge la décrit au dernier relevé.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub merged: bool,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub checks: Checks,
    /// Vérifications en échec.
    #[serde(default)]
    pub failed: Vec<String>,
    /// Vérifications annulées ou jamais lancées, quand plus rien ne tourne.
    #[serde(default)]
    pub cancelled: Vec<String>,
    #[serde(default)]
    pub approved: bool,
    #[serde(default)]
    pub changes_requested: bool,
    /// Commentaires et revues (hors celles de Koudmen).
    #[serde(default)]
    pub comments: u32,
    #[serde(default)]
    pub conflicts: bool,
    /// Une approbation humaine est exigée par le dépôt et manque encore.
    #[serde(default)]
    pub review_required: bool,
    /// Le dépôt exige une branche à jour, et celle-ci est en retard sur sa base.
    #[serde(default)]
    pub behind: bool,
    /// Commit de tête de la branche.
    #[serde(default)]
    pub head: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: LineKind,
    /// Numéro dans l'ancienne version (absent pour une ligne ajoutée).
    pub old: Option<u32>,
    /// Numéro dans la nouvelle version (absent pour une ligne supprimée).
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFile {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    #[serde(default)]
    pub binary: bool,
    pub hunks: Vec<Hunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub kind: String,
    pub text: String,
    pub at: u64,
}

/// Machine à états d'une session.
///
/// Created → Preparing → Running ⇄ WaitingForUser → PrOpen → (NeedsFix → Running)
/// → ReadyToMerge → Done ; Stopped et Failed depuis n'importe quel état non terminal,
/// puis reprise (Running) depuis Stopped ou Failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Created,
    Preparing,
    Running,
    WaitingForUser,
    PrOpen,
    NeedsFix,
    ReadyToMerge,
    Done,
    Stopped,
    Failed,
}

impl SessionState {
    /// Plus d'agent vivant : Done, Stopped ou Failed.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Stopped | Self::Failed)
    }

    pub fn can_resume(self) -> bool {
        matches!(self, Self::Stopped | Self::Failed)
    }

    /// Transitions permises. Avant la PR, le chemin est linéaire ; ensuite, la CI, la revue et
    /// l'agent font aller et venir la session entre les états actifs.
    pub fn can_transition_to(self, next: Self) -> bool {
        use SessionState::*;
        if self.can_resume() && matches!(next, Running | Preparing) {
            return true;
        }
        if self.is_terminal() || self == next {
            return false;
        }
        match (self, next) {
            (_, Created) => false,
            (Created, Preparing) => true,
            (_, Preparing) => false,
            (_, Stopped | Failed) => true,
            (Created, _) => false,
            (Preparing, next) => next == Running,
            _ => true,
        }
    }
}

/// Dossier de données de Koudmen : base SQLite, jeton, réglages des agents.
///
/// `KOUDMEN_DATA_DIR` s'il est défini ; sinon `~/Library/Application Support/Koudmen` (macOS),
/// `%APPDATA%\Koudmen` (Windows) ou `$XDG_DATA_HOME/koudmen` (`~/.local/share/koudmen`).
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("KOUDMEN_DATA_DIR") {
        return Some(dir.into());
    }
    if cfg!(target_os = "macos") {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(home.join("Library/Application Support/Koudmen"))
    } else if cfg!(windows) {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Koudmen"))
    } else if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(PathBuf::from(xdg).join("koudmen"))
    } else {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(home.join(".local/share/koudmen"))
    }
}

/// Jeton de session écrit par le daemon (`<data_dir>/token`), ou `KOUDMEN_TOKEN`.
pub fn read_token() -> Option<String> {
    if let Ok(token) = std::env::var("KOUDMEN_TOKEN") {
        return Some(token);
    }
    let token = std::fs::read_to_string(data_dir()?.join("token")).ok()?;
    Some(token.trim().to_owned()).filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use SessionState::*;

    fn round_trip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(v: T) {
        let line = serde_json::to_string(&v).expect("sérialisation");
        assert!(!line.contains('\n'));
        assert_eq!(
            serde_json::from_str::<T>(&line).expect("désérialisation"),
            v
        );
    }

    fn summary() -> SessionSummary {
        SessionSummary {
            id: "fix-bug".into(),
            project_id: "api".into(),
            title: "Fix bug".into(),
            branch: "koudmen/fix-bug".into(),
            worktree: "/tmp/w/fix-bug".into(),
            state: WaitingForUser,
            agent: "claude".into(),
            started_at: 1_766_150_000,
            updated_at: 1_766_150_100,
            attention: Some("Claude needs your permission to use Bash".into()),
            base_branch: "main".into(),
            pr: Some(PullRequest {
                number: 414,
                url: "https://github.com/o/r/pull/414".into(),
                checks: Checks::Failing,
                failed: vec!["phpunit".into()],
                comments: 2,
                head: "abc".into(),
                ..Default::default()
            }),
            usage: Some(Usage {
                input: 10,
                output: 20,
                cache_read: 300,
                cache_write: 4,
            }),
            services: vec![ServiceInfo {
                name: "postgres".into(),
                container: "postgres-fix-bug".into(),
                image: "postgres:16".into(),
                port: Some(54321),
                shared: false,
                state: ServiceState::Running,
                error: None,
            }],
            sandbox: Some("debian:bookworm-slim".into()),
            model: None,
            effort: None,
            review: None,
            prompt: None,
            shells: Vec::new(),
            pinned: false,
            previews: Vec::new(),
            fiche: None,
            planning: false,
            fixes: 0,
        }
    }

    fn goal() -> Goal {
        Goal {
            id: "export-csv".into(),
            project_id: "api".into(),
            text: "Export CSV des devis".into(),
            status: GoalStatus::Running,
            tasks: vec![
                Task {
                    title: "Entité".into(),
                    prompt: "Ajoute le champ".into(),
                    depends_on: vec![],
                    session_id: Some("entite".into()),
                    ..Default::default()
                },
                Task {
                    title: "Endpoint".into(),
                    prompt: "Ajoute l'endpoint".into(),
                    depends_on: vec![0],
                    session_id: None,
                    ..Default::default()
                },
            ],
            max_parallel: 2,
            error: None,
            created_at: 1,
        }
    }

    fn project() -> Project {
        Project {
            id: "api".into(),
            name: "api".into(),
            path: "/home/j/code/api".into(),
            base_branch: "main".into(),
            agent: "claude".into(),
            pinned: false,
        }
    }

    #[test]
    fn every_message_round_trips() {
        let requests = [
            Request::Hello {
                protocol: 3,
                token: "t".into(),
            },
            Request::ListProjects,
            Request::AddProject { path: "/r".into() },
            Request::RemoveProject { id: "api".into() },
            Request::ListSessions,
            Request::CreateSession {
                project_id: "api".into(),
                title: "Fix bug".into(),
                prompt: Some("Corrige le bug".into()),
                base_branch: None,
                agent: None,
                model: None,
                effort: None,
                cols: 80,
                rows: 24,
            },
            Request::StopSession { id: "a".into() },
            Request::ResumeSession {
                id: "a".into(),
                cols: 80,
                rows: 24,
            },
            Request::RemoveSession { id: "a".into() },
            Request::AttachTerminal { id: "a".into() },
            Request::Subscribe,
            Request::GetDiff { id: "a".into() },
            Request::SendMessage {
                id: "a".into(),
                text: "Corrige\nça".into(),
            },
            Request::OpenPr { id: "a".into() },
            Request::MergePr { id: "a".into() },
            Request::GetJournal { id: "a".into() },
            Request::CreateGoal {
                project_id: "api".into(),
                text: "Export CSV".into(),
                plan: true,
            },
            Request::PlanGoal { id: "g".into() },
            Request::UpdateGoal {
                id: "g".into(),
                tasks: goal().tasks,
                max_parallel: 2,
            },
            Request::LaunchGoal { id: "g".into() },
            Request::RemoveGoal { id: "g".into() },
            Request::GetBoxConfig {
                project_id: "api".into(),
            },
            Request::Pilot {
                project_id: "api".into(),
                action: PilotAction::On,
            },
            Request::Pilot {
                project_id: "api".into(),
                action: PilotAction::Validate {
                    id: Some("012".into()),
                },
            },
            Request::Pilot {
                project_id: "api".into(),
                action: PilotAction::Correct {
                    text: "Le total est faux".into(),
                },
            },
            Request::Hook {
                session_id: "a".into(),
                event: "Notification".into(),
                message: Some("permission".into()),
                transcript: Some("/home/j/.claude/projects/x/abc.jsonl".into()),
            },
        ];
        requests.into_iter().for_each(round_trip);
        let responses = [
            Response::Welcome {
                protocol: 3,
                daemon_version: "0".into(),
                max_sessions: 4,
                containers: true,
                host: "WSL2 · noyau 6.6".into(),
            },
            Response::Text {
                text: "[services]".into(),
            },
            Response::Projects {
                projects: vec![project()],
            },
            Response::ProjectAdded { project: project() },
            Response::Sessions {
                sessions: vec![summary()],
            },
            Response::SessionCreated {
                session: Box::new(summary()),
            },
            Response::Ok,
            Response::Attached { id: "a".into() },
            Response::Subscribed,
            Response::Diff {
                files: vec![DiffFile {
                    path: "src/a.rs".into(),
                    added: 1,
                    removed: 1,
                    binary: false,
                    hunks: vec![Hunk {
                        header: "@@ -1 +1 @@".into(),
                        lines: vec![DiffLine {
                            kind: LineKind::Added,
                            old: None,
                            new: Some(1),
                            text: "fn a() {}".into(),
                        }],
                    }],
                }],
            },
            Response::GoalCreated {
                goal: Box::new(goal()),
            },
            Response::Journal {
                entries: vec![JournalEntry {
                    kind: "hook".into(),
                    text: "Stop".into(),
                    at: 3,
                }],
            },
            Response::Error {
                message: "non\nmais".into(),
            },
        ];
        responses.into_iter().for_each(round_trip);
        let events = [
            Event::Snapshot {
                projects: vec![project()],
                sessions: vec![summary()],
                goals: vec![goal()],
                plans: vec![Plan {
                    project_id: "p".into(),
                    dir: "docs/taches".into(),
                    fiches: vec![Fiche {
                        id: "LOT0-01".into(),
                        depends_on: vec!["LOT0-00".into()],
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
            },
            Event::Goal {
                goal: Box::new(goal()),
            },
            Event::GoalRemoved { id: "g".into() },
            Event::Projects { projects: vec![] },
            Event::Session {
                session: Box::new(summary()),
            },
            Event::SessionRemoved { id: "a".into() },
        ];
        events.into_iter().for_each(round_trip);
        round_trip(TerminalInput::Input {
            data: vec![0, 3, 13, 255],
        });
        round_trip(TerminalInput::Resize {
            cols: 120,
            rows: 40,
        });
        for s in [
            Created,
            Preparing,
            Running,
            WaitingForUser,
            PrOpen,
            NeedsFix,
            ReadyToMerge,
            Done,
            Stopped,
            Failed,
        ] {
            round_trip(s);
        }
    }

    #[test]
    fn create_session_defaults() {
        let line = r#"{"type":"create_session","project_id":"p","title":"t","cols":1,"rows":1}"#;
        let Request::CreateSession {
            prompt,
            base_branch,
            ..
        } = serde_json::from_str(line).expect("json")
        else {
            panic!("variante");
        };
        assert_eq!((prompt, base_branch), (None, None));
    }

    #[test]
    fn happy_path_transitions() {
        let path = [
            Created,
            Preparing,
            Running,
            WaitingForUser,
            Running,
            PrOpen,
            NeedsFix,
            Running,
            PrOpen,
            ReadyToMerge,
            Done,
        ];
        for w in path.windows(2) {
            assert!(w[0].can_transition_to(w[1]), "{:?} → {:?}", w[0], w[1]);
        }
    }

    #[test]
    fn invalid_transitions_are_refused() {
        assert!(!Created.can_transition_to(Running));
        assert!(!Running.can_transition_to(Created));
        assert!(!Running.can_transition_to(Preparing));
        assert!(!Preparing.can_transition_to(PrOpen));
        assert!(!Done.can_transition_to(Running));
        assert!(!Stopped.can_transition_to(Failed));
        assert!(!Failed.can_transition_to(Stopped));
        assert!(!Running.can_transition_to(Running));
    }

    #[test]
    fn pr_loop_transitions() {
        // CI rouge → relance → poussée → CI verte → merge.
        for (a, b) in [
            (WaitingForUser, PrOpen),
            (PrOpen, NeedsFix),
            (NeedsFix, Running),
            (Running, PrOpen),
            (PrOpen, ReadyToMerge),
            (ReadyToMerge, NeedsFix),
            (ReadyToMerge, Done),
            (PrOpen, WaitingForUser),
        ] {
            assert!(a.can_transition_to(b), "{a:?} → {b:?}");
        }
    }

    #[test]
    fn summary_from_older_daemon_still_parses() {
        let old = r#"{"id":"a","project_id":"p","title":"A","branch":"koudmen/a","worktree":"/w",
            "state":"running","agent":"claude","started_at":1}"#;
        let s: SessionSummary = serde_json::from_str(old).expect("ancien format");
        assert_eq!((s.pr, s.base_branch.as_str()), (None, ""));
    }

    #[test]
    fn stopped_and_failed_sessions_can_resume() {
        assert!(Stopped.can_transition_to(Running));
        assert!(Failed.can_transition_to(Running));
        assert!(
            Stopped.can_transition_to(Preparing),
            "reprise avec services"
        );
        assert!(!Done.can_resume());
    }

    #[test]
    fn stop_and_fail_from_any_live_state() {
        for s in [
            Created,
            Preparing,
            Running,
            WaitingForUser,
            PrOpen,
            NeedsFix,
            ReadyToMerge,
        ] {
            assert!(s.can_transition_to(Stopped));
            assert!(s.can_transition_to(Failed));
        }
    }
}
