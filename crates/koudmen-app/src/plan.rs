//! Vue Plan (mode projet, 1.6) : les fiches du projet groupées par jalon, sans logique d'écran.

use koudmen_proto::{Fiche, FicheState, Plan};

use crate::theme::{ACCENT, BLUE, GREEN, MUTED, RED};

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
