//! Tableau Kanban : les colonnes sont une projection de l'état des sessions
//! (`docs/ARCHITECTURE.md`, « Machine à états »).

use koudmen_proto::{SessionState, SessionSummary};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Running,
    Waiting,
    NeedsFix,
    Review,
    Ready,
    Finished,
}

pub const COLUMNS: [Column; 6] = [
    Column::Running,
    Column::Waiting,
    Column::NeedsFix,
    Column::Review,
    Column::Ready,
    Column::Finished,
];

impl Column {
    pub fn of(state: SessionState) -> Self {
        use SessionState::*;
        match state {
            Created | Preparing | Running => Self::Running,
            WaitingForUser => Self::Waiting,
            NeedsFix | Failed => Self::NeedsFix,
            PrOpen => Self::Review,
            ReadyToMerge => Self::Ready,
            Done | Stopped => Self::Finished,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Running => "En cours",
            Self::Waiting => "Attend ton action",
            Self::NeedsFix => "À corriger",
            Self::Review => "En revue",
            Self::Ready => "Prêt à merger",
            Self::Finished => "Terminé",
        }
    }
}

/// Les sessions du projet (ou de tous), rangées par colonne, les plus récentes en haut.
pub fn columns<'a>(
    sessions: &'a [SessionSummary],
    project: Option<&str>,
) -> Vec<(Column, Vec<&'a SessionSummary>)> {
    COLUMNS
        .iter()
        .map(|&col| {
            let mut cards: Vec<_> = sessions
                .iter()
                .filter(|s| project.is_none_or(|p| s.project_id == p))
                .filter(|s| Column::of(s.state) == col)
                .collect();
            cards.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
            (col, cards)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(id: &str, project: &str, state: SessionState, updated_at: u64) -> SessionSummary {
        SessionSummary {
            id: id.into(),
            project_id: project.into(),
            title: id.into(),
            branch: format!("koudmen/{id}"),
            worktree: "/w".into(),
            state,
            agent: "claude".into(),
            started_at: 0,
            updated_at,
            attention: None,
            base_branch: "main".into(),
            pr: None,
            usage: None,
            services: Vec::new(),
            sandbox: None,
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

    #[test]
    fn every_state_has_a_column() {
        use SessionState::*;
        assert_eq!(Column::of(WaitingForUser), Column::Waiting);
        assert_eq!(Column::of(Failed), Column::NeedsFix);
        assert_eq!(Column::of(Stopped), Column::Finished);
        assert_eq!(Column::of(PrOpen), Column::Review);
    }

    #[test]
    fn cards_are_filtered_and_sorted() {
        use SessionState::*;
        let sessions = [
            s("a", "api", Running, 1),
            s("b", "api", Running, 5),
            s("c", "web", Running, 9),
            s("d", "api", WaitingForUser, 2),
        ];
        let all = columns(&sessions, None);
        assert_eq!(all.len(), 6);
        let ids =
            |cards: &[&SessionSummary]| cards.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&all[0].1), ["c", "b", "a"]);
        let api = columns(&sessions, Some("api"));
        assert_eq!(ids(&api[0].1), ["b", "a"]);
        assert_eq!(ids(&api[1].1), ["d"]);
    }
}
