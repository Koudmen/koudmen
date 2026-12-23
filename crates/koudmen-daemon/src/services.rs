//! Services de dev des sessions (koudmen-box) : un conteneur par service, propre à la session ou
//! partagé par le projet. Lancé par `koudmend box-run` sous Linux, par le moteur d'Apple sur Mac.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
#[cfg(unix)]
use std::time::Duration;

use koudmen_box::config::{Scope, Service};
use koudmen_box::image::ImageStore;
use koudmen_proto::ServiceInfo;
#[cfg(unix)]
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

// Sous Windows, rien ne se lance : seuls les champs du suivi servent.
#[cfg_attr(not(unix), allow(dead_code))]
pub struct Services {
    dir: PathBuf,
    images: ImageStore,
    /// `systemd-run --user --scope -p Delegate=yes` disponible : le lanceur y obtient un cgroup
    /// délégué, indispensable aux conteneurs rootless.
    systemd_run: bool,
    #[cfg(target_os = "macos")]
    engine: koudmen_box::apple::Engine,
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
        #[cfg(target_os = "macos")]
        _ => format!("macOS {}", koudmen_box::apple::macos_version()),
        #[cfg(not(target_os = "macos"))]
        _ => "conteneurs : Linux, WSL2 et macOS".into(),
    }
}

/// Le service répond-il sur son port ?
#[cfg(unix)]
async fn answers(port: u16) -> bool {
    #[cfg(target_os = "macos")]
    return tokio::task::spawn_blocking(move || koudmen_box::apple::answers(port))
        .await
        .unwrap_or(false);
    #[cfg(not(target_os = "macos"))]
    tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_ok()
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
            #[cfg(target_os = "macos")]
            engine: koudmen_box::apple::Engine::new(dir.join("apple")),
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
            return Err(koudmen_box::UNSUPPORTED.into());
        }
        self.launch(&id, session, name, svc, shared, on_exit).await
    }

    /// Commande qui fait tourner le service jusqu'à sa fin, et variables données à l'agent.
    #[cfg(target_os = "macos")]
    async fn command(
        &self,
        id: &str,
        name: &str,
        svc: &Service,
        port: Option<u16>,
    ) -> Result<(tokio::process::Command, Vec<(String, String)>), String> {
        let (cli, run) = self.engine.prepare(id, name, svc, port).await?;
        let mut cmd = tokio::process::Command::new(cli);
        cmd.args(run.args);
        Ok((cmd, run.agent_env))
    }

    #[cfg(target_os = "linux")]
    async fn command(
        &self,
        id: &str,
        name: &str,
        svc: &Service,
        port: Option<u16>,
    ) -> Result<(tokio::process::Command, Vec<(String, String)>), String> {
        let image = self.images.pull(&svc.image).await?;
        let host = koudmen_box::runner::host()?;
        let data = self.dir.join("volumes").join(id);
        std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
        let plan = koudmen_box::service::plan(name, svc, &image, &data, &host, port);
        if plan.spec.uid != 0 && host.subids.is_none() {
            return Err(koudmen_box::runner::subids_hint().into());
        }
        let bundle = self.dir.join("bundles").join(id);
        koudmen_box::bundle::write(&bundle, &plan.spec).map_err(|e| e.to_string())?;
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
            .arg(self.dir.join("state"));
        Ok((cmd, plan.agent_env))
    }

    #[cfg(unix)]
    async fn launch(
        &self,
        id: &str,
        session: &str,
        name: &str,
        svc: &Service,
        shared: bool,
        on_exit: impl FnOnce(String, Option<i32>) + Send + 'static,
    ) -> Result<Started, String> {
        let port = match svc.port {
            Some(_) => Some(koudmen_box::service::free_port().map_err(|e| e.to_string())?),
            None => None,
        };
        let (mut cmd, agent_env) = self.command(id, name, svc, port).await?;
        let logs = self.dir.join("logs");
        std::fs::create_dir_all(&logs).map_err(|e| e.to_string())?;
        let log_path = logs.join(format!("{id}.log"));
        let log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
        cmd.stdin(std::process::Stdio::null())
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
                if answers(port).await {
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
                    self.stop(id, &svc.image, pid);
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
                env: agent_env.clone(),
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
            env: agent_env,
        })
    }

    #[cfg(not(unix))]
    async fn launch(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &Service,
        _: bool,
        _: impl FnOnce(String, Option<i32>) + Send + 'static,
    ) -> Result<Started, String> {
        Err(koudmen_box::UNSUPPORTED.into())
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

    #[cfg(target_os = "macos")]
    fn stop(&self, id: &str, image: &str, _: u32) {
        self.engine.stop(id, image);
    }

    /// SIGTERM au lanceur, qui le transmet au conteneur.
    #[cfg(not(target_os = "macos"))]
    fn stop(&self, _: &str, _: &str, _pid: u32) {
        #[cfg(unix)]
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(_pid as i32),
            nix::sys::signal::Signal::SIGTERM,
        );
    }

    /// La session ne se sert plus de ses services : ceux qui n'ont plus d'utilisateur s'arrêtent.
    pub fn release(&self, session: &str) {
        let mut running = lock(&self.running);
        let mut stop = Vec::new();
        for (id, r) in running.iter_mut() {
            r.users.retain(|u| u != session);
            if r.users.is_empty() {
                stop.push((id.clone(), r.info.image.clone(), r.pid));
            }
        }
        for (id, image, pid) in stop {
            running.remove(&id);
            self.stop(&id, &image, pid);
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
