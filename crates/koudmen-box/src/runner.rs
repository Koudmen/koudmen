//! Lancement d'un conteneur avec `libcontainer`, depuis un processus mono-thread
//! (`koudmend box-run`) : `libcontainer` crée ses processus par `clone`, ce qui n'est sûr
//! qu'avant l'apparition d'autres threads.
//!
//! Le processus attend la fin du conteneur, lui transmet SIGTERM, SIGINT et SIGHUP, puis le
//! supprime. Ses entrées et sorties sont celles du conteneur (fichier journal pour un service,
//! terminal pour le bac à sable de l'agent).

use std::path::Path;

use libcontainer::container::Container;
use libcontainer::container::builder::ContainerBuilder;
use libcontainer::syscall::syscall::SyscallType;
use nix::sys::signal::{SigSet, Signal, kill};
use nix::sys::wait::{WaitStatus, waitpid};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// L'utilisateur courant et ses plages `/etc/subuid` et `/etc/subgid`.
pub fn host() -> Result<crate::service::Host, String> {
    let uid = nix::unistd::getuid().as_raw();
    let gid = nix::unistd::getgid().as_raw();
    let name = nix::unistd::User::from_uid(nix::unistd::getuid())
        .ok()
        .flatten()
        .map(|u| u.name)
        .unwrap_or_default();
    let read = |f: &str| std::fs::read_to_string(f).unwrap_or_default();
    let subids = crate::service::subid_start(&read("/etc/subuid"), &name, uid).zip(
        crate::service::subid_start(&read("/etc/subgid"), &name, gid),
    );
    Ok(crate::service::Host { uid, gid, subids })
}

/// Explique ce qui manque pour lancer un service sous un autre utilisateur que root.
pub fn subids_hint() -> &'static str {
    "plage d'identifiants subordonnés requise : `sudo apt install uidmap` et \
     `sudo usermod --add-subuids 100000-165535 --add-subgids 100000-165535 $USER`"
}

/// cgroup (v2) du processus courant, d'après `/proc/self/cgroup`.
fn own_cgroup() -> Result<String, String> {
    let text = std::fs::read_to_string("/proc/self/cgroup").map_err(err)?;
    text.lines()
        .find_map(|l| l.strip_prefix("0::"))
        .map(str::to_owned)
        .ok_or_else(|| "cgroup v2 requis (hiérarchie unifiée)".to_owned())
}

/// Place le conteneur dans un sous-cgroup du lanceur : sans root, c'est le seul endroit où
/// l'on peut le créer, à condition que le cgroup du lanceur soit délégué à l'utilisateur
/// (scope systemd `--user -p Delegate=yes`, que le daemon demande quand systemd est là).
fn set_cgroup_path(bundle: &Path, id: &str) -> Result<(), String> {
    let path = bundle.join("config.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).map_err(err)?).map_err(err)?;
    let parent = own_cgroup()?;
    let parent = parent.trim_end_matches('/');
    // Le lanceur passe dans une feuille de son cgroup : le parent n'a plus de processus, et la
    // règle « pas de processus internes » de cgroup v2 laisse le conteneur s'y installer.
    // Sans effet (et sans erreur) si le cgroup n'est pas délégué.
    let leaf = std::path::Path::new("/sys/fs/cgroup")
        .join(parent.trim_start_matches('/'))
        .join("koudmen-runner");
    if std::fs::create_dir_all(&leaf).is_ok() {
        let _ = std::fs::write(leaf.join("cgroup.procs"), std::process::id().to_string());
    }
    let cgroup = format!("{parent}/koudmen-{id}");
    config["linux"]["cgroupsPath"] = serde_json::Value::String(cgroup);
    std::fs::write(&path, serde_json::to_vec_pretty(&config).map_err(err)?).map_err(err)
}

/// Lance le conteneur `id` décrit par `bundle/config.json` ; renvoie son code de sortie.
pub fn run(bundle: &Path, id: &str, state_root: &Path) -> Result<i32, String> {
    std::fs::create_dir_all(state_root).map_err(err)?;
    set_cgroup_path(bundle, id)?;
    // Une instance précédente (plantage, arrêt brutal) bloquerait l'identifiant.
    if let Ok(mut old) = Container::load(state_root.join(id)) {
        let _ = old.delete(true);
    }
    let (mut container, _) = ContainerBuilder::new(id.to_owned(), SyscallType::Linux)
        .with_root_path(state_root)
        .map_err(err)?
        .as_init(bundle)
        .with_systemd(false)
        .with_detach(false)
        .build()
        .map_err(|e| {
            let hint = if e.to_string().contains("ermission") {
                " (cgroup non délégué : lance koudmend dans un scope systemd utilisateur, \
                 `systemd-run --user --scope -p Delegate=yes`)"
            } else {
                ""
            };
            format!("création du conteneur {id} : {e}{hint}")
        })?;
    // Les signaux d'arrêt sont bloqués entre la création du conteneur, dont le processus ne les
    // hérite donc pas, et son démarrage : un signal reçu plus tard, mais avant le thread qui les
    // transmet, tuerait le lanceur et laisserait le conteneur tourner seul.
    let mut stop = SigSet::empty();
    // SIGWINCH : le terminal de la session a changé de taille (bac à sable de l'agent).
    for s in [
        Signal::SIGTERM,
        Signal::SIGINT,
        Signal::SIGHUP,
        Signal::SIGWINCH,
    ] {
        stop.add(s);
    }
    stop.thread_block().map_err(err)?;
    container
        .start()
        .map_err(|e| format!("démarrage du conteneur {id} : {e}"))?;
    // `libcontainer` a sa propre version de `nix` : on repasse par l'entier.
    let pid =
        nix::unistd::Pid::from_raw(container.pid().ok_or("conteneur sans processus")?.as_raw());
    std::thread::spawn(move || {
        while let Ok(sig) = stop.wait() {
            let _ = kill(pid, sig);
        }
    });

    let code = loop {
        match waitpid(pid, None) {
            Ok(WaitStatus::Exited(_, code)) => break code,
            Ok(WaitStatus::Signaled(_, sig, _)) => break 128 + sig as i32,
            Ok(_) | Err(nix::errno::Errno::EINTR) => continue,
            Err(e) => return Err(format!("attente du conteneur {id} : {e}")),
        }
    };
    if let Err(e) = container.delete(true) {
        tracing::warn!("suppression du conteneur {id} : {e}");
    }
    Ok(code)
}
