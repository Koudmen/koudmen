//! Services de dev des sessions (koudmen-box) : un conteneur rootless par service, lancé par
//! `koudmend box-run`, propre à la session ou partagé par le projet.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
#[cfg(target_os = "linux")]
use std::time::Duration;

use koudmen_box::config::{Scope, Service};
use koudmen_box::image::ImageStore;
use koudmen_proto::ServiceInfo;
#[cfg(target_os = "linux")]
use koudmen_proto::ServiceState;

use crate::pty::lock;

/// Un service démarré : ce que la session en affiche et ce que l'agent en reçoit.
pub struct Started {
    pub info: ServiceInfo,
    pub env: Vec<(String, String)>,
}

struct Running {
    pid: u32,
    /// Sessions qui s'en servent (une seule, sauf pour un service partagé).
    users: Vec<String>,
    info: ServiceInfo,
    env: Vec<(String, String)>,
}

// Hors Linux, rien ne se lance : seuls les champs du suivi servent.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub struct Services {
    dir: PathBuf,
    images: ImageStore,
    /// `systemd-run --user --scope -p Delegate=yes` disponible : le lanceur y obtient un cgroup
    /// délégué, indispensable aux conteneurs rootless.
    systemd_run: bool,
    running: Mutex<HashMap<String, Running>>,
}

/// Identifiant de conteneur valide pour `libcontainer` : lettres, chiffres, `-`, `_`, `.`.
pub fn container_id(service: &str, owner: &str) -> String {
    format!("{service}-{owner}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .take(100)
        .collect()
}

/// Description de l'hôte pour la vue Conteneurs.
pub fn host_description() -> String {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let release = release.trim();
    let version: String = release.split('-').next().unwrap_or("").to_owned();
    match () {
        _ if release.to_lowercase().contains("microsoft") => format!("WSL2 · noyau {version}"),
        _ if cfg!(target_os = "linux") => format!("Linux · noyau {version}"),
        _ if cfg!(target_os = "macos") => "macOS (conteneurs : Linux et WSL2 seulement)".into(),
        _ => "conteneurs : Linux et WSL2 seulement".into(),
    }
}

impl Services {
    pub fn new(dir: PathBuf) -> Self {
        let systemd_run = cfg!(target_os = "linux")
            && std::process::Command::new("systemd-run")
                .args(["--user", "--scope", "--quiet", "-p", "Delegate=yes", "true"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
        if cfg!(target_os = "linux") && !systemd_run {
            tracing::info!(
                "systemd-run --user indisponible : les conteneurs demandent un cgroup délégué"
            );
        }
        Self {
            images: ImageStore::new(dir.join("images")),
            dir,
            systemd_run,
            running: Mutex::new(HashMap::new()),
        }
    }

    /// Démarre le service (ou rejoint le service partagé déjà en marche) ; rend la main quand il
    /// répond sur son port. `on_exit(code)` est appelé quand le conteneur s'arrête.
    pub async fn start(
        &self,
        session: &str,
        project: &str,
        name: &str,
        svc: &Service,
        on_exit: impl FnOnce(String, Option<i32>) + Send + 'static,
    ) -> Result<Started, String> {
        let shared = svc.scope == Scope::Project;
        let owner = if shared { project } else { session };
        let id = container_id(name, owner);
        if let Some(r) = lock(&self.running).get_mut(&id) {
            if !r.users.iter().any(|u| u == session) {
                r.users.push(session.to_owned());
            }
            return Ok(Started {
                info: r.info.clone(),
                env: r.env.clone(),
            });
        }
        if !koudmen_box::supported() {
            return Err("conteneurs disponibles sous Linux et WSL2 seulement".into());
        }
        self.launch(&id, session, name, svc, shared, on_exit).await
    }

    #[cfg(target_os = "linux")]
    async fn launch(
        &self,
        id: &str,
        session: &str,
        name: &str,
        svc: &Service,
        shared: bool,
        on_exit: impl FnOnce(String, Option<i32>) + Send + 'static,
    ) -> Result<Started, String> {
        let image = self.images.pull(&svc.image).await?;
        let host = koudmen_box::runner::host()?;
        let port = match svc.port {
            Some(_) => Some(koudmen_box::service::free_port().map_err(|e| e.to_string())?),
            None => None,
        };
        let data = self.dir.join("volumes").join(id);
        std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
        let plan = koudmen_box::service::plan(name, svc, &image, &data, &host, port);
        if plan.spec.uid != 0 && host.subids.is_none() {
            return Err(koudmen_box::runner::subids_hint().into());
        }
        let bundle = self.dir.join("bundles").join(id);
        koudmen_box::bundle::write(&bundle, &plan.spec).map_err(|e| e.to_string())?;
        let logs = self.dir.join("logs");
        std::fs::create_dir_all(&logs).map_err(|e| e.to_string())?;
        let log_path = logs.join(format!("{id}.log"));
        let log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = if self.systemd_run {
            let mut c = tokio::process::Command::new("systemd-run");
            c.args([
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "-p",
                "Delegate=yes",
            ]);
            c.arg(&exe);
            c
        } else {
            tokio::process::Command::new(&exe)
        };
        cmd.arg("box-run")
            .arg(&bundle)
            .arg(id)
            .arg(self.dir.join("state"))
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("lancement de {id} : {e}"))?;
        let pid = child.id().ok_or("conteneur sans processus")?;
        let info = ServiceInfo {
            name: name.to_owned(),
            container: id.to_owned(),
            image: svc.image.clone(),
            port,
            shared,
            state: ServiceState::Running,
            error: None,
        };

        // Prêt quand il répond sur son port (ou tout de suite s'il n'en a pas).
        if let Some(port) = port {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
            loop {
                if tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .is_ok()
                {
                    break;
                }
                if let Ok(Some(status)) = child.try_wait() {
                    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
                    let tail: Vec<&str> = log.lines().rev().take(5).collect();
                    let tail: Vec<&str> = tail.into_iter().rev().collect();
                    return Err(format!(
                        "{name} s'est arrêté ({status}) : {}",
                        tail.join(" / ")
                    ));
                }
                if tokio::time::Instant::now() > deadline {
                    let _ = nix::sys::signal::kill(
                        nix::unistd::Pid::from_raw(pid as i32),
                        nix::sys::signal::Signal::SIGTERM,
                    );
                    return Err(format!(
                        "{name} ne répond pas sur le port {port} après 90 s"
                    ));
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        lock(&self.running).insert(
            id.to_owned(),
            Running {
                pid,
                users: vec![session.to_owned()],
                info: info.clone(),
                env: plan.agent_env.clone(),
            },
        );
        let container = id.to_owned();
        tokio::spawn(async move {
            let code = child.wait().await.ok().and_then(|s| s.code());
            on_exit(container, code);
        });
        tracing::info!(%id, ?port, "service démarré");
        Ok(Started {
            info,
            env: plan.agent_env,
        })
    }

    #[cfg(not(target_os = "linux"))]
    async fn launch(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &Service,
        _: bool,
        _: impl FnOnce(String, Option<i32>) + Send + 'static,
    ) -> Result<Started, String> {
        Err("conteneurs disponibles sous Linux et WSL2 seulement".into())
    }

    /// Commande qui lance `koudmend box-run …` : dans un scope systemd utilisateur délégué quand
    /// c'est possible (le conteneur doit pouvoir créer son cgroup), sinon directement.
    pub fn box_run(&self, exe: &std::path::Path, args: Vec<String>) -> (PathBuf, Vec<String>) {
        if !self.systemd_run {
            return (exe.to_path_buf(), args);
        }
        let mut wrapped: Vec<String> = [
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "-p",
            "Delegate=yes",
        ]
        .map(str::to_owned)
        .to_vec();
        wrapped.push(exe.to_string_lossy().into_owned());
        wrapped.extend(args);
        (PathBuf::from("systemd-run"), wrapped)
    }

    /// Image du bac à sable (tirée au premier usage).
    pub async fn image(&self, reference: &str) -> Result<koudmen_box::image::Image, String> {
        self.images.pull(reference).await
    }

    /// La session ne se sert plus de ses services : ceux qui n'ont plus d'utilisateur s'arrêtent.
    pub fn release(&self, session: &str) {
        let mut running = lock(&self.running);
        let mut stop = Vec::new();
        for (id, r) in running.iter_mut() {
            r.users.retain(|u| u != session);
            if r.users.is_empty() {
                stop.push((id.clone(), r.pid));
            }
        }
        for (id, pid) in stop {
            running.remove(&id);
            #[cfg(not(unix))]
            let _ = pid;
            #[cfg(unix)]
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid as i32),
                nix::sys::signal::Signal::SIGTERM,
            );
            tracing::info!(%id, "service arrêté");
        }
    }

    /// Tous les services (arrêt du daemon).
    pub fn release_all(&self) {
        let sessions: Vec<String> = lock(&self.running)
            .values()
            .flat_map(|r| r.users.clone())
            .collect();
        for s in sessions {
            self.release(&s);
        }
    }

    pub fn forget(&self, container: &str) {
        lock(&self.running).remove(container);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_ids_are_valid() {
        assert_eq!(
            container_id("postgres", "devis-export"),
            "postgres-devis-export"
        );
        assert_eq!(container_id("cache", "projet/api"), "cache-projet-api");
        assert!(!host_description().is_empty());
    }
}
