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
pub const PROTOCOL_VERSION: u32 = 3;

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
    /// Envoyé par un hook de l'agent (`koudmend hook`).
    Hook {
        session_id: String,
        event: String,
        #[serde(default)]
        message: Option<String>,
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
        session: SessionSummary,
    },
    Ok,
    /// Suivie des octets bruts du PTY sur la même connexion.
    Attached {
        id: String,
    },
    /// Suivie des [`Event`] sur la même connexion.
    Subscribed,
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
    },
    Projects {
        projects: Vec<Project>,
    },
    Session {
        session: SessionSummary,
    },
    SessionRemoved {
        id: String,
    },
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

    pub fn can_transition_to(self, next: Self) -> bool {
        use SessionState::*;
        if self.can_resume() && next == Running {
            return true;
        }
        if self.is_terminal() {
            return false;
        }
        matches!(
            (self, next),
            (_, Stopped | Failed)
                | (Created, Preparing)
                | (Preparing, Running)
                | (Running, WaitingForUser | PrOpen | Done)
                | (WaitingForUser, Running | Done)
                | (PrOpen, NeedsFix | ReadyToMerge)
                | (NeedsFix, Running)
                | (ReadyToMerge, Done)
        )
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
        }
    }

    fn project() -> Project {
        Project {
            id: "api".into(),
            name: "api".into(),
            path: "/home/j/code/api".into(),
            base_branch: "main".into(),
            agent: "claude".into(),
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
            Request::Hook {
                session_id: "a".into(),
                event: "Notification".into(),
                message: Some("permission".into()),
            },
        ];
        requests.into_iter().for_each(round_trip);
        let responses = [
            Response::Welcome {
                protocol: 3,
                daemon_version: "0".into(),
                max_sessions: 4,
            },
            Response::Projects {
                projects: vec![project()],
            },
            Response::ProjectAdded { project: project() },
            Response::Sessions {
                sessions: vec![summary()],
            },
            Response::SessionCreated { session: summary() },
            Response::Ok,
            Response::Attached { id: "a".into() },
            Response::Subscribed,
            Response::Error {
                message: "non\nmais".into(),
            },
        ];
        responses.into_iter().for_each(round_trip);
        let events = [
            Event::Snapshot {
                projects: vec![project()],
                sessions: vec![summary()],
            },
            Event::Projects { projects: vec![] },
            Event::Session { session: summary() },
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
        assert!(!Running.can_transition_to(ReadyToMerge));
        assert!(!Done.can_transition_to(Running));
        assert!(!Stopped.can_transition_to(Failed));
        assert!(!Failed.can_transition_to(Stopped));
    }

    #[test]
    fn stopped_and_failed_sessions_can_resume() {
        assert!(Stopped.can_transition_to(Running));
        assert!(Failed.can_transition_to(Running));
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
