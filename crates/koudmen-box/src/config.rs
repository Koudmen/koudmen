//! `koudmen.toml`, versionné à la racine du dépôt : bac à sable, services de dev, relecteur, mode projet.
//!
//! ```toml
//! [services.postgres]
//! image = "postgres:16"
//! env = { POSTGRES_PASSWORD = "dev" }
//! port = 5432          # Koudmen publie un port libre et l'injecte en DATABASE_URL
//!
//! [services.redis]
//! image = "redis:7"
//! scope = "projet"     # un seul pour toutes les sessions du projet
//! ```

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct BoxConfig {
    #[serde(default)]
    pub sandbox: Option<Sandbox>,
    #[serde(default)]
    pub services: BTreeMap<String, Service>,
    /// Agent relecteur des PR (`[review]`) : sa présence l'active.
    #[serde(default)]
    pub review: Option<Review>,
    /// Mode projet (`[projet]`) : sources du bureau, plan, fiches.
    #[serde(default)]
    pub projet: Option<Projet>,
}

/// `[projet]` : ce que le bureau lit et écrit, et où sont les fiches.
///
/// ```toml
/// [projet]
/// sources = ["docs/besoins", "docs/maquette"]
/// plan = "docs/PLAN.md"
/// fiches = "docs/taches"
/// modele_bureau = "opus"
///
/// [projet.format]          # facultatif : en-têtes qui diffèrent des noms connus
/// statut = "etat"
/// statuts = { ok = "faite" }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Projet {
    #[serde(default = "Projet::default_sources")]
    pub sources: Vec<String>,
    #[serde(default = "Projet::default_plan")]
    pub plan: String,
    #[serde(default = "Projet::default_fiches")]
    pub fiches: String,
    /// Modèle de la session bureau (le plus fort par défaut).
    #[serde(default)]
    pub modele_bureau: Option<String>,
    #[serde(default)]
    pub format: koudmen_orchestrator::fiches::Format,
}

impl Projet {
    fn default_sources() -> Vec<String> {
        vec!["docs/besoins".into(), "docs/maquette".into()]
    }
    fn default_plan() -> String {
        "docs/PLAN.md".into()
    }
    fn default_fiches() -> String {
        "docs/taches".into()
    }
}

impl Default for Projet {
    fn default() -> Self {
        Self {
            sources: Self::default_sources(),
            plan: Self::default_plan(),
            fiches: Self::default_fiches(),
            modele_bureau: None,
            format: Default::default(),
        }
    }
}

/// `[review]` : chaque nouveau commit d'une PR est relu par un agent headless.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Review {
    /// Modèle du relecteur (sinon celui de Claude Code par défaut).
    #[serde(default)]
    pub model: Option<String>,
    /// Consignes ajoutées à la relecture (points à surveiller dans ce dépôt).
    #[serde(default)]
    pub instructions: Option<String>,
}

/// Bac à sable de l'agent (étape suivante).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Sandbox {
    pub image: String,
    #[serde(default)]
    pub mounts: Vec<String>,
    #[serde(default)]
    pub network: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub enum Scope {
    /// Un service par session (son worktree).
    #[default]
    #[serde(rename = "worktree")]
    Worktree,
    /// Un service partagé par les sessions du projet.
    #[serde(rename = "projet", alias = "project")]
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Service {
    pub image: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Port d'écoute habituel du service ; Koudmen en choisit un libre sur l'hôte.
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub scope: Scope,
    /// Utilisateur du conteneur (nom ou uid) ; sinon celui de l'image, ou celui qui porte le
    /// nom du service dans l'image (`postgres`, `redis`…).
    #[serde(default)]
    pub user: Option<String>,
    /// Remplace l'entrée et la commande de l'image.
    #[serde(default)]
    pub command: Option<Vec<String>>,
}

/// Lit `koudmen.toml` à la racine de `dir`. `Ok(None)` s'il n'y en a pas.
pub fn load(dir: &Path) -> Result<Option<BoxConfig>, String> {
    let path = dir.join("koudmen.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{} : {e}", path.display())),
    };
    parse(&text).map(Some)
}

pub fn parse(text: &str) -> Result<BoxConfig, String> {
    let config: BoxConfig = toml::from_str(text).map_err(|e| format!("koudmen.toml : {e}"))?;
    for (name, s) in &config.services {
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !valid {
            return Err(format!("koudmen.toml : nom de service invalide « {name} »"));
        }
        if s.image.trim().is_empty() {
            return Err(format!("koudmen.toml : [services.{name}] sans image"));
        }
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_example() {
        let c = parse(
            r#"
[sandbox]
image = "ghcr.io/koudmen/dev-php:8.4"
mounts = ["~/.composer/cache:/root/.composer/cache"]
network = "restricted"

[services.postgres]
image = "postgres:16"
env = { POSTGRES_PASSWORD = "dev" }
port = 5432

[services.redis]
image = "redis:7"
scope = "projet"
"#,
        )
        .expect("configuration");
        assert_eq!(
            c.sandbox.as_ref().map(|s| s.image.as_str()),
            Some("ghcr.io/koudmen/dev-php:8.4")
        );
        let pg = &c.services["postgres"];
        assert_eq!((pg.port, pg.scope), (Some(5432), Scope::Worktree));
        assert_eq!(pg.env["POSTGRES_PASSWORD"], "dev");
        assert_eq!(c.services["redis"].scope, Scope::Project);
    }

    #[test]
    fn rejects_bad_configs() {
        assert!(parse("[services.pg]\nport = 1").is_err(), "sans image");
        assert!(
            parse("[services.\"a b\"]\nimage = \"x\"").is_err(),
            "nom invalide"
        );
        assert!(parse("[services.pg]\nimage = \"x\"\nscope = \"partout\"").is_err());
        assert_eq!(parse("").expect("vide"), BoxConfig::default());
    }

    #[test]
    fn parses_the_projet_section() {
        let c =
            parse("[projet]\nfiches = \"tasks\"\n[projet.format]\nstatuts = { ok = \"faite\" }\n")
                .expect("configuration");
        let p = c.projet.expect("[projet]");
        assert_eq!(p.fiches, "tasks");
        assert_eq!(p.plan, "docs/PLAN.md", "valeur par défaut");
        assert_eq!(p.format.statuts["ok"], "faite");
        assert_eq!(parse("").expect("vide").projet, None);
    }

    #[test]
    fn missing_file_is_not_an_error() {
        assert_eq!(
            load(&std::env::temp_dir().join("koudmen-pas-de-toml")).expect("absent"),
            None
        );
    }
}
