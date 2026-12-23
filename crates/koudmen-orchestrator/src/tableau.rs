//! Tableau de bord d'un projet piloté (`docs/ARCHITECTURE.md`, « 1.8 — À distance et
//! publication ») : texte de l'issue GitHub, et commandes lues dans ses commentaires. Calcul pur.

use koudmen_proto::{Fiche, FicheState, PilotStatus, Plan};

use crate::pilote::{NO_MILESTONE, milestone_of};

/// Présent dans tout ce que Koudmen écrit : il commente avec ton compte, et ne doit pas prendre
/// ses propres messages pour les tiens.
pub const MARK: &str = "<!-- koudmen -->";

/// Ordre lu dans un commentaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Pause,
    Resume,
    Stop,
    Validate(Option<String>),
    Correct(String),
    /// Réponse à la question d'une fiche nommée.
    Answer(String, String),
    /// Texte libre : réponse à la seule question en attente.
    Text(String),
    Unknown(String),
}

pub fn parse(comment: &str) -> Option<Command> {
    let text = comment.trim();
    if text.is_empty() || text.contains(MARK) {
        return None;
    }
    if !text.starts_with('/') {
        return Some(Command::Text(text.to_owned()));
    }
    let (word, rest) = text
        .split_once(char::is_whitespace)
        .map_or((text, ""), |(w, r)| (w, r.trim()));
    let first = rest.split_whitespace().next().map(str::to_owned);
    Some(match word.to_lowercase().as_str() {
        "/pause" => Command::Pause,
        "/reprise" | "/reprendre" => Command::Resume,
        "/stop" => Command::Stop,
        "/valider" => Command::Validate(first),
        "/corriger" => Command::Correct(rest.to_owned()),
        "/repondre" | "/répondre" => match rest.split_once(char::is_whitespace) {
            Some((id, t)) if !t.trim().is_empty() => {
                Command::Answer(id.to_owned(), t.trim().to_owned())
            }
            _ => Command::Unknown(text.to_owned()),
        },
        _ => Command::Unknown(text.to_owned()),
    })
}

/// Texte venu d'un agent ou d'une fiche, sans effet dans GitHub : ni mention qui notifie
/// quelqu'un, ni commentaire HTML, ni texte sans fin.
fn quiet(text: &str) -> String {
    let mut t: String = text.chars().take(1500).collect();
    if t.len() < text.len() {
        t.push('…');
    }
    t.replace('@', "@\u{200b}").replace("<!--", "<!\u{200b}--")
}

fn one_line(text: &str) -> String {
    quiet(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn state(s: PilotStatus) -> &'static str {
    match s {
        PilotStatus::Off => "⏹ arrêté",
        PilotStatus::Running => "▶ en marche",
        PilotStatus::Paused => "⏸ en pause",
        PilotStatus::Validation => "✋ attend ta validation",
        PilotStatus::Question => "✋ attend ta réponse",
        PilotStatus::Capped => "⏸ plafond du jour atteint",
        PilotStatus::Quota => "⏸ attend la fin de la limite d'usage",
        PilotStatus::Idle => "✓ plus de fiche prête",
    }
}

/// PR d'une fiche, pour les liens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pr {
    pub fiche: String,
    pub number: u64,
}

/// Corps de l'issue. Ne contient pas d'heure : il ne change que si le projet avance.
pub fn body(plan: &Plan, prs: &[Pr]) -> String {
    let p = &plan.pilot;
    let pr = |f: &Fiche| {
        prs.iter()
            .find(|x| x.fiche == f.id)
            .map(|x| format!(" · #{}", x.number))
            .unwrap_or_default()
    };
    let mut out = format!("{MARK}\n**Pilote : {}**", state(p.status));
    if let Some(d) = &p.detail {
        out += &format!(" ({})", one_line(d));
    }
    out.push('\n');
    if let Some(m) = &p.milestone {
        out += &format!("Jalon en cours : **{}**\n", one_line(m));
    }
    let max = |m: Option<u64>| m.map(|m| format!(" sur {m}")).unwrap_or_default();
    // Arrondi à 0,1 million : sinon l'issue changerait à chaque tour d'agent.
    let millions = |n: u64| format!("{:.1}", n as f64 / 1e6).replace('.', ",");
    out += &format!(
        "Aujourd'hui : {}{} fiche(s), {} M{} de tokens\n",
        p.fiches_today,
        max(p.fiches_max.map(u64::from)),
        millions(p.tokens_today),
        p.tokens_max
            .map(|m| format!(" sur {} M", millions(m)))
            .unwrap_or_default(),
    );

    if p.awaiting.is_some() || !p.questions.is_empty() {
        out += "\n### À toi\n\n";
        if let Some(m) = &p.awaiting {
            out += &format!("- Jalon **{}** à valider : `/valider`\n", one_line(m));
        }
        for q in &p.questions {
            let how = if q.can_validate {
                format!(" (`/valider {}`)", q.fiche)
            } else if q.decision {
                format!(" (`/repondre {} <texte>`)", q.fiche)
            } else {
                String::new()
            };
            out += &format!("- **{}** : {}{how}\n", q.fiche, one_line(&q.text));
        }
    }
    let running: Vec<&Fiche> = plan
        .fiches
        .iter()
        .filter(|f| f.state == FicheState::Running)
        .collect();
    if !running.is_empty() {
        out += "\n### En cours\n\n";
        for f in running {
            out += &format!("- **{}** {}{}\n", f.id, one_line(&f.title), pr(f));
        }
    }
    out += "\n### Jalons\n\n| Jalon | Faites | Total |\n| --- | --- | --- |\n";
    for m in plan
        .milestones
        .iter()
        .map(String::as_str)
        .chain([NO_MILESTONE])
    {
        let all: Vec<&Fiche> = plan
            .fiches
            .iter()
            .filter(|f| milestone_of(f) == m && f.state != FicheState::Abandoned)
            .collect();
        if all.is_empty() {
            continue;
        }
        let done = all.iter().filter(|f| f.state == FicheState::Done).count();
        out += &format!(
            "| {} | {done} | {} |\n",
            one_line(m).replace('|', "\\|"),
            all.len()
        );
    }
    out += "\n### Commandes\n\n\
        Écris un commentaire : `/pause`, `/reprise`, `/stop`, `/valider [jalon ou fiche]`, \
        `/corriger <texte>`, `/repondre <fiche> <texte>`. Un texte libre répond à la question en \
        attente. Seuls tes commentaires comptent, relevés chaque minute.\n";
    out
}

/// Ce qui mérite un commentaire : une clé stable, et le texte à publier.
pub fn alerts(plan: &Plan) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(m) = &plan.pilot.awaiting {
        out.push((
            format!("jalon {m}"),
            format!(
                "{MARK}\nJalon **{}** à valider. Réponds `/valider`, ou `/corriger <texte>`.",
                one_line(m)
            ),
        ));
    }
    for q in &plan.pilot.questions {
        let how = if q.can_validate {
            format!("Réponds `/valider {}`.", q.fiche)
        } else if q.session_id.is_some() || q.decision {
            format!(
                "Réponds par un commentaire, ou `/repondre {} <texte>` s'il y a plusieurs questions.",
                q.fiche
            )
        } else {
            "À régler dans Koudmen.".into()
        };
        out.push((
            format!("{} {}", q.fiche, q.text),
            format!("{MARK}\n**{}** : {}\n\n{how}", q.fiche, quiet(&q.text)),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use koudmen_proto::{Pilot, PilotQuestion};

    #[test]
    fn commands() {
        assert_eq!(parse(" /pause \n"), Some(Command::Pause));
        assert_eq!(parse("/Reprise"), Some(Command::Resume));
        assert_eq!(parse("/valider"), Some(Command::Validate(None)));
        assert_eq!(
            parse("/valider M2 merci"),
            Some(Command::Validate(Some("M2".into())))
        );
        assert_eq!(
            parse("/corriger l'export\noublie les archivés"),
            Some(Command::Correct("l'export\noublie les archivés".into()))
        );
        assert_eq!(
            parse("/repondre 004 ISO 8601"),
            Some(Command::Answer("004".into(), "ISO 8601".into()))
        );
        assert!(matches!(parse("/repondre 004"), Some(Command::Unknown(_))));
        assert!(matches!(parse("/deploie"), Some(Command::Unknown(_))));
        assert_eq!(parse("ISO 8601"), Some(Command::Text("ISO 8601".into())));
        assert_eq!(parse(&format!("{MARK}\nJalon à valider")), None);
        assert_eq!(parse("  "), None);
    }

    #[test]
    fn body_and_alerts() {
        let fiche = |id: &str, state| Fiche {
            id: id.into(),
            title: format!("Fiche {id}"),
            milestone: Some("M1".into()),
            state,
            ..Default::default()
        };
        let plan = Plan {
            milestones: vec!["M1".into()],
            fiches: vec![
                fiche("1", FicheState::Done),
                fiche("2", FicheState::Running),
            ],
            pilot: Pilot {
                status: PilotStatus::Question,
                milestone: Some("M1".into()),
                questions: vec![PilotQuestion {
                    session_id: Some("s".into()),
                    fiche: "2".into(),
                    text: "Demander à @quelquun <!-- koudmen --> ?".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let prs = [Pr {
            fiche: "2".into(),
            number: 7,
        }];
        let text = body(&plan, &prs);
        assert!(text.contains("| M1 | 1 | 2 |"), "{text}");
        assert!(text.contains("**2** Fiche 2 · #7"), "{text}");
        assert!(!text.contains("@quelquun"), "aucune mention réelle");
        assert_eq!(text.matches(MARK).count(), 1);
        let a = alerts(&plan);
        assert_eq!(a.len(), 1);
        assert!(a[0].1.contains("/repondre 2"));
        let mut decision = plan.clone();
        decision.pilot.questions[0].session_id = None;
        decision.pilot.questions[0].decision = true;
        assert!(alerts(&decision)[0].1.contains("/repondre 2"));
        assert!(body(&decision, &prs).contains("(`/repondre 2 <texte>`)"));
        assert_eq!(parse(&a[0].1), None, "Koudmen ne se répond pas");
    }
}
