//! Protocole interface ↔ daemon : une requête ou un événement JSON par ligne.

use serde::{Deserialize, Serialize};

/// Version du protocole, vérifiée à la connexion.
pub const PROTOCOL_VERSION: u32 = 1;

/// Adresse TCP locale par défaut du daemon (Windows → WSL2).
pub const DEFAULT_ADDR: &str = "127.0.0.1:47321";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Hello { protocol: u32 },
    ListSessions,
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
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub state: SessionState,
}

/// Machine à états d'une session (voir le document d'architecture).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_are_distinct() {
        assert_ne!(SessionState::Running, SessionState::WaitingForUser);
    }
}
