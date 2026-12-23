//! koudmen-box (`docs/ARCHITECTURE.md`, « Conteneurs sans Docker ») : conteneurs rootless pour
//! les services de dev (PostgreSQL, Redis… par worktree) et, à l'étape suivante, le bac à sable
//! des agents. Pas de démon root, pas de Docker : chaque conteneur est lancé par
//! `koudmend box-run`, un processus mono-thread qui utilise `libcontainer` (youki).
//!
//! Linux (WSL2 sous Windows), et les services sur les Mac à puce Apple par le moteur d'Apple
//! (module `apple`). Ailleurs, les fonctions de description (configuration, images, bundles)
//! marchent, mais [`supported`] est faux et rien ne s'exécute.

#[cfg(target_os = "macos")]
pub mod apple;
pub mod bundle;
pub mod config;
pub mod image;
pub mod sandbox;
pub mod service;

#[cfg(target_os = "linux")]
pub mod runner;

/// Les services de dev peuvent-ils tourner sur cette machine ?
pub fn supported() -> bool {
    #[cfg(target_os = "macos")]
    return apple::supported();
    #[cfg(not(target_os = "macos"))]
    cfg!(target_os = "linux")
}

/// Pourquoi [`supported`] est faux.
pub const UNSUPPORTED: &str = if cfg!(target_os = "macos") {
    "les conteneurs demandent un Mac à puce Apple et macOS 26 ou plus"
} else {
    "conteneurs disponibles sous Linux, WSL2 et macOS"
};

/// Le bac à sable de l'agent peut-il tourner ici ? Pas encore sur Mac (voir `apple`).
pub fn sandbox_supported() -> bool {
    cfg!(target_os = "linux")
}
