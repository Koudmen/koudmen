//! Orchestrateur (`docs/ARCHITECTURE.md`, « Agent orchestrateur ») : reçoit un objectif, le fait
//! découper en tâches avec dépendances, puis dit quelles tâches lancer au fil des merges.
//!
//! Le découpage passe par Claude Code en mode headless (`claude -p`, lecture seule) : décompte
//! sur le crédit Agent SDK, pas sur le quota de l'abonnement. On peut s'en passer en saisissant
//! les tâches à la main.

pub mod fiches;
pub mod pilote;
pub mod publication;
pub mod tableau;

use std::collections::HashMap;

use koudmen_proto::{SessionState, Task};
use petgraph::algo::toposort;
use petgraph::graphmap::DiGraphMap;

/// Tâches au plus par objectif.
pub const MAX_TASKS: usize = 8;

/// Consigne donnée au découpeur.
pub fn planner_prompt(goal: &str) -> String {
    format!(
        "Tu es l'orchestrateur de Koudmen. Découpe l'objectif ci-dessous en 1 à {MAX_TASKS} tâches. \
         Chaque tâche est confiée à un agent de code qui travaille seul dans sa propre branche Git \
         et termine par une PR : elle doit être autonome, vérifiable, et la plus petite possible. \
         Rends les tâches indépendantes quand c'est possible (elles tourneront en parallèle) ; \
         sinon indique de quelles tâches elle dépend (elle partira de la branche de base une fois \
         leurs PR mergées). Explore le dépôt si besoin, sans rien modifier.\n\n\
         Réponds UNIQUEMENT par ce JSON, sans texte autour :\n\
         {{\"tasks\": [{{\"title\": \"titre court\", \"prompt\": \"consigne détaillée pour l'agent, \
         avec les fichiers concernés et le critère de fin (tests…)\", \"depends_on\": [numéros des \
         tâches préalables, à partir de 1]}}]}}\n\n\
         Objectif : {goal}"
    )
}

/// Consigne donnée à l'agent relecteur d'une PR (mode headless, lecture seule).
pub fn review_prompt(base: &str, instructions: Option<&str>) -> String {
    let extra = instructions
        .filter(|i| !i.trim().is_empty())
        .map(|i| format!("\n\nConsignes du projet pour la relecture : {i}"))
        .unwrap_or_default();
    format!(
        "Tu es le relecteur de code de Koudmen. Relis les changements de la branche courante par \
         rapport à `{base}` (`git diff origin/{base}...HEAD`, ou `{base}...HEAD` sans remote), \
         sans rien modifier. Signale seulement les vrais problèmes : bogues, failles de sécurité, \
         régressions, logique nouvelle sans test, écarts aux conventions du dépôt (CLAUDE.md, \
         AGENTS.md, CONTRIBUTING.md). Pas de remarques de style ni de félicitations.{extra}\n\n\
         Termine par une ligne seule : `VERDICT: OK` si rien ne bloque le merge ; sinon \
         `VERDICT: CORRECTIONS`, précédée de la liste numérotée des corrections, chacune avec son \
         fichier et sa ligne."
    )
}

/// Avis du relecteur : enveloppe de `claude -p --output-format json` ou texte brut. Le verdict
/// est la dernière ligne `VERDICT:` ; le texte rendu s'arrête avant elle.
pub fn parse_review(output: &str) -> (koudmen_proto::ReviewStatus, String) {
    use koudmen_proto::ReviewStatus;
    let text = match serde_json::from_str::<serde_json::Value>(output.trim()) {
        Ok(v) => {
            let result = v
                .get("result")
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_owned();
            if v.get("is_error").and_then(|e| e.as_bool()) == Some(true) {
                return (
                    ReviewStatus::Failed,
                    format!("relecteur en échec : {result}"),
                );
            }
            result
        }
        Err(_) => output.to_owned(),
    };
    let Some(pos) = text.rfind("VERDICT:") else {
        return (
            ReviewStatus::Failed,
            format!("réponse du relecteur sans verdict : {}", text.trim()),
        );
    };
    let verdict = text[pos + "VERDICT:".len()..].trim().to_uppercase();
    let body = text[..pos].trim().trim_end_matches('`').trim().to_owned();
    let status = if verdict.starts_with("OK") {
        ReviewStatus::Approved
    } else {
        ReviewStatus::ChangesRequested
    };
    (status, body)
}

/// Lit le plan : enveloppe JSON de `claude -p --output-format json` (champ `result`), ou plan
/// direct. Le JSON peut être entouré de texte ou d'une clôture Markdown.
pub fn parse_plan(output: &str) -> Result<Vec<Task>, String> {
    let text = match serde_json::from_str::<serde_json::Value>(output.trim()) {
        Ok(v) if v.get("tasks").is_some() => return tasks_from(&v),
        Ok(v) => {
            if v.get("is_error").and_then(|e| e.as_bool()) == Some(true) {
                let why = v.get("result").and_then(|r| r.as_str()).unwrap_or("erreur");
                return Err(format!("l'orchestrateur a échoué : {why}"));
            }
            v.get("result")
                .and_then(|r| r.as_str())
                .map(str::to_owned)
                .ok_or("réponse sans plan")?
        }
        Err(_) => output.to_owned(),
    };
    let (start, end) = (text.find('{'), text.rfind('}'));
    let (Some(start), Some(end)) = (start, end) else {
        return Err("pas de JSON dans la réponse de l'orchestrateur".into());
    };
    let v: serde_json::Value =
        serde_json::from_str(&text[start..=end]).map_err(|e| format!("plan illisible : {e}"))?;
    tasks_from(&v)
}

fn tasks_from(v: &serde_json::Value) -> Result<Vec<Task>, String> {
    let list = v
        .get("tasks")
        .and_then(|t| t.as_array())
        .ok_or("plan sans « tasks »")?;
    let tasks: Vec<Task> = list
        .iter()
        .map(|t| {
            let s = |k: &str| {
                t.get(k)
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_owned()
            };
            Task {
                title: s("title"),
                prompt: s("prompt"),
                // Numérotées à partir de 1 dans le plan, à partir de 0 ensuite.
                depends_on: t
                    .get("depends_on")
                    .and_then(|d| d.as_array())
                    .map(|d| {
                        d.iter()
                            .filter_map(|n| n.as_u64())
                            .filter(|n| *n >= 1)
                            .map(|n| n as usize - 1)
                            .collect()
                    })
                    .unwrap_or_default(),
                session_id: None,
                ..Default::default()
            }
        })
        .collect();
    validate(&tasks)?;
    Ok(tasks)
}

/// Vérifie le plan : au moins une tâche, titres et consignes présents, dépendances existantes et
/// sans cycle.
pub fn validate(tasks: &[Task]) -> Result<(), String> {
    if tasks.is_empty() {
        return Err("aucune tâche".into());
    }
    if tasks.len() > MAX_TASKS {
        return Err(format!("{} tâches : {MAX_TASKS} au plus", tasks.len()));
    }
    let mut graph = DiGraphMap::<usize, ()>::new();
    for (i, t) in tasks.iter().enumerate() {
        if t.title.is_empty() || t.prompt.is_empty() {
            return Err(format!("tâche {} sans titre ou sans consigne", i + 1));
        }
        graph.add_node(i);
        for &d in &t.depends_on {
            if d >= tasks.len() || d == i {
                return Err(format!("tâche {} : dépendance {} invalide", i + 1, d + 1));
            }
            graph.add_edge(d, i, ());
        }
    }
    toposort(&graph, None)
        .map(drop)
        .map_err(|c| format!("dépendances en boucle (tâche {})", c.node_id() + 1))
}

/// Tâches à lancer maintenant : sans session, dont toutes les dépendances ont leur PR mergée
/// (session Done), dans la limite de `free` places.
pub fn ready(tasks: &[Task], states: &HashMap<String, SessionState>, free: usize) -> Vec<usize> {
    let done = |i: usize| {
        tasks[i]
            .session_id
            .as_ref()
            .is_some_and(|s| states.get(s) == Some(&SessionState::Done))
    };
    tasks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.session_id.is_none())
        .filter(|(_, t)| t.depends_on.iter().all(|&d| d < tasks.len() && done(d)))
        .map(|(i, _)| i)
        .take(free)
        .collect()
}

/// Workers actifs de l'objectif (session lancée et pas encore terminée).
pub fn active(tasks: &[Task], states: &HashMap<String, SessionState>) -> usize {
    tasks
        .iter()
        .filter_map(|t| t.session_id.as_ref())
        .filter(|s| states.get(*s).is_some_and(|st| !st.is_terminal()))
        .count()
}

/// Toutes les tâches ont leur PR mergée.
pub fn finished(tasks: &[Task], states: &HashMap<String, SessionState>) -> bool {
    tasks.iter().all(|t| {
        t.session_id
            .as_ref()
            .is_some_and(|s| states.get(s) == Some(&SessionState::Done))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_verdicts() {
        use koudmen_proto::ReviewStatus;
        let ok = r#"{"type":"result","is_error":false,"result":"Rien à signaler.\n\nVERDICT: OK"}"#;
        assert_eq!(
            parse_review(ok),
            (ReviewStatus::Approved, "Rien à signaler.".into())
        );
        let fix = "1. src/a.rs:3 division par zéro\n`VERDICT: CORRECTIONS`";
        let (status, text) = parse_review(fix);
        assert_eq!(status, ReviewStatus::ChangesRequested);
        assert_eq!(text, "1. src/a.rs:3 division par zéro");
        assert_eq!(parse_review("bla").0, ReviewStatus::Failed);
        let err = r#"{"is_error":true,"result":"quota"}"#;
        assert_eq!(parse_review(err).0, ReviewStatus::Failed);
        assert!(review_prompt("main", Some("vérifie les migrations")).contains("migrations"));
    }

    fn task(title: &str, deps: &[usize]) -> Task {
        Task {
            title: title.into(),
            prompt: format!("Fais {title}"),
            depends_on: deps.to_vec(),
            session_id: None,
            ..Default::default()
        }
    }

    #[test]
    fn parses_claude_envelope_and_raw_plans() {
        let plan = r#"{"tasks":[{"title":"Entité","prompt":"Champ centre","depends_on":[]},
            {"title":"Endpoint","prompt":"GET /export","depends_on":[1]}]}"#;
        let envelope = serde_json::json!({
            "type": "result", "is_error": false,
            "result": format!("Voici le découpage :\n```json\n{plan}\n```")
        })
        .to_string();
        for input in [plan.to_owned(), envelope] {
            let tasks = parse_plan(&input).expect("plan");
            assert_eq!(tasks.len(), 2);
            assert_eq!(tasks[1].depends_on, vec![0], "numérotation ramenée à 0");
        }
        let failed = r#"{"type":"result","is_error":true,"result":"Credit balance is too low"}"#;
        assert!(parse_plan(failed).unwrap_err().contains("Credit balance"));
        assert!(parse_plan("pas de plan").is_err());
    }

    #[test]
    fn invalid_plans_are_refused() {
        assert!(validate(&[]).is_err());
        assert!(
            validate(&[task("a", &[1]), task("b", &[0])])
                .unwrap_err()
                .contains("boucle")
        );
        assert!(
            validate(&[task("a", &[3])])
                .unwrap_err()
                .contains("invalide")
        );
        assert!(validate(&[task("a", &[0])]).is_err(), "dépend d'elle-même");
        assert!(
            validate(&[Task {
                prompt: String::new(),
                ..task("a", &[])
            }])
            .is_err()
        );
        assert!(
            validate(
                &(0..9)
                    .map(|i| task(&i.to_string(), &[]))
                    .collect::<Vec<_>>()
            )
            .is_err()
        );
        assert!(validate(&[task("a", &[]), task("b", &[0]), task("c", &[0, 1])]).is_ok());
    }

    #[test]
    fn scheduling_follows_merges() {
        let mut tasks = vec![
            task("entité", &[]),
            task("endpoint", &[0]),
            task("tests", &[]),
        ];
        let mut states = HashMap::new();
        // Au départ : les tâches sans dépendance, dans la limite des places.
        assert_eq!(ready(&tasks, &states, 5), vec![0, 2]);
        assert_eq!(ready(&tasks, &states, 1), vec![0]);
        tasks[0].session_id = Some("s0".into());
        tasks[2].session_id = Some("s2".into());
        states.insert("s0".into(), SessionState::ReadyToMerge);
        states.insert("s2".into(), SessionState::Running);
        assert_eq!(active(&tasks, &states), 2);
        assert!(ready(&tasks, &states, 5).is_empty(), "PR pas encore mergée");
        states.insert("s0".into(), SessionState::Done);
        assert_eq!(ready(&tasks, &states, 5), vec![1]);
        assert!(!finished(&tasks, &states));
        tasks[1].session_id = Some("s1".into());
        states.insert("s1".into(), SessionState::Done);
        states.insert("s2".into(), SessionState::Done);
        assert!(finished(&tasks, &states));
        assert!(planner_prompt("Export CSV").contains("Objectif : Export CSV"));
    }
}
