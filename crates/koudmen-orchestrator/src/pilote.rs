//! Règles du mode pilote (`docs/ARCHITECTURE.md`, « 1.7 — Pilote ») : quelles fiches lancer, et
//! ce qui attend une validation. Calcul pur, sans session ni Git : le daemon applique.

use std::collections::HashSet;

use koudmen_proto::{Fiche, FicheState, Plan, Validation};

/// Nom donné au groupe des fiches sans jalon.
pub const NO_MILESTONE: &str = "sans jalon";

pub fn milestone_of(f: &Fiche) -> &str {
    f.milestone.as_deref().unwrap_or(NO_MILESTONE)
}

/// Où en est l'enchaînement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// Des fiches sont prêtes ou en cours.
    Open,
    /// Le jalon est terminé (ou n'a plus rien à lancer) : à toi de le valider.
    Milestone { name: String, detail: String },
    /// Plus rien à lancer dans tout le plan.
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Jalon en cours, à garder pour le calcul suivant.
    pub milestone: Option<String>,
    pub gate: Gate,
    /// Fiches prêtes, dans l'ordre du plan.
    pub ready: Vec<String>,
}

fn members<'a>(plan: &'a Plan, name: &'a str) -> impl Iterator<Item = &'a Fiche> {
    plan.fiches.iter().filter(move |f| milestone_of(f) == name)
}

/// Une session de Koudmen porte la fiche (une fiche « en cours » sans session est l'affaire
/// d'un autre : elle n'occupe pas le pilote).
fn carried(f: &Fiche) -> bool {
    f.state == FicheState::Running && f.session_id.is_some()
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

/// « 3 faites, 1 bloquée ».
fn tally(plan: &Plan, name: &str) -> String {
    let n = |s: FicheState| members(plan, name).filter(|f| f.state == s).count();
    let parts = [
        (n(FicheState::Done), "faite", "faites"),
        (n(FicheState::ToValidate), "à valider", "à valider"),
        (n(FicheState::Blocked), "bloquée", "bloquées"),
        (n(FicheState::Waiting), "en attente", "en attente"),
        (n(FicheState::Draft), "brouillon", "brouillons"),
        (
            members(plan, name)
                .filter(|f| f.state == FicheState::Running && !carried(f))
                .count(),
            "en cours hors de Koudmen",
            "en cours hors de Koudmen",
        ),
    ];
    parts
        .into_iter()
        .filter(|(k, _, _)| *k > 0)
        .map(|(k, one, many)| count(k, one, many))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Suite de l'enchaînement. En validation par jalons, les jalons passent un par un, dans l'ordre
/// du plan : `current` est celui en cours, `validated` ceux que tu as validés.
pub fn next(
    plan: &Plan,
    validation: Validation,
    current: Option<&str>,
    validated: &HashSet<String>,
) -> Step {
    let ready_in = |name: Option<&str>| -> Vec<String> {
        plan.fiches
            .iter()
            .filter(|f| f.state == FicheState::Ready && name.is_none_or(|n| milestone_of(f) == n))
            .map(|f| f.id.clone())
            .collect()
    };
    let has_work = |f: &&Fiche| f.state == FicheState::Ready || carried(f);
    if validation != Validation::Jalons {
        let working = plan.fiches.iter().find(has_work);
        return Step {
            milestone: working.map(|f| milestone_of(f).to_owned()),
            gate: if working.is_some() {
                Gate::Open
            } else {
                Gate::Idle
            },
            ready: ready_in(None),
        };
    }
    let first = || {
        plan.milestones
            .iter()
            .map(String::as_str)
            .chain([NO_MILESTONE])
            .find(|m| members(plan, m).any(|f| has_work(&f)))
    };
    // Le jalon en cours a pu disparaître du plan (fiches renommées) : on repart du premier.
    let current = current.filter(|c| members(plan, c).next().is_some());
    let name = match current {
        Some(c) if members(plan, c).any(|f| has_work(&f)) => Some(c),
        Some(c) if !validated.contains(c) => {
            return Step {
                milestone: Some(c.to_owned()),
                gate: Gate::Milestone {
                    name: c.to_owned(),
                    detail: tally(plan, c),
                },
                ready: Vec::new(),
            };
        }
        _ => first(),
    };
    match name {
        Some(m) => Step {
            milestone: Some(m.to_owned()),
            gate: Gate::Open,
            ready: ready_in(Some(m)),
        },
        None => Step {
            milestone: None,
            gate: Gate::Idle,
            ready: Vec::new(),
        },
    }
}

/// Validations données par l'utilisateur.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Validated {
    pub fiches: HashSet<String>,
    pub milestones: HashSet<String>,
}

/// Pourquoi la PR prête d'une fiche attend ta validation, s'il y a lieu.
pub fn hold(
    f: &Fiche,
    plan: &Plan,
    validation: Validation,
    validated: &Validated,
) -> Option<String> {
    if validated.fiches.contains(&f.id) {
        return None;
    }
    if let Some(why) = f.gate() {
        return Some(why.into());
    }
    let m = milestone_of(f);
    let last = || {
        members(plan, m).filter(|o| o.id != f.id).all(|o| {
            matches!(
                o.state,
                FicheState::Done | FicheState::ToValidate | FicheState::Abandoned
            )
        })
    };
    match validation {
        Validation::ChaqueFiche => Some("chaque fiche est validée par toi".into()),
        Validation::Jalons if !validated.milestones.contains(m) && last() => {
            Some(format!("dernière fiche du jalon {m}"))
        }
        _ => None,
    }
}

/// Fiches faites qui attendent ta validation alors que d'autres les attendent : sans cela, le
/// pilote resterait à court de fiches sans rien te demander.
pub fn blocking(plan: &Plan) -> impl Iterator<Item = &Fiche> {
    plan.fiches.iter().filter(|f| {
        f.state == FicheState::ToValidate && {
            let keys = crate::fiches::keys(f);
            plan.fiches
                .iter()
                .filter(|o| o.state == FicheState::Waiting)
                .any(|o| o.depends_on.iter().any(|d| keys.contains(d)))
        }
    })
}

/// Fichiers dont dépendent les garde-fous du pilote : une PR qui y touche attend ta validation,
/// sinon un agent pourrait s'accorder des permissions ou vider la CI.
pub fn sensitive(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path == "koudmen.toml"
        || name == "CODEOWNERS"
        || path.starts_with(".github/")
        || path.split('/').any(|p| p == ".claude")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fiche(id: &str, m: &str, state: FicheState) -> Fiche {
        Fiche {
            id: id.into(),
            milestone: Some(m.into()),
            state,
            session_id: (state == FicheState::Running).then(|| format!("s-{id}")),
            ..Default::default()
        }
    }

    fn plan(fiches: Vec<Fiche>) -> Plan {
        Plan {
            milestones: vec!["M1".into(), "M2".into()],
            fiches,
            ..Default::default()
        }
    }

    use FicheState::*;

    #[test]
    fn milestones_go_one_by_one() {
        let none = HashSet::new();
        let p = plan(vec![
            fiche("1", "M1", Ready),
            fiche("2", "M1", Waiting),
            fiche("3", "M2", Ready),
        ]);
        let s = next(&p, Validation::Jalons, None, &none);
        assert_eq!(
            (s.milestone.as_deref(), s.ready),
            (Some("M1"), vec!["1".into()])
        );

        // Jalon fini : on attend, même si la suite est prête.
        let p = plan(vec![
            fiche("1", "M1", Done),
            fiche("2", "M1", Blocked),
            fiche("3", "M2", Ready),
        ]);
        let s = next(&p, Validation::Jalons, Some("M1"), &none);
        assert_eq!(
            s.gate,
            Gate::Milestone {
                name: "M1".into(),
                detail: "1 faite, 1 bloquée".into()
            }
        );
        assert!(s.ready.is_empty());

        // Validé : le suivant démarre. Un jalon déjà fini avant le pilote n'attend rien.
        let ok = HashSet::from(["M1".to_owned()]);
        for (current, validated) in [(Some("M1"), &ok), (None, &none)] {
            let s = next(&p, Validation::Jalons, current, validated);
            assert_eq!((s.milestone.as_deref(), s.gate), (Some("M2"), Gate::Open));
            assert_eq!(s.ready, ["3"]);
        }

        // Des corrections (fiches ajoutées) rouvrent le jalon en attente.
        let p = plan(vec![fiche("1", "M1", Done), fiche("1b", "M1", Ready)]);
        assert_eq!(
            next(&p, Validation::Jalons, Some("M1"), &none).ready,
            ["1b"]
        );
    }

    #[test]
    fn other_modes_take_every_ready_fiche() {
        let p = plan(vec![fiche("1", "M1", Ready), fiche("3", "M2", Ready)]);
        let s = next(&p, Validation::Publication, None, &HashSet::new());
        assert_eq!(s.ready, ["1", "3"]);
        let done = plan(vec![fiche("1", "M1", Done)]);
        for v in [Validation::Publication, Validation::Jalons] {
            assert_eq!(next(&done, v, None, &HashSet::new()).gate, Gate::Idle);
        }
        // « En cours » ailleurs que dans Koudmen : rien à attendre.
        let mut elsewhere = fiche("1", "M1", Running);
        elsewhere.session_id = None;
        let p = plan(vec![elsewhere]);
        assert_eq!(
            next(&p, Validation::Jalons, None, &HashSet::new()).gate,
            Gate::Idle
        );
    }

    #[test]
    fn holds() {
        let mut stop = fiche("1", "M1", Running);
        stop.stop = true;
        let p = plan(vec![
            stop.clone(),
            fiche("2", "M1", Running),
            fiche("3", "M2", Running),
        ]);
        let mut v = Validated::default();
        let h = |id: &str, mode, v: &Validated| hold(p.fiche(id).expect("fiche"), &p, mode, v);
        assert_eq!(
            h("1", Validation::Publication, &v).as_deref(),
            Some("point d'arrêt")
        );
        assert_eq!(
            h("2", Validation::Jalons, &v),
            None,
            "une autre est en cours"
        );
        assert!(h("3", Validation::Jalons, &v).is_some_and(|r| r.contains("M2")));
        assert_eq!(h("3", Validation::Publication, &v), None);
        assert!(h("2", Validation::ChaqueFiche, &v).is_some());
        v.fiches.insert("1".into());
        v.milestones.insert("M2".into());
        assert_eq!(h("1", Validation::ChaqueFiche, &v), None);
        assert_eq!(h("3", Validation::Jalons, &v), None);
    }

    #[test]
    fn sensitive_fiches_are_held_in_every_mode() {
        let mut f = fiche("1", "M1", Running);
        f.sensitive = true;
        // Une autre fiche du jalon est en cours : ce n'est pas la fin du jalon qui la retient.
        let p = plan(vec![f.clone(), fiche("2", "M1", Running)]);
        let mut v = Validated {
            milestones: HashSet::from(["M1".to_owned()]),
            ..Default::default()
        };
        let modes = [
            Validation::Jalons,
            Validation::ChaqueFiche,
            Validation::Publication,
        ];
        for mode in modes {
            assert_eq!(hold(&f, &p, mode, &v).as_deref(), Some("fiche sensible"));
        }
        v.fiches.insert("1".into());
        for mode in modes {
            assert_eq!(hold(&f, &p, mode, &v), None);
        }
    }

    #[test]
    fn done_fiches_that_block_others_are_asked_for() {
        let mut next = fiche("3", "M1", Waiting);
        next.depends_on = vec!["1".into()];
        let p = plan(vec![
            fiche("1", "M1", ToValidate),
            fiche("2", "M1", ToValidate),
            next,
        ]);
        let ids: Vec<&str> = blocking(&p).map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["1"]);
    }

    #[test]
    fn guard_rails_are_sensitive() {
        for p in [
            "koudmen.toml",
            ".github/workflows/ci.yml",
            "docs/CODEOWNERS",
            ".claude/settings.json",
            "app/.claude/settings.json",
        ] {
            assert!(sensitive(p), "{p}");
        }
        assert!(!sensitive("src/koudmen.toml.rs") && !sensitive("docs/github/x.md"));
    }
}
