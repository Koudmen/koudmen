//! Plan d'un service de dev : comment le lancer (utilisateur, port, données) et ce que l'agent
//! en reçoit (`DATABASE_URL`, `REDIS_URL`, `<NOM>_PORT`).

use std::net::TcpListener;
use std::path::Path;

use crate::bundle::{Bind, Network, RunSpec};
use crate::config::Service;
use crate::image::Image;

/// L'utilisateur de l'hôte qui lance les conteneurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Host {
    pub uid: u32,
    pub gid: u32,
    /// Début de ses plages `/etc/subuid` et `/etc/subgid`, s'il en a.
    pub subids: Option<(u32, u32)>,
}

/// Début de la plage subordonnée de `user` (nom ou uid) dans un fichier `/etc/subuid`.
pub fn subid_start(text: &str, name: &str, id: u32) -> Option<u32> {
    text.lines().find_map(|l| {
        let mut f = l.split(':');
        let (who, start, count) = (f.next()?, f.next()?, f.next()?);
        let matches = who == name || who.parse::<u32>().ok() == Some(id);
        (matches && count.trim().parse::<u32>().ok()? > 0).then(|| start.trim().parse().ok())?
    })
}

/// Un service prêt à lancer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub spec: RunSpec,
    /// Port de l'hôte où le service écoute.
    pub port: Option<u16>,
    /// Variables données à l'agent pour joindre le service.
    pub agent_env: Vec<(String, String)>,
}

/// Un port libre de l'hôte.
pub fn free_port() -> std::io::Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

/// Cherche un utilisateur (nom ou uid) dans `/etc/passwd` de l'image : (uid, gid).
pub fn lookup_user(rootfs: &Path, user: &str) -> Option<(u32, u32)> {
    let (name, group) = user.split_once(':').unwrap_or((user, ""));
    let passwd = std::fs::read_to_string(rootfs.join("etc/passwd")).unwrap_or_default();
    let entry = passwd
        .lines()
        .map(|l| l.split(':').collect::<Vec<_>>())
        .find(|f| f.len() > 3 && (f[0] == name || f[2] == name));
    let (uid, gid) = match entry {
        Some(f) => (f[2].parse().ok()?, f[3].parse().ok()?),
        None => {
            let uid = name.parse().ok()?;
            (uid, uid)
        }
    };
    Some((uid, group.parse().unwrap_or(gid)))
}

fn image_name(reference: &str) -> &str {
    let without_tag = reference.split(['@', ':']).next().unwrap_or(reference);
    without_tag.rsplit('/').next().unwrap_or(without_tag)
}

fn get<'a>(env: &'a [String], key: &str) -> Option<&'a str> {
    env.iter()
        .rev()
        .find_map(|e| e.strip_prefix(key)?.strip_prefix('='))
}

pub const POSTGRES_DATA: &str = "/var/lib/postgresql/data";

/// Dossier des données dans le conteneur, pour les images connues.
pub fn data_path(image: &str) -> Option<&'static str> {
    match image_name(image) {
        "postgres" => Some(POSTGRES_DATA),
        "redis" | "valkey" => Some("/data"),
        "mysql" | "mariadb" => Some("/var/lib/mysql"),
        _ => None,
    }
}

/// Signal d'arrêt : sur SIGTERM, PostgreSQL attend que ses clients partent.
pub fn stop_signal(image: &str) -> &'static str {
    match image_name(image) {
        "postgres" => "SIGINT",
        _ => "SIGTERM",
    }
}

/// Variables du service : celles de `koudmen.toml`, et le mot de passe que PostgreSQL exige.
pub fn service_env(service: &Service) -> Vec<String> {
    let mut env: Vec<String> = service
        .env
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    if image_name(&service.image) == "postgres"
        && get(&env, "POSTGRES_PASSWORD").is_none()
        && get(&env, "POSTGRES_HOST_AUTH_METHOD").is_none()
    {
        env.push("POSTGRES_PASSWORD=dev".into());
    }
    env
}

/// Variables données à l'agent pour joindre le service sur `port` de l'hôte.
pub fn agent_env(
    name: &str,
    image: &str,
    env: &[String],
    port: Option<u16>,
) -> Vec<(String, String)> {
    let Some(p) = port else { return Vec::new() };
    let upper = name.to_uppercase().replace('-', "_");
    let mut out = vec![
        (format!("{upper}_HOST"), "127.0.0.1".to_owned()),
        (format!("{upper}_PORT"), p.to_string()),
    ];
    match image_name(image) {
        "postgres" => {
            let user = get(env, "POSTGRES_USER").unwrap_or("postgres");
            let password = get(env, "POSTGRES_PASSWORD").unwrap_or("");
            let db = get(env, "POSTGRES_DB").unwrap_or(user);
            out.push((
                "DATABASE_URL".into(),
                format!("postgresql://{user}:{password}@127.0.0.1:{p}/{db}"),
            ));
        }
        "redis" | "valkey" => out.push(("REDIS_URL".into(), format!("redis://127.0.0.1:{p}"))),
        _ => {}
    }
    out
}

/// Prépare le lancement du service `name` pour la session (ou le projet) `owner`.
/// `data` : dossier de l'hôte qui garde les données du service.
pub fn plan(
    name: &str,
    service: &Service,
    image: &Image,
    data: &Path,
    host: &Host,
    port: Option<u16>,
) -> Plan {
    let kind = image_name(&service.image);
    // Utilisateur : celui demandé, celui de l'image, ou celui qui porte le nom du service.
    let (uid, gid) = service
        .user
        .as_deref()
        .or(Some(image.config.user.as_str()).filter(|u| !u.is_empty()))
        .and_then(|u| lookup_user(&image.rootfs, u))
        .or_else(|| lookup_user(&image.rootfs, kind))
        .or_else(|| lookup_user(&image.rootfs, name))
        .unwrap_or((0, 0));
    let mut args = match &service.command {
        Some(cmd) => cmd.clone(),
        None => [image.config.entrypoint.clone(), image.config.cmd.clone()].concat(),
    };
    let mut env = image.config.env.clone();
    env.extend(service_env(service));
    match (kind, port) {
        ("postgres", Some(p)) => env.push(format!("PGPORT={p}")),
        ("redis" | "valkey", Some(p)) => args.extend(["--port".into(), p.to_string()]),
        ("mysql" | "mariadb", Some(p)) => env.push(format!("MYSQL_TCP_PORT={p}")),
        (_, Some(p)) => env.push(format!("PORT={p}")),
        (_, None) => {}
    }
    let binds = port
        .and_then(|_| data_path(&service.image))
        .map(|destination| Bind {
            source: data.to_path_buf(),
            destination: destination.into(),
            readonly: false,
        })
        .into_iter()
        .collect();
    let agent_env = agent_env(name, &service.image, &env, port);
    Plan {
        spec: RunSpec {
            rootfs: image.rootfs.clone(),
            args,
            env,
            cwd: image.config.workdir.clone(),
            uid,
            gid,
            host_uid: host.uid,
            host_gid: host.gid,
            subids: host.subids,
            binds,
            hostname: name.to_owned(),
            network: Network::Host,
        },
        port,
        agent_env,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Scope, Service};
    use crate::image::ImageConfig;

    const HOST: Host = Host {
        uid: 1000,
        gid: 1000,
        subids: Some((100_000, 100_000)),
    };

    fn image(dir: &Path, reference: &str, cmd: &[&str]) -> Image {
        std::fs::create_dir_all(dir.join("etc")).expect("etc");
        std::fs::write(
            dir.join("etc/passwd"),
            "root:x:0:0:root:/root:/bin/sh\npostgres:x:999:999::/var/lib/postgresql:/bin/bash\nredis:x:100:101::/data:/sbin/nologin\n",
        )
        .expect("passwd");
        Image {
            reference: reference.into(),
            rootfs: dir.to_path_buf(),
            config: ImageConfig {
                entrypoint: vec!["docker-entrypoint.sh".into()],
                cmd: cmd.iter().map(|s| (*s).to_owned()).collect(),
                env: vec!["PATH=/usr/bin".into()],
                ..Default::default()
            },
        }
    }

    fn service(image: &str) -> Service {
        Service {
            image: image.into(),
            env: Default::default(),
            port: Some(5432),
            scope: Scope::Worktree,
            user: None,
            command: None,
        }
    }

    #[test]
    fn postgres_runs_as_postgres_on_a_free_port() {
        let dir = std::env::temp_dir().join(format!("koudmen-box-pg-{}", std::process::id()));
        let img = image(&dir, "postgres:16", &["postgres"]);
        let p = plan(
            "postgres",
            &service("postgres:16"),
            &img,
            Path::new("/data/pg"),
            &HOST,
            Some(54321),
        );
        assert_eq!(
            (p.spec.uid, p.spec.gid),
            (999, 999),
            "utilisateur postgres de l'image"
        );
        assert_eq!(p.spec.args, ["docker-entrypoint.sh", "postgres"]);
        assert!(p.spec.env.contains(&"PGPORT=54321".to_owned()));
        assert!(p.spec.env.contains(&"POSTGRES_PASSWORD=dev".to_owned()));
        assert_eq!(p.spec.binds[0].destination, "/var/lib/postgresql/data");
        let url = p
            .agent_env
            .iter()
            .find(|(k, _)| k == "DATABASE_URL")
            .map(|(_, v)| v.as_str());
        assert_eq!(
            url,
            Some("postgresql://postgres:dev@127.0.0.1:54321/postgres")
        );
        assert!(
            p.agent_env
                .contains(&("POSTGRES_PORT".into(), "54321".into()))
        );
    }

    #[test]
    fn redis_gets_its_port_on_the_command_line() {
        let dir = std::env::temp_dir().join(format!("koudmen-box-redis-{}", std::process::id()));
        let img = image(&dir, "redis:7", &["redis-server"]);
        let p = plan(
            "cache",
            &service("docker.io/library/redis:7"),
            &img,
            Path::new("/d"),
            &HOST,
            Some(6380),
        );
        assert_eq!((p.spec.uid, p.spec.gid), (100, 101));
        assert_eq!(
            p.spec.args,
            ["docker-entrypoint.sh", "redis-server", "--port", "6380"]
        );
        assert!(
            p.agent_env
                .contains(&("REDIS_URL".into(), "redis://127.0.0.1:6380".into()))
        );
        assert!(p.agent_env.contains(&("CACHE_PORT".into(), "6380".into())));
    }

    #[test]
    fn users_and_names() {
        let dir = std::env::temp_dir().join(format!("koudmen-box-users-{}", std::process::id()));
        let img = image(&dir, "x", &[]);
        assert_eq!(lookup_user(&img.rootfs, "postgres"), Some((999, 999)));
        assert_eq!(lookup_user(&img.rootfs, "999:5"), Some((999, 5)));
        assert_eq!(lookup_user(&img.rootfs, "1234"), Some((1234, 1234)));
        assert_eq!(lookup_user(&img.rootfs, "inconnu"), None);
        assert_eq!(image_name("ghcr.io/koudmen/dev-php:8.4"), "dev-php");
        assert_eq!(image_name("postgres@sha256:abc"), "postgres");
        assert!(free_port().expect("port") > 0);
    }

    #[test]
    fn subordinate_ranges() {
        let text = "root:100000:65536\njessie:165536:65536\n1001:231072:65536\nvide:300000:0\n";
        assert_eq!(subid_start(text, "jessie", 1000), Some(165_536));
        assert_eq!(subid_start(text, "autre", 1001), Some(231_072), "par uid");
        assert_eq!(subid_start(text, "vide", 5), None, "plage vide");
        assert_eq!(subid_start(text, "inconnu", 9), None);
    }
}
