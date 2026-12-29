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
    /// Permissions de l'agent dans les sessions de fiche (`[agent]`).
    #[serde(default)]
    pub agent: Agent,
    /// Mode pilote (`[pilote]`) : parallélisme et plafonds.
    #[serde(default)]
    pub pilote: Pilote,
    /// Préparation des worktrees (`[worktrees]`).
    #[serde(default)]
    pub worktrees: Worktrees,
}

/// `[worktrees]` : où travaillent les sessions, et ce qu'il leur faut avant de commencer.
///
/// ```toml
/// [worktrees]
/// fixes = true                      # un worktree par acteur, réutilisé
/// copier = [".env", "docker/.pki"]  # fichiers ignorés par Git, copiés s'ils manquent
/// preparation = "./dev up"
///
/// [worktrees.ateliers.ios]          # un second worktree fixe, pour ces fiches-là
/// si = { couche = "ios" }
/// sauf = { pile = "oui" }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Worktrees {
    /// Un worktree fixe pour les fiches, un pour le bureau : une fiche à la fois dans chacun.
    #[serde(default)]
    pub fixes: bool,
    /// Fichiers ou dossiers ignorés par Git, copiés depuis le dépôt principal s'ils manquent.
    #[serde(default)]
    pub copier: Vec<String>,
    /// Commande lancée dans le worktree avant l'agent d'une nouvelle session.
    #[serde(default)]
    pub preparation: Option<String>,
    /// Avec `fixes`, d'autres worktrees fixes (`<dépôt>-atelier-<nom>`), une fiche à la fois chacun.
    #[serde(default)]
    pub ateliers: BTreeMap<String, Atelier>,
}

/// `[worktrees.ateliers.<nom>]` : les fiches qu'il prend, d'après leur en-tête.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Atelier {
    /// Champs de l'en-tête que la fiche doit tous avoir.
    pub si: BTreeMap<String, String>,
    /// Un seul de ceux-ci suffit à l'écarter.
    #[serde(default)]
    pub sauf: BTreeMap<String, String>,
}

/// `[agent]` : ce que l'agent d'une fiche peut faire sans demander.
///
/// ```toml
/// [agent]
/// permission_mode = "acceptEdits"   # ou dontAsk, auto, bypassPermissions (avec [sandbox])
/// commandes = ["npm test", "npm run lint"]
/// modele = "sonnet"                 # l'en-tête d'une fiche l'emporte
/// effort = "medium"
/// roles = false                     # sans les rôles de Koudmen (architecte, testeur…)
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Agent {
    #[serde(default)]
    pub permission_mode: Option<String>,
    /// Commandes autorisées, avec tous leurs arguments.
    #[serde(default)]
    pub commandes: Vec<String>,
    /// Modèle et effort des fiches qui n'en demandent pas (sinon, réglage de l'agent).
    #[serde(default)]
    pub modele: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// Rôles de Koudmen donnés à Claude Code, dans toutes les sessions du projet (oui si absent).
    #[serde(default)]
    pub roles: Option<bool>,
}

/// Modes de permission acceptés dans `[agent]`.
pub const PERMISSION_MODES: &[&str] = &["acceptEdits", "dontAsk", "auto", "bypassPermissions"];

/// `[pilote]` : enchaînement des fiches sans clic.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Pilote {
    /// Fiches en cours en même temps, au plus.
    #[serde(default = "Pilote::default_parallelisme")]
    pub parallelisme: usize,
    #[serde(default)]
    pub fiches_par_jour: Option<u32>,
    /// Tokens par jour, hors lectures du cache.
    #[serde(default)]
    pub tokens_par_jour: Option<u64>,
    /// Corrections demandées à l'agent, au plus, avant de te poser la question.
    #[serde(default = "Pilote::default_essais")]
    pub essais_par_fiche: u32,
    /// Commande lancée dans le worktree avant d'ouvrir la PR (elle doit réussir).
    #[serde(default)]
    pub test: Option<String>,
    /// Tient une issue GitHub « tableau de bord », et obéit à tes commentaires.
    #[serde(default)]
    pub tableau: bool,
    /// Compte dédié, connu de `gh`, qui écrit le tableau de bord, ouvre et merge les PR : GitHub
    /// ne notifie pas tes propres actions et ne laisse pas approuver sa propre PR. Un nom de
    /// compte, jamais un jeton.
    #[serde(default)]
    pub compte: Option<String>,
    /// Le bureau est lancé quand il reste moins de fiches à faire que ce seuil (0 : jamais).
    #[serde(default = "Pilote::default_seuil")]
    pub seuil_fiches: usize,
    /// Sessions bureau lancées par le pilote, au plus, par jour (0 : aucune).
    #[serde(default = "Pilote::default_bureau")]
    pub bureau_par_jour: u32,
    /// Merge seul la PR « Plan » du bureau lancé par le pilote, si elle n'affaiblit rien.
    #[serde(default = "Pilote::default_plan_auto")]
    pub plan_auto: bool,
}

impl Pilote {
    fn default_seuil() -> usize {
        2
    }
    fn default_bureau() -> u32 {
        10
    }
    fn default_plan_auto() -> bool {
        true
    }
    fn default_parallelisme() -> usize {
        1
    }
    fn default_essais() -> u32 {
        3
    }
}

impl Default for Pilote {
    fn default() -> Self {
        Self {
            parallelisme: Self::default_parallelisme(),
            fiches_par_jour: None,
            tokens_par_jour: None,
            essais_par_fiche: Self::default_essais(),
            test: None,
            tableau: false,
            compte: None,
            seuil_fiches: Self::default_seuil(),
            bureau_par_jour: Self::default_bureau(),
            plan_auto: Self::default_plan_auto(),
        }
    }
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
    /// Autres fichiers ou dossiers que le bureau peut écrire (registres, décisions).
    #[serde(default)]
    pub chemins_bureau: Vec<String>,
    /// Modèle de la session bureau (le plus fort par défaut).
    #[serde(default)]
    pub modele_bureau: Option<String>,
    /// Effort de la session bureau (sinon, réglage de l'agent).
    #[serde(default)]
    pub effort_bureau: Option<String>,
    /// Ce que tu valides toi-même en mode pilote.
    #[serde(default)]
    pub validation: koudmen_proto::Validation,
    /// Façon de merger les PR.
    #[serde(default)]
    pub fusion: koudmen_proto::MergeMethod,
    /// Partie du numéro de version qui augmente à chaque publication.
    #[serde(default)]
    pub version: koudmen_orchestrator::publication::Increment,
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
            chemins_bureau: Vec::new(),
            modele_bureau: None,
            effort_bureau: None,
            validation: Default::default(),
            fusion: Default::default(),
            version: Default::default(),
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
    if let Some(mode) = &config.agent.permission_mode
        && !PERMISSION_MODES.contains(&mode.as_str())
    {
        return Err(format!(
            "koudmen.toml : [agent].permission_mode « {mode} » inconnu ({})",
            PERMISSION_MODES.join(", ")
        ));
    }
    for (name, a) in &config.worktrees.ateliers {
        // Le nom finit dans un chemin.
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !valid {
            return Err(format!("koudmen.toml : nom d'atelier invalide « {name} »"));
        }
        if a.si.is_empty() {
            return Err(format!(
                "koudmen.toml : [worktrees.ateliers.{name}] sans condition `si`"
            ));
        }
    }
    if !config.worktrees.ateliers.is_empty() && !config.worktrees.fixes {
        return Err("koudmen.toml : [worktrees.ateliers] demande `fixes = true`".into());
    }
    if config.pilote.parallelisme == 0 {
        return Err("koudmen.toml : [pilote].parallelisme vaut au moins 1".into());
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
    fn parses_the_pilot_sections() {
        use koudmen_proto::{MergeMethod, Validation};
        let c = parse(
            r#"
[projet]
validation = "chaque-fiche"
fusion = "merge"

[agent]
permission_mode = "acceptEdits"
commandes = ["npm test"]

[pilote]
parallelisme = 2
fiches_par_jour = 10
tokens_par_jour = 5_000_000
"#,
        )
        .expect("configuration");
        let p = c.projet.expect("[projet]");
        assert_eq!(
            (p.validation, p.fusion),
            (Validation::ChaqueFiche, MergeMethod::Merge)
        );
        assert_eq!(c.agent.commandes, ["npm test"]);
        assert_eq!(
            (c.pilote.parallelisme, c.pilote.essais_par_fiche),
            (2, 3),
            "essais par défaut"
        );
        assert_eq!(c.pilote.tokens_par_jour, Some(5_000_000));
        let p = &c.pilote;
        assert!(p.plan_auto && p.seuil_fiches == 2 && p.bureau_par_jour == 10);
        let c = parse("[pilote]\nplan_auto = false\nbureau_par_jour = 0\n").expect("réglé");
        assert!(!c.pilote.plan_auto && c.pilote.bureau_par_jour == 0);
        assert_eq!(Pilote::default(), parse("").expect("vide").pilote);
        assert_eq!(c.agent.roles, None);
        let c = parse("[agent]\nroles = false\n").expect("sans rôles");
        assert_eq!(c.agent.roles, Some(false));
        assert!(parse("[agent]\npermission_mode = \"yolo\"").is_err());
        assert!(parse("[pilote]\nparallelisme = 0").is_err());
        assert!(parse("[projet]\nvalidation = \"jamais\"").is_err());
    }

    #[test]
    fn checks_the_ateliers() {
        let toml = |head: &str, name: &str, body: &str| {
            parse(&format!(
                "[worktrees]\n{head}\n[worktrees.ateliers.{name}]\n{body}\n"
            ))
        };
        let c = toml("fixes = true", "ios", "si = { couche = \"ios\" }").expect("atelier");
        assert_eq!(c.worktrees.ateliers["ios"].si["couche"], "ios");
        assert!(
            toml("", "ios", "si = { couche = \"ios\" }").is_err(),
            "sans `fixes`"
        );
        assert!(
            toml("fixes = true", "ios", "si = {}").is_err(),
            "prendrait tout"
        );
        assert!(toml("fixes = true", "\"../x\"", "si = { a = \"b\" }").is_err());
    }

    #[test]
    fn missing_file_is_not_an_error() {
        assert_eq!(
            load(&std::env::temp_dir().join("koudmen-pas-de-toml")).expect("absent"),
            None
        );
    }
}
