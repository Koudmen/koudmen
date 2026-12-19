//! Protocole interface ↔ daemon : une requête, une réponse ou un message terminal JSON par ligne.
//!
//! Deux sortes de connexions TCP vers le daemon, toutes deux ouvertes par [`Request::Hello`] :
//! - **commandes** : requêtes [`Request`] et réponses [`Response`], ligne à ligne ;
//! - **terminal** : après [`Request::AttachTerminal`] et la réponse [`Response::Attached`],
//!   le daemon n'envoie plus que les octets bruts du PTY, et le client des lignes [`TerminalInput`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Version du protocole, vérifiée à la connexion.
pub const PROTOCOL_VERSION: u32 = 2;

/// Adresse TCP locale par défaut du daemon (Windows → WSL2).
pub const DEFAULT_ADDR: &str = "127.0.0.1:47321";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Hello {
        protocol: u32,
    },
    ListSessions,
    /// Crée un worktree `koudmen/<slug>` depuis `base_branch` et y lance l'agent.
    CreateSession {
        repo_path: PathBuf,
        base_branch: String,
        title: String,
        cols: u16,
        rows: u16,
    },
    StopSession {
        id: String,
    },
    /// Fait de cette connexion un flux terminal pour la session `id`.
    AttachTerminal {
        id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Welcome {
        protocol: u32,
        daemon_version: String,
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
    Error {
        message: String,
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
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub branch: String,
    pub worktree: PathBuf,
    pub state: SessionState,
    /// Commande de l'agent (`claude`, `codex`…). Absent des daemons plus anciens.
    #[serde(default)]
    pub agent: String,
    /// Démarrage, en secondes depuis l'époque Unix. 0 si inconnu.
    #[serde(default)]
    pub started_at: u64,
}

/// Machine à états d'une session.
///
/// Created → Preparing → Running ⇄ WaitingForUser → PrOpen → (NeedsFix → Running)
/// → ReadyToMerge → Done ; Stopped et Failed depuis n'importe quel état non terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Stopped | Self::Failed)
    }

    pub fn can_transition_to(self, next: Self) -> bool {
        use SessionState::*;
        if self.is_terminal() {
            return false;
        }
        matches!(
            (self, next),
            (_, Stopped | Failed)
                | (Created, Preparing)
                | (Preparing, Running)
                | (Running, WaitingForUser | PrOpen | Done)
                | (WaitingForUser, Running)
                | (PrOpen, NeedsFix | ReadyToMerge)
                | (NeedsFix, Running)
                | (ReadyToMerge, Done)
        )
    }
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
            title: "Fix bug".into(),
            branch: "koudmen/fix-bug".into(),
            worktree: "/tmp/w/fix-bug".into(),
            state: Running,
            agent: "claude".into(),
            started_at: 1_766_150_000,
        }
    }

    #[test]
    fn every_message_round_trips() {
        round_trip(Request::Hello { protocol: 2 });
        round_trip(Request::ListSessions);
        round_trip(Request::CreateSession {
            repo_path: "/home/j/code/repo".into(),
            base_branch: "main".into(),
            title: "Fix bug".into(),
            cols: 80,
            rows: 24,
        });
        round_trip(Request::StopSession { id: "a".into() });
        round_trip(Request::AttachTerminal { id: "a".into() });
        round_trip(Response::Welcome {
            protocol: 2,
            daemon_version: "0".into(),
        });
        round_trip(Response::Sessions {
            sessions: vec![summary()],
        });
        round_trip(Response::SessionCreated { session: summary() });
        round_trip(Response::Ok);
        round_trip(Response::Attached { id: "a".into() });
        round_trip(Response::Error {
            message: "non\nmais".into(),
        });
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
    fn summary_from_older_daemon_still_parses() {
        let old = r#"{"id":"a","title":"A","branch":"koudmen/a","worktree":"/w","state":"done"}"#;
        let s: SessionSummary = serde_json::from_str(old).expect("ancien format");
        assert_eq!((s.agent.as_str(), s.started_at), ("", 0));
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
