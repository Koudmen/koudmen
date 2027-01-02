//! Vue Plan (mode projet, 1.6) : les fiches du projet groupées par jalon, sans logique d'écran.

use koudmen_proto::{Fiche, FicheState, Pilot, PilotStatus, Plan};

use crate::theme::{ACCENT, BLUE, GREEN, MUTED, RED, format_tokens};

/// Une colonne de la vue : un jalon (ou « Sans jalon ») et ses fiches à montrer.
pub struct Column<'a> {
    pub title: String,
    pub fiches: Vec<&'a Fiche>,
    /// Fiches faites (ou abandonnées) cachées, quand on ne montre pas les faites.
    pub hidden_done: usize,
    pub total: usize,
}

/// Une fiche terminée, qu'on peut cacher pour garder la vue lisible.
pub fn finished(f: &Fiche) -> bool {
    matches!(f.state, FicheState::Done | FicheState::Abandoned)
}

/// Colonnes dans l'ordre des jalons du plan ; les fiches sans jalon viennent à la fin. Un jalon
/// entièrement fait est replié en fin de vue (avant « Sans jalon ») quand on cache les faites.
pub fn columns(plan: &Plan, show_done: bool) -> Vec<Column<'_>> {
    let mut titles: Vec<Option<&str>> = plan.milestones.iter().map(|m| Some(m.as_str())).collect();
    if plan.fiches.iter().any(|f| f.milestone.is_none()) {
        titles.push(None);
    }
    let mut cols: Vec<Column> = titles
        .into_iter()
        .map(|t| {
            let all: Vec<&Fiche> = plan
                .fiches
                .iter()
                .filter(|f| f.milestone.as_deref() == t)
                .collect();
            let total = all.len();
            let fiches: Vec<&Fiche> = all
                .into_iter()
                .filter(|f| show_done || !finished(f))
                .collect();
            Column {
                title: t.unwrap_or("Sans jalon").to_owned(),
                hidden_done: total - fiches.len(),
                fiches,
                total,
            }
        })
        .collect();
    if !show_done {
        // Les jalons terminés passent après ceux qui ont du travail.
        cols.sort_by_key(|c| c.fiches.is_empty());
    }
    cols
}

pub fn state_label(s: FicheState) -> &'static str {
    match s {
        FicheState::Draft => "Brouillon",
        FicheState::Waiting => "Attend ses dépendances",
        FicheState::Ready => "Prête",
        FicheState::Running => "En cours",
        FicheState::Blocked => "Bloquée",
        FicheState::ToValidate => "À valider",
        FicheState::Done => "Faite",
        FicheState::Abandoned => "Abandonnée",
    }
}

/// Couleurs des états de la maquette : bleu en cours, ambre ton action, rouge à corriger, vert
/// prêt.
pub fn state_color(s: FicheState) -> u32 {
    match s {
        FicheState::Ready => GREEN,
        FicheState::Running => BLUE,
        FicheState::ToValidate => ACCENT,
        FicheState::Blocked => RED,
        FicheState::Draft | FicheState::Waiting | FicheState::Done | FicheState::Abandoned => MUTED,
    }
}

/// « 338 fiches · 2 prêtes · 1 en cours · 336 faites ».
pub fn summary(plan: &Plan) -> String {
    let count = |s: FicheState| plan.fiches.iter().filter(|f| f.state == s).count();
    let n = plan.fiches.len();
    let plural = |k: usize, word: &str| {
        if k > 1 {
            format!("{k} {word}s")
        } else {
            format!("{k} {word}")
        }
    };
    let mut parts = vec![plural(n, "fiche")];
    for (k, word) in [
        (count(FicheState::Ready), "prête"),
        (count(FicheState::Running), "en cours"),
        (count(FicheState::ToValidate), "à valider"),
        (count(FicheState::Blocked), "bloquée"),
        (count(FicheState::Waiting), "en attente"),
        (count(FicheState::Draft), "brouillon"),
        (count(FicheState::Done), "faite"),
        (count(FicheState::Abandoned), "abandonnée"),
    ] {
        if k > 0 {
            parts.push(if matches!(word, "en cours" | "à valider" | "en attente") {
                format!("{k} {word}")
            } else {
                plural(k, word)
            });
        }
    }
    parts.join(" · ")
}

pub fn pilot_label(s: PilotStatus) -> &'static str {
    match s {
        PilotStatus::Off => "Pilote arrêté",
        PilotStatus::Running => "Pilote en marche",
        PilotStatus::Paused => "Pilote en pause",
        PilotStatus::Validation => "Attend ta validation",
        PilotStatus::Question => "Attend ta réponse",
        PilotStatus::Capped => "Plafond du jour atteint",
        PilotStatus::Quota => "Limite d'usage",
        PilotStatus::Idle => "Plus de fiche prête",
    }
}

pub fn pilot_color(s: PilotStatus) -> u32 {
    match s {
        PilotStatus::Running => BLUE,
        PilotStatus::Validation | PilotStatus::Question => ACCENT,
        PilotStatus::Idle => GREEN,
        PilotStatus::Off | PilotStatus::Paused | PilotStatus::Capped | PilotStatus::Quota => MUTED,
    }
}

/// Seconde ligne du pilote : « jalon M2 · 3/12 fiches et 1,2 M tokens aujourd'hui · … ».
pub fn pilot_summary(p: &Pilot, now: u64) -> String {
    if !p.is_on() {
        return "Koudmen enchaîne les fiches prêtes, ouvre et merge les PR, et t'attend aux jalons."
            .into();
    }
    let mut parts = Vec::new();
    if let Some(m) = &p.milestone {
        parts.push(format!("jalon {m}"));
    }
    let of = |max: Option<String>| max.map(|m| format!("/{m}")).unwrap_or_default();
    parts.push(format!(
        "{}{} fiche{} et {}{} aujourd'hui",
        p.fiches_today,
        of(p.fiches_max.map(|m| m.to_string())),
        if p.fiches_max.unwrap_or(p.fiches_today) > 1 {
            "s"
        } else {
            ""
        },
        format_tokens(p.tokens_today),
        p.tokens_max
            .map(|m| format!(" sur {}", format_tokens(m)))
            .unwrap_or_default(),
    ));
    if let Some(at) = p.resume_at {
        let min = at.saturating_sub(now).div_ceil(60);
        parts.push(match min {
            0 => "reprise imminente".into(),
            1..60 => format!("reprise dans {min} min"),
            _ => format!("reprise dans {} h {:02}", min / 60, min % 60),
        });
    }
    if let Some(d) = &p.detail {
        parts.push(d.clone());
    }
    parts.join(" · ")
}

/// Titre et texte de la notification du système, quand le pilote se met à t'attendre.
pub fn pilot_alert(before: &Pilot, after: &Pilot) -> Option<(String, String)> {
    let waits = |p: &Pilot| matches!(p.status, PilotStatus::Validation | PilotStatus::Question);
    let new = after
        .questions
        .iter()
        .find(|q| !before.questions.iter().any(|b| b == *q));
    if let Some(m) = &after.awaiting
        && before.awaiting.as_ref() != Some(m)
    {
        return Some((format!("Jalon {m} à valider"), pilot_summary(after, 0)));
    }
    if let Some(q) = new {
        let title = if q.can_validate {
            format!("{} à valider", q.fiche)
        } else {
            format!("{} a une question", q.fiche)
        };
        return Some((title, crate::markdown::plain(&q.text)));
    }
    (waits(after) && !waits(before)).then(|| {
        (
            pilot_label(after.status).to_owned(),
            pilot_summary(after, 0),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fiche(id: &str, milestone: Option<&str>, state: FicheState) -> Fiche {
        Fiche {
            id: id.into(),
            title: id.into(),
            milestone: milestone.map(str::to_owned),
            state,
            ..Default::default()
        }
    }

    fn plan() -> Plan {
        Plan {
            milestones: vec!["M1".into(), "M2".into()],
            fiches: vec![
                fiche("1", Some("M1"), FicheState::Done),
                fiche("2", Some("M1"), FicheState::Done),
                fiche("3", Some("M2"), FicheState::Ready),
                fiche("4", Some("M2"), FicheState::Done),
                fiche("5", None, FicheState::Waiting),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn columns_follow_milestones_and_hide_done_work() {
        let p = plan();
        let all = columns(&p, true);
        let titles: Vec<&str> = all.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["M1", "M2", "Sans jalon"]);
        assert_eq!(all[0].fiches.len(), 2);

        let open = columns(&p, false);
        let titles: Vec<&str> = open.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(
            titles,
            ["M2", "Sans jalon", "M1"],
            "jalon fait replié à la fin"
        );
        assert_eq!((open[0].fiches.len(), open[0].hidden_done), (1, 1));
        assert_eq!((open[2].hidden_done, open[2].total), (2, 2));
    }

    #[test]
    fn pilot_reads_well_and_alerts_once() {
        let mut p = Pilot {
            status: PilotStatus::Quota,
            milestone: Some("M2".into()),
            fiches_today: 3,
            fiches_max: Some(12),
            resume_at: Some(10_000),
            ..Default::default()
        };
        assert_eq!(
            pilot_summary(&p, 10_000 - 7_500),
            "jalon M2 · 3/12 fiches et 0 tokens aujourd'hui · reprise dans 2 h 05"
        );
        let before = p.clone();
        p.status = PilotStatus::Question;
        p.questions.push(koudmen_proto::PilotQuestion {
            session_id: None,
            fiche: "M2-03".into(),
            text: "Quel format ?".into(),
            can_validate: false,
            decision: false,
        });
        let alert = pilot_alert(&before, &p).expect("alerte");
        assert_eq!(alert.0, "M2-03 a une question");
        assert_eq!(pilot_alert(&p, &p.clone()), None);
        let mut done = p.clone();
        done.awaiting = Some("M2".into());
        assert_eq!(
            pilot_alert(&p, &done).map(|a| a.0),
            Some("Jalon M2 à valider".into())
        );
    }

    #[test]
    fn summary_reads_well() {
        assert_eq!(
            summary(&plan()),
            "5 fiches · 1 prête · 1 en attente · 3 faites",
            "les états absents sont omis"
        );
        assert_eq!(state_color(FicheState::Ready), GREEN);
        assert_eq!(state_label(FicheState::ToValidate), "À valider");
    }
}
