//! Bac à sable de l'agent (`[sandbox]` de `koudmen.toml`) : l'agent tourne dans un conteneur
//! qui ne voit que son worktree (et le `.git` du dépôt), sa configuration Claude, et ce que
//! `mounts` ajoute. Son terminal est celui de la session : `koudmend box-run` est lancé dans
//! le PTY et le conteneur en hérite.
//!
//! Le binaire `claude` de l'hôte et `koudmend` (pour les hooks) sont montés en lecture seule :
//! l'image doit être à base glibc (Debian, Ubuntu…), ou fournir son propre `claude`.

use std::path::{Path, PathBuf};

use crate::bundle::{Bind, Network, RunSpec};
use crate::config::Sandbox;
use crate::image::Image;
use crate::service::Host;

/// Où l'hôte monte ses binaires dans le bac à sable.
pub const BIN: &str = "/koudmen/bin";
/// Dossier (en lecture seule) où les hooks trouvent le jeton du daemon.
pub const DATA: &str = "/koudmen/data";

/// Ce que l'hôte fournit au bac à sable.
pub struct Context<'a> {
    pub worktree: &'a Path,
    /// `.git` du dépôt principal (le worktree y renvoie).
    pub git_dir: &'a Path,
    pub home: &'a Path,
    /// Binaire de l'agent sur l'hôte, monté dans le conteneur (ex. `claude`).
    pub agent_binary: Option<&'a Path>,
    pub koudmend: &'a Path,
    /// Fichier du jeton du daemon.
    pub token: &'a Path,
    /// Commande de l'agent (nom du programme, puis arguments).
    pub program: &'a str,
    pub args: &'a [String],
    pub env: &'a [(String, String)],
}

/// Monte `source` (s'il existe) au même chemin, en lecture seule ou non.
fn same_path(source: &Path, readonly: bool) -> Option<Bind> {
    source.exists().then(|| Bind {
        source: source.to_path_buf(),
        destination: source.to_string_lossy().into_owned(),
        readonly,
    })
}

/// Lit un montage de `mounts` : `source:destination[:ro]`, `~` pour le dossier personnel.
pub fn parse_mount(spec: &str, home: &Path) -> Option<Bind> {
    let mut parts = spec.split(':');
    let (source, destination) = (parts.next()?, parts.next()?);
    let readonly = parts.next() == Some("ro");
    let source = match source.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(source),
    };
    (source.is_absolute() && destination.starts_with('/')).then(|| Bind {
        source,
        destination: destination.to_owned(),
        readonly,
    })
}

pub fn plan(sandbox: &Sandbox, image: &Image, host: &Host, ctx: &Context) -> RunSpec {
    let program = match ctx.agent_binary {
        Some(_) => format!("{BIN}/{}", ctx.program),
        None => ctx.program.to_owned(),
    };
    let mut args = vec![program];
    args.extend(ctx.args.iter().cloned());

    // L'environnement de l'image, avec nos binaires en tête du PATH.
    let mut env: Vec<String> = image
        .config
        .env
        .iter()
        .filter(|e| !e.starts_with("PATH=") && !e.starts_with("HOME="))
        .cloned()
        .collect();
    let image_path = image
        .config
        .env
        .iter()
        .find_map(|e| e.strip_prefix("PATH="))
        .unwrap_or("/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin");
    env.push(format!("PATH={BIN}:{image_path}"));
    env.push(format!("HOME={}", ctx.home.display()));
    env.push("TERM=xterm-256color".into());
    env.push("COLORTERM=truecolor".into());
    env.push(format!("KOUDMEN_DATA_DIR={DATA}"));
    env.extend(ctx.env.iter().map(|(k, v)| format!("{k}={v}")));

    let mut binds: Vec<Bind> = [
        same_path(ctx.worktree, false),
        same_path(ctx.git_dir, false),
        same_path(&ctx.home.join(".claude"), false),
        same_path(&ctx.home.join(".claude.json"), false),
        same_path(&ctx.home.join(".gitconfig"), true),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(bin) = ctx.agent_binary {
        binds.push(Bind {
            source: bin.to_path_buf(),
            destination: format!("{BIN}/{}", ctx.program),
            readonly: true,
        });
    }
    binds.push(Bind {
        source: ctx.koudmend.to_path_buf(),
        destination: format!("{BIN}/koudmend"),
        readonly: true,
    });
    binds.push(Bind {
        source: ctx.token.to_path_buf(),
        destination: format!("{DATA}/token"),
        readonly: true,
    });
    binds.extend(
        sandbox
            .mounts
            .iter()
            .filter_map(|m| parse_mount(m, ctx.home)),
    );

    RunSpec {
        rootfs: image.rootfs.clone(),
        args,
        env,
        cwd: ctx.worktree.to_string_lossy().into_owned(),
        // L'agent garde l'identité de l'hôte : ce qu'il écrit dans le worktree t'appartient.
        uid: host.uid,
        gid: host.gid,
        host_uid: host.uid,
        host_gid: host.gid,
        subids: host.subids,
        binds,
        hostname: "koudmen".into(),
        network: Network::Host,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::image::ImageConfig;

    #[test]
    fn agent_sees_its_worktree_and_our_binaries() {
        let root = std::env::temp_dir().join(format!("koudmen-sbx-{}", std::process::id()));
        let (home, wt, git) = (root.join("home"), root.join("wt"), root.join("repo/.git"));
        for d in [home.join(".claude"), wt.clone(), git.clone()] {
            std::fs::create_dir_all(d).expect("dossier");
        }
        let image = Image {
            reference: "debian:bookworm".into(),
            rootfs: "/img/rootfs".into(),
            config: ImageConfig {
                env: vec!["PATH=/usr/bin:/bin".into(), "LANG=C.UTF-8".into()],
                ..Default::default()
            },
        };
        let sandbox = Sandbox {
            image: "debian:bookworm".into(),
            mounts: vec![
                "~/.cache/composer:/root/.cache/composer".into(),
                "/opt/x:/opt/x:ro".into(),
            ],
            network: None,
        };
        let host = Host {
            uid: 1000,
            gid: 1000,
            subids: Some((100_000, 100_000)),
        };
        let spec = plan(
            &sandbox,
            &image,
            &host,
            &Context {
                worktree: &wt,
                git_dir: &git,
                home: &home,
                agent_binary: Some(Path::new("/home/j/.local/share/claude/versions/2.1")),
                koudmend: Path::new("/usr/bin/koudmend"),
                token: Path::new("/data/token"),
                program: "claude",
                args: &["--session-id".into(), "x".into()],
                env: &[("DATABASE_URL".into(), "postgresql://…".into())],
            },
        );
        assert_eq!(spec.args, ["/koudmen/bin/claude", "--session-id", "x"]);
        assert_eq!((spec.uid, spec.host_uid), (1000, 1000));
        assert_eq!(spec.cwd, wt.to_string_lossy());
        assert!(
            spec.env
                .contains(&"PATH=/koudmen/bin:/usr/bin:/bin".to_owned())
        );
        assert!(
            spec.env
                .contains(&"KOUDMEN_DATA_DIR=/koudmen/data".to_owned())
        );
        assert!(spec.env.iter().any(|e| e.starts_with("DATABASE_URL=")));
        let dest = |d: &str| spec.binds.iter().find(|b| b.destination == d).cloned();
        assert!(!dest(&wt.to_string_lossy()).expect("worktree").readonly);
        assert!(dest(&git.to_string_lossy()).is_some(), ".git du dépôt");
        assert!(dest("/koudmen/bin/claude").expect("claude").readonly);
        assert!(dest("/koudmen/data/token").expect("jeton").readonly);
        assert_eq!(
            dest("/root/.cache/composer").expect("cache").source,
            home.join(".cache/composer")
        );
        assert!(dest("/opt/x").expect("ro").readonly);
        assert!(
            dest(&home.join(".gitconfig").to_string_lossy()).is_none(),
            "absent : pas monté"
        );
    }

    #[test]
    fn mount_syntax() {
        let home = Path::new("/home/j");
        assert_eq!(parse_mount("relatif:/x", home), None);
        assert_eq!(parse_mount("/a:relatif", home), None);
        assert_eq!(parse_mount("/a", home), None);
    }
}
