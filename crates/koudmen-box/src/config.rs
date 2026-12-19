//! `koudmen.toml`, versionné à la racine du dépôt : bac à sable, services de dev, relecteur.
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
    fn missing_file_is_not_an_error() {
        assert_eq!(
            load(&std::env::temp_dir().join("koudmen-pas-de-toml")).expect("absent"),
            None
        );
    }
}
