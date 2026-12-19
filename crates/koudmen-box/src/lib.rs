//! koudmen-box (`docs/ARCHITECTURE.md`, « Conteneurs sans Docker ») : conteneurs rootless pour
//! les services de dev (PostgreSQL, Redis… par worktree) et, à l'étape suivante, le bac à sable
//! des agents. Pas de démon root, pas de Docker : chaque conteneur est lancé par
//! `koudmend box-run`, un processus mono-thread qui utilise `libcontainer` (youki).
//!
//! Linux seulement (WSL2 sous Windows). Ailleurs, les fonctions de description (configuration,
//! images, bundles) marchent, mais [`supported`] est faux et rien ne s'exécute.

pub mod bundle;
pub mod config;
pub mod image;
pub mod sandbox;
pub mod service;

#[cfg(target_os = "linux")]
pub mod runner;

/// Les conteneurs peuvent-ils tourner sur cette plateforme ?
pub fn supported() -> bool {
    cfg!(target_os = "linux")
}
