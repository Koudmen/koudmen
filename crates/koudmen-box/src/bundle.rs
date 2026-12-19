//! Bundle OCI (`config.json`) d'un conteneur rootless, au format de `runc spec --rootless`.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::json;

/// Un dossier de l'hôte monté dans le conteneur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bind {
    pub source: PathBuf,
    pub destination: String,
    pub readonly: bool,
}

/// Réseau du conteneur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// Celui de l'hôte : le service écoute directement sur un port de l'hôte.
    // ponytail: pas d'espace réseau isolé ; `pasta` pour isoler et publier les ports plus tard.
    Host,
}

/// Ce qu'il faut pour lancer un conteneur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSpec {
    pub rootfs: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<String>,
    pub cwd: String,
    /// Utilisateur et groupe dans le conteneur, associés à l'utilisateur de l'hôte.
    pub uid: u32,
    pub gid: u32,
    pub host_uid: u32,
    pub host_gid: u32,
    /// Début des plages `/etc/subuid` et `/etc/subgid` de l'utilisateur : le root du conteneur
    /// (qui prépare les montages) y est associé quand le service tourne sous un autre uid.
    pub subids: Option<(u32, u32)>,
    pub binds: Vec<Bind>,
    pub hostname: String,
    pub network: Network,
}

/// Le `config.json` du bundle.
pub fn config_json(spec: &RunSpec) -> serde_json::Value {
    let caps = ["CAP_AUDIT_WRITE", "CAP_KILL", "CAP_NET_BIND_SERVICE"];
    let mut mounts = vec![
        json!({"destination": "/proc", "type": "proc", "source": "proc"}),
        json!({"destination": "/dev", "type": "tmpfs", "source": "tmpfs",
               "options": ["nosuid", "strictatime", "mode=755", "size=65536k"]}),
        json!({"destination": "/dev/pts", "type": "devpts", "source": "devpts",
               "options": ["nosuid", "noexec", "newinstance", "ptmxmode=0666", "mode=0620"]}),
        json!({"destination": "/dev/shm", "type": "tmpfs", "source": "shm",
               "options": ["nosuid", "noexec", "nodev", "mode=1777", "size=65536k"]}),
        json!({"destination": "/dev/mqueue", "type": "mqueue", "source": "mqueue",
               "options": ["nosuid", "noexec", "nodev"]}),
        json!({"destination": "/sys", "type": "none", "source": "/sys",
               "options": ["rbind", "nosuid", "noexec", "nodev", "ro"]}),
        // Racine en lecture seule : ce qui doit s'écrire va dans des tmpfs ou des dossiers montés.
        json!({"destination": "/tmp", "type": "tmpfs", "source": "tmpfs",
               "options": ["nosuid", "nodev", "mode=1777"]}),
        json!({"destination": "/run", "type": "tmpfs", "source": "tmpfs",
               "options": ["nosuid", "nodev", "mode=1777"]}),
        json!({"destination": "/var/run", "type": "tmpfs", "source": "tmpfs",
               "options": ["nosuid", "nodev", "mode=1777"]}),
        json!({"destination": "/etc/resolv.conf", "type": "none", "source": "/etc/resolv.conf",
               "options": ["rbind", "ro"]}),
    ];
    for b in &spec.binds {
        let mut options = vec!["rbind", "nosuid", "nodev"];
        if b.readonly {
            options.push("ro");
        }
        mounts.push(json!({"destination": b.destination, "type": "none",
                           "source": b.source, "options": options}));
    }
    // L'utilisateur du service est l'utilisateur de l'hôte (ses fichiers lui appartiennent) ;
    // le root du conteneur, indispensable à la préparation, prend un identifiant subordonné.
    let mapping = |inner: u32, host: u32, sub: Option<u32>| {
        let mut m = vec![json!({"containerID": inner, "hostID": host, "size": 1})];
        if inner != 0
            && let Some(sub) = sub
        {
            m.insert(0, json!({"containerID": 0, "hostID": sub, "size": 1}));
        }
        m
    };
    let uid_map = mapping(spec.uid, spec.host_uid, spec.subids.map(|s| s.0));
    let gid_map = mapping(spec.gid, spec.host_gid, spec.subids.map(|s| s.1));
    // Réseau de l'hôte (`Network::Host`) : pas d'espace de noms réseau.
    let namespaces = vec![
        json!({"type": "pid"}),
        json!({"type": "ipc"}),
        json!({"type": "uts"}),
        json!({"type": "mount"}),
        json!({"type": "user"}),
    ];
    json!({
        "ociVersion": "1.0.2",
        "process": {
            "terminal": false,
            "user": {"uid": spec.uid, "gid": spec.gid},
            "args": spec.args,
            "env": spec.env,
            "cwd": if spec.cwd.is_empty() { "/" } else { spec.cwd.as_str() },
            "capabilities": {"bounding": caps, "effective": caps, "permitted": caps},
            "rlimits": [{"type": "RLIMIT_NOFILE", "hard": 1024, "soft": 1024}],
            "noNewPrivileges": true
        },
        "root": {"path": spec.rootfs, "readonly": true},
        "hostname": spec.hostname,
        "mounts": mounts,
        "linux": {
            "uidMappings": uid_map,
            "gidMappings": gid_map,
            "namespaces": namespaces,
            "maskedPaths": ["/proc/acpi", "/proc/asound", "/proc/kcore", "/proc/keys",
                            "/proc/latency_stats", "/proc/timer_list", "/proc/timer_stats",
                            "/proc/sched_debug", "/sys/firmware", "/proc/scsi"],
            "readonlyPaths": ["/proc/bus", "/proc/fs", "/proc/irq", "/proc/sys",
                              "/proc/sysrq-trigger"]
        }
    })
}

/// Écrit `dir/config.json`.
pub fn write(dir: &Path, spec: &RunSpec) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let json = serde_json::to_vec_pretty(&config_json(spec)).map_err(io::Error::other)?;
    std::fs::write(dir.join("config.json"), json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rootless_spec_maps_the_container_user_to_the_host_user() {
        let spec = RunSpec {
            rootfs: "/data/images/postgres_16/rootfs".into(),
            args: vec!["docker-entrypoint.sh".into(), "postgres".into()],
            env: vec!["PGPORT=54321".into()],
            cwd: String::new(),
            uid: 999,
            gid: 999,
            host_uid: 1000,
            host_gid: 1000,
            subids: Some((100_000, 200_000)),
            binds: vec![Bind {
                source: "/data/volumes/s/postgres".into(),
                destination: "/var/lib/postgresql/data".into(),
                readonly: false,
            }],
            hostname: "pg-s".into(),
            network: Network::Host,
        };
        let c = config_json(&spec);
        assert_eq!(c["process"]["user"]["uid"], 999);
        assert_eq!(c["process"]["cwd"], "/");
        // root → plage subordonnée ; 999 (postgres) → utilisateur de l'hôte.
        assert_eq!(
            c["linux"]["uidMappings"][0],
            json!({"containerID": 0, "hostID": 100_000, "size": 1})
        );
        assert_eq!(
            c["linux"]["uidMappings"][1],
            json!({"containerID": 999, "hostID": 1000, "size": 1})
        );
        assert_eq!(c["linux"]["gidMappings"][0]["hostID"], 200_000);
        assert_eq!(c["root"]["readonly"], true);
        let ns: Vec<&str> = c["linux"]["namespaces"]
            .as_array()
            .expect("espaces")
            .iter()
            .filter_map(|n| n["type"].as_str())
            .collect();
        assert!(ns.contains(&"user") && !ns.contains(&"network"));
        let data = c["mounts"]
            .as_array()
            .expect("montages")
            .iter()
            .find(|m| m["destination"] == "/var/lib/postgresql/data")
            .expect("volume");
        assert!(
            !data["options"]
                .as_array()
                .expect("options")
                .contains(&json!("ro"))
        );
    }
}
