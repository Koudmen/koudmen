//! Palette de commandes (`Ctrl+K`, `Cmd+K`) : toutes les actions, filtrées en tapant.

use koudmen_proto::{Goal, PilotAction, PilotStatus, Plan, Project, SessionSummary};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    NewSession,
    AddProject,
    NewProject,
    ShowBoard,
    /// `None` : tous les projets.
    FilterProject(Option<String>),
    Open(String),
    Stop(String),
    Resume(String),
    Remove(String),
    OpenPr(String),
    MergePr(String),
    NewGoal,
    ShowGoals,
    OpenGoal(String),
    SwitchAgent(String),
    Review(String),
    PinSession(String, bool),
    PinProject(String, bool),
    /// Change de machine : `None`, celle-ci ; sinon une destination SSH.
    Host(Option<String>),
    AddHost,
    /// Vue Plan (mode projet), du projet filtré ou du premier qui a des fiches.
    ShowPlan,
    /// Session bureau du projet.
    StartPlanning(String),
    /// Session sur une fiche : projet, fiche.
    StartFiche(String, String),
    /// Relit les fiches dans le dépôt (après `git fetch`).
    RefreshPlan(String),
    /// Ordre au pilote du projet.
    Pilot(String, PilotAction),
    /// Décrire des corrections au bureau (nouvelles fiches).
    CorrectPlan(String),
    /// Répondre à une décision que le bureau te laisse : projet, fiche.
    AnswerFiche(String, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub hint: &'static str,
    pub action: Action,
}

/// Toutes les actions possibles avec les projets et sessions du moment.
pub fn items(
    projects: &[Project],
    sessions: &[SessionSummary],
    goals: &[Goal],
    plans: &[Plan],
    hosts: &[String],
) -> Vec<Item> {
    let item = |label: String, hint, action| Item {
        label,
        hint,
        action,
    };
    let mut items = vec![
        item("Nouvelle session".into(), "Cmd/Ctrl+N", Action::NewSession),
        item("Ajouter un projet".into(), "dépôt Git", Action::AddProject),
        item(
            "Nouveau projet depuis un dossier".into(),
            "mode projet",
            Action::NewProject,
        ),
        item("Afficher le Kanban".into(), "vue", Action::ShowBoard),
        item("Nouvel objectif".into(), "orchestrateur", Action::NewGoal),
        item("Afficher les objectifs".into(), "vue", Action::ShowGoals),
        item("Afficher le plan".into(), "mode projet", Action::ShowPlan),
        item(
            "Tous les projets".into(),
            "filtre",
            Action::FilterProject(None),
        ),
    ];
    items.push(item(
        "Machine : celle-ci".into(),
        "daemon local",
        Action::Host(None),
    ));
    for h in hosts {
        items.push(item(
            format!("Machine : {h}"),
            "SSH",
            Action::Host(Some(h.clone())),
        ));
    }
    items.push(item("Ajouter une machine".into(), "SSH", Action::AddHost));
    for g in goals {
        items.push(item(
            format!("Objectif : {}", g.text),
            "objectif",
            Action::OpenGoal(g.id.clone()),
        ));
    }
    for p in projects {
        items.push(item(
            format!("Projet : {}", p.name),
            "filtre",
            Action::FilterProject(Some(p.id.clone())),
        ));
        items.push(item(
            format!(
                "{} le projet : {}",
                if p.pinned {
                    "Désépingler"
                } else {
                    "Épingler"
                },
                p.name
            ),
            "colonne latérale",
            Action::PinProject(p.id.clone(), !p.pinned),
        ));
        items.push(item(
            format!("Session bureau : {}", p.name),
            "plan et fiches",
            Action::StartPlanning(p.id.clone()),
        ));
        let Some(plan) = plans
            .iter()
            .find(|x| x.project_id == p.id && !x.fiches.is_empty())
        else {
            continue;
        };
        let mut orders = Vec::new();
        match plan.pilot.status {
            PilotStatus::Off => orders.push(("Piloter", PilotAction::On)),
            PilotStatus::Paused => {
                orders.push(("Reprendre le pilote", PilotAction::On));
                orders.push(("Arrêter le pilote", PilotAction::Off));
            }
            _ => {
                orders.push(("Mettre le pilote en pause", PilotAction::Pause));
                orders.push(("Arrêter le pilote", PilotAction::Off));
            }
        }
        for (label, action) in orders {
            items.push(item(
                format!("{label} : {}", p.name),
                "enchaîne les fiches",
                Action::Pilot(p.id.clone(), action),
            ));
        }
    }
    for s in sessions {
        items.push(item(
            format!("Ouvrir : {}", s.title),
            "session",
            Action::Open(s.id.clone()),
        ));
        if !s.state.is_terminal() {
            items.push(item(
                format!("Arrêter : {}", s.title),
                "session",
                Action::Stop(s.id.clone()),
            ));
        }
        if s.state.can_resume() {
            items.push(item(
                format!("Reprendre : {}", s.title),
                "session",
                Action::Resume(s.id.clone()),
            ));
        }
        items.push(item(
            format!(
                "{} : {}",
                if s.pinned {
                    "Désépingler"
                } else {
                    "Épingler"
                },
                s.title
            ),
            "colonne latérale",
            Action::PinSession(s.id.clone(), !s.pinned),
        ));
        if s.pr.is_none() && !s.state.is_terminal() && s.project_id != koudmen_proto::FREE_PROJECT {
            items.push(item(
                format!("Ouvrir la PR : {}", s.title),
                "pousse la branche",
                Action::OpenPr(s.id.clone()),
            ));
        }
        if s.state == koudmen_proto::SessionState::ReadyToMerge {
            items.push(item(
                format!("Merger : {}", s.title),
                "puis nettoyage",
                Action::MergePr(s.id.clone()),
            ));
        }
        if s.state != koudmen_proto::SessionState::Done {
            items.push(item(
                format!("Changer d'agent : {}", s.title),
                "agent, modèle, effort",
                Action::SwitchAgent(s.id.clone()),
            ));
        }
        if s.pr.as_ref().is_some_and(|p| !p.merged && !p.closed) {
            items.push(item(
                format!("Relire la PR : {}", s.title),
                "agent relecteur",
                Action::Review(s.id.clone()),
            ));
        }
        if s.state.is_terminal() {
            items.push(item(
                format!("Retirer : {}", s.title),
                "worktree supprimé, branche gardée",
                Action::Remove(s.id.clone()),
            ));
        }
    }
    items
}

/// Minuscules, sans accents : « Écran » et « ecran » se valent.
fn fold(s: &str) -> Vec<char> {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'á' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Les lettres de `query` apparaissent dans l'ordre dans `label` ? Score : plus petit, meilleur
/// (étendue de la correspondance, puis position de départ).
pub fn score(query: &str, label: &str) -> Option<(usize, usize)> {
    let q: Vec<char> = fold(query)
        .into_iter()
        .filter(|c| !c.is_whitespace())
        .collect();
    if q.is_empty() {
        return Some((0, 0));
    }
    let l = fold(label);
    // Initiales des mots : « ns » trouve « Nouvelle session ».
    let initials: Vec<char> = label
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|w| fold(w).first().copied())
        .collect();
    let mut it = initials.iter();
    let by_initials = q.iter().all(|c| it.any(|i| i == c));
    // Débuts de mots (après un séparateur, ou majuscule en camelCase) : on y commence la
    // recherche, pour que « rep » trouve « Reprendre » et « DevisRepository » mais pas « filtre API ».
    let chars: Vec<char> = label.chars().collect();
    let word_start = |i: usize| {
        i == 0
            || !chars[i - 1].is_alphanumeric()
            || (chars[i].is_uppercase() && chars[i - 1].is_lowercase())
    };
    // Meilleure fenêtre : on essaie chaque départ possible.
    let window = (0..l.len().min(chars.len()))
        .filter(|&start| l[start] == q[0] && word_start(start))
        .filter_map(|start| {
            let mut qi = 0;
            for (i, &c) in l.iter().enumerate().skip(start) {
                if c == q[qi] {
                    qi += 1;
                    if qi == q.len() {
                        let span = i + 1 - start;
                        // Lettres trop éparpillées : ce n'est pas ce qu'on cherchait.
                        return (span <= 3 * q.len()).then_some((span, start));
                    }
                }
            }
            None
        })
        .min();
    window.or(by_initials.then_some((3 * q.len(), 0)))
}

/// Les actions qui correspondent, les meilleures d'abord (12 au plus).
pub fn filter(items: &[Item], query: &str) -> Vec<Item> {
    let mut found: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| score(query, &it.label).map(|s| (s, i)))
        .collect();
    found.sort();
    found
        .into_iter()
        .take(12)
        .map(|(_, i)| items[i].clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use koudmen_proto::SessionState;

    fn session(id: &str, state: SessionState) -> SessionSummary {
        SessionSummary {
            id: id.into(),
            project_id: "api".into(),
            title: format!("Écran {id}"),
            branch: String::new(),
            worktree: "/w".into(),
            state,
            agent: "claude".into(),
            started_at: 0,
            updated_at: 0,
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
    fn fuzzy_scores() {
        assert!(score("ns", "Nouvelle session").is_some());
        assert!(score("ecran", "Ouvrir : Écran a").is_some());
        assert!(score("xyz", "Nouvelle session").is_none());
        assert!(
            score("rep", "Ouvrir : Filtre API Platform par centre").is_none(),
            "trop éparpillé"
        );
        assert!(score("rep", "Ouvrir : Refacto DevisRepository").is_some());
        assert_eq!(score("", "tout"), Some((0, 0)));
        // Une correspondance en début de mot passe ; des lettres éparpillées, non.
        assert!(score("kan", "Afficher le Kanban").is_some());
        assert!(score("kan", "Ok, avec un n").is_none());
        // À départ égal, la fenêtre la plus serrée gagne.
        assert!(score("dev", "devis") < score("dev", "d e v"));
    }

    #[test]
    fn actions_follow_session_state() {
        use SessionState::*;
        let all = items(
            &[],
            &[
                session("a", Running),
                session("b", Stopped),
                session("c", Done),
            ],
            &[],
            &[],
            &["moi@serveur".to_owned()],
        );
        let has = |a: Action| all.iter().any(|i| i.action == a);
        assert!(has(Action::Stop("a".into())));
        assert!(!has(Action::Resume("a".into())));
        assert!(has(Action::Resume("b".into())));
        assert!(has(Action::Remove("b".into())));
        assert!(
            !has(Action::Resume("c".into())),
            "Terminée : pas de reprise"
        );
        assert!(has(Action::Remove("c".into())));
        assert!(!has(Action::Remove("a".into())));
        assert!(has(Action::OpenPr("a".into())));
        assert!(
            !has(Action::OpenPr("b".into())),
            "session arrêtée : reprendre d'abord"
        );
        assert!(has(Action::Host(Some("moi@serveur".into()))));
        assert!(has(Action::Host(None)) && has(Action::AddHost));
        let ready = items(&[], &[session("r", ReadyToMerge)], &[], &[], &[]);
        assert!(
            ready
                .iter()
                .any(|i| i.action == Action::MergePr("r".into()))
        );
    }

    #[test]
    fn filter_ranks_and_limits() {
        let all = items(
            &[],
            &(0..20)
                .map(|i| session(&i.to_string(), SessionState::Running))
                .collect::<Vec<_>>(),
            &[],
            &[],
            &[],
        );
        assert_eq!(filter(&all, "").len(), 12);
        assert_eq!(filter(&all, "nouv")[0].action, Action::NewSession);
        assert!(
            filter(&all, "arreter ecran 7")
                .iter()
                .any(|i| i.action == Action::Stop("7".into()))
        );
    }
}
