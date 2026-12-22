//! Publication d'une version (`docs/ARCHITECTURE.md`, « 1.8 — À distance et publication ») :
//! numéro suivant, consigne de la PR de version, notes de la release. Calcul pur.

use serde::Deserialize;

/// Quelle partie du numéro augmente quand la fiche dit seulement `publication: oui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Increment {
    Majeure,
    #[default]
    Mineure,
    Corrective,
}

/// `1.2.3` ou `v1.2.3`, sans suffixe : une préversion n'est pas une version publiée.
pub fn parse(tag: &str) -> Option<(u64, u64, u64)> {
    let mut n = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let mut next = || {
        n.next()
            .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))?
            .parse()
            .ok()
    };
    let v = (next()?, next()?, next()?);
    n.next().is_none().then_some(v)
}

/// Dernière version parmi les tags du dépôt.
pub fn latest<'a>(tags: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    tags.into_iter()
        .filter(|t| parse(t).is_some())
        .max_by_key(|t| parse(t))
}

/// Tag à créer. `asked` : version écrite dans la fiche (vide : calculée). Le préfixe `v` suit
/// l'habitude du dépôt. Erreur si la version existe déjà ou recule.
pub fn next_tag(last: Option<&str>, asked: &str, inc: Increment) -> Result<String, String> {
    let prefix = if last.is_some_and(|t| !t.starts_with('v')) {
        ""
    } else {
        "v"
    };
    let before = last.and_then(parse);
    let v = if asked.is_empty() {
        match (before, inc) {
            (None, _) => (0, 1, 0),
            (Some((a, _, _)), Increment::Majeure) => (a + 1, 0, 0),
            (Some((a, b, _)), Increment::Mineure) => (a, b + 1, 0),
            (Some((a, b, c)), Increment::Corrective) => (a, b, c + 1),
        }
    } else {
        parse(asked).ok_or_else(|| format!("version illisible : « {asked} » (ex. 1.2.0)"))?
    };
    if before.is_some_and(|b| v <= b) {
        return Err(format!(
            "la version {}.{}.{} n'est pas après {}",
            v.0,
            v.1,
            v.2,
            last.unwrap_or_default()
        ));
    }
    Ok(format!("{prefix}{}.{}.{}", v.0, v.1, v.2))
}

/// Complément de consigne pour la fiche qui prépare la PR de version.
pub fn prompt(tag: &str, last: Option<&str>) -> String {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let since = match last {
        Some(t) => format!("depuis le tag `{t}` (`git log {t}..HEAD`)"),
        None => "depuis le début du projet (`git log`)".into(),
    };
    format!(
        "\n\nCette fiche prépare la **version {version}** :\n\
         - passe à {version} tous les fichiers du dépôt qui portent le numéro de version ;\n\
         - ajoute en tête de `CHANGELOG.md` (à créer s'il manque) une section `## [{version}] — \
         <date du jour>` : ce qui change pour les utilisateurs, d'après les fiches faites et les \
         commits {since}. Elle deviendra le texte de la release ;\n\
         - ne crée ni tag ni release : Koudmen les crée après validation de la PR."
    )
}

/// Section de la version dans un `CHANGELOG.md` (sans son titre).
pub fn notes(changelog: &str, tag: &str) -> Option<String> {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let is_title = |l: &str| {
        l.strip_prefix("## ").is_some_and(|t| {
            let t = t.trim().trim_start_matches(['[', 'v']);
            t.strip_prefix(version)
                .is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_digit() || c == '.'))
        })
    };
    let body: Vec<&str> = changelog
        .lines()
        .skip_while(|l| !is_title(l))
        .skip(1)
        .take_while(|l| !l.starts_with("## "))
        .collect();
    let body = body.join("\n").trim().to_owned();
    (!body.is_empty()).then_some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_version() {
        use Increment::*;
        let tags = ["v0.9.0", "v0.10.0", "essai", "v0.11.0-rc1"];
        let last = latest(tags);
        assert_eq!(last, Some("v0.10.0"));
        assert_eq!(next_tag(last, "", Mineure).as_deref(), Ok("v0.11.0"));
        assert_eq!(next_tag(last, "", Majeure).as_deref(), Ok("v1.0.0"));
        assert_eq!(next_tag(last, "", Corrective).as_deref(), Ok("v0.10.1"));
        assert_eq!(next_tag(last, "1.0.0", Mineure).as_deref(), Ok("v1.0.0"));
        assert_eq!(next_tag(None, "", Mineure).as_deref(), Ok("v0.1.0"));
        assert_eq!(
            next_tag(Some("1.0.0"), "", Mineure).as_deref(),
            Ok("1.1.0"),
            "sans préfixe si le dépôt n'en met pas"
        );
        assert!(next_tag(last, "0.10.0", Mineure).is_err());
        assert!(next_tag(last, "bientôt", Mineure).is_err());
    }

    #[test]
    fn notes_come_from_the_changelog() {
        let log = "# Changelog\n\n## [1.2.0] — 2026-12-22\n\n### Ajouté\n\n- Export\n\n\
                   ## [1.1.0]\n\n- Avant\n";
        assert_eq!(
            notes(log, "v1.2.0").as_deref(),
            Some("### Ajouté\n\n- Export")
        );
        assert_eq!(notes(log, "v1.1.0").as_deref(), Some("- Avant"));
        assert_eq!(notes(log, "v1.2"), None);
        assert_eq!(notes(log, "v2.0.0"), None);
        assert!(prompt("v1.2.0", Some("v1.1.0")).contains("## [1.2.0]"));
    }
}
