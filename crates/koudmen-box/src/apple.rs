//! Conteneurs sur Mac : le moteur d'Apple (<https://github.com/apple/container>), qui donne à
//! chaque conteneur sa petite machine virtuelle Linux. Koudmen se sert de celui du Mac s'il y est ;
//! sinon il télécharge l'installeur d'Apple au premier service et l'extrait dans son dossier de
//! données, sans mot de passe administrateur.
//!
//! Services de dev seulement : le bac à sable de l'agent demande un `claude` et un `koudmend`
//! compilés pour Linux, et la connexion de Claude Code est dans le trousseau du Mac.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;

use crate::config::Service;
use crate::service;

const VERSION: &str = "1.8.0";
/// Empreinte de `container-<VERSION>-installer-signed.pkg` : à changer avec `VERSION`.
const SHA256: &str = "bfa054108ad09e93d338d5a1c3e78eb36b7520893e38650aad47ffefa984fe45";
/// Première version de macOS prise en charge par Apple.
const MACOS_MIN: u32 = 26;

/// Un service prêt à lancer.
pub struct Run {
    pub args: Vec<String>,
    pub agent_env: Vec<(String, String)>,
}

/// Version de macOS (« 27.2.1 »), vide si elle est illisible.
pub fn macos_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        std::process::Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default()
    })
}

fn recent_enough(version: &str) -> bool {
    version
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major >= MACOS_MIN)
}

pub fn supported() -> bool {
    cfg!(target_arch = "aarch64") && recent_enough(macos_version())
}

/// Lance une commande jusqu'au bout ; sa sortie d'erreur devient le message.
async fn output(cmd: &mut Command, what: &str) -> Result<Vec<u8>, String> {
    let out = cmd
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| format!("{what} : {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let text = String::from_utf8_lossy(&out.stderr);
    let tail: Vec<&str> = text.lines().rev().take(3).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    Err(format!("{what} : {}", tail.join(" / ")))
}

/// Le moteur, installé et démarré.
pub struct Engine {
    dir: PathBuf,
    /// Une préparation à la fois : deux sessions peuvent demander leur premier service ensemble.
    preparing: tokio::sync::Mutex<()>,
    cli: std::sync::OnceLock<PathBuf>,
}

impl Engine {
    /// `dir` : `<data_dir>/box/apple`.
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            preparing: tokio::sync::Mutex::new(()),
            cli: std::sync::OnceLock::new(),
        }
    }

    /// Chemin de `container`, installé et démarré si besoin.
    pub async fn ready(&self) -> Result<PathBuf, String> {
        let _guard = self.preparing.lock().await;
        let cli = match self.cli.get() {
            Some(cli) => cli.clone(),
            None => self.find_or_install().await?,
        };
        // Vérifié à chaque fois : le moteur ne redémarre pas seul avec le Mac.
        let running = output(Command::new(&cli).args(["system", "status"]), "état").await;
        if running.is_err() {
            let mut start = Command::new(&cli);
            start.args(["system", "start", "--enable-kernel-install"]);
            // Celui de Koudmen garde images et volumes à part ; un autre garde ses réglages.
            if cli.starts_with(&self.dir) {
                start.arg("--app-root").arg(self.dir.join("donnees"));
                if let Some(root) = cli.parent().and_then(Path::parent) {
                    start.arg("--install-root").arg(root);
                }
            }
            output(&mut start, "démarrage du moteur de conteneurs d'Apple").await?;
        }
        Ok(self.cli.get_or_init(|| cli).clone())
    }

    /// Demande l'arrêt du conteneur, sans l'attendre. Le moteur le tue après 10 s : un SIGTERM au
    /// lanceur laisserait PostgreSQL, et sa machine virtuelle, attendre ses derniers clients.
    pub fn stop(&self, id: &str, image: &str) {
        let Some(cli) = self.cli.get() else { return };
        let child = std::process::Command::new(cli)
            .args(["stop", "--time", "10", "--signal"])
            .args([service::stop_signal(image), id])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match child {
            // Le processus finit seul même si le daemon s'arrête ; le fil évite un zombie.
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(e) => tracing::warn!("arrêt de {id} : {e}"),
        }
    }

    async fn find_or_install(&self) -> Result<PathBuf, String> {
        let own = self.dir.join(VERSION);
        let cli = own.join("bin/container");
        let known = [
            PathBuf::from("/usr/local/bin/container"),
            PathBuf::from("/opt/homebrew/bin/container"),
            cli.clone(),
        ];
        if let Some(found) = known.into_iter().find(|p| p.is_file()) {
            return Ok(found);
        }
        let tmp = self.dir.join("installation");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let result = install(&tmp, &own).await;
        let _ = std::fs::remove_dir_all(&tmp);
        result.map(|()| cli)
    }

    /// Prépare le service : image tirée, volume créé, reste d'une instance précédente retiré.
    pub async fn prepare(
        &self,
        id: &str,
        name: &str,
        svc: &Service,
        port: Option<u16>,
    ) -> Result<(PathBuf, Run), String> {
        let cli = self.ready().await?;
        let what = format!("tirage de {}", svc.image);
        // Sans plateforme, le moteur garde l'image de toutes les architectures (gigaoctets).
        let platform = ["--platform", "linux/arm64"];
        output(
            Command::new(&cli)
                .args(["image", "pull", "--progress", "none"])
                .args(platform)
                .arg(&svc.image),
            &what,
        )
        .await?;
        // Après un plantage du daemon, le conteneur tourne encore : son nom bloquerait celui-ci.
        let _ = output(
            Command::new(&cli).args(["delete", "--force", id]),
            "nettoyage",
        )
        .await;
        if service::data_path(&svc.image).is_some() {
            let exists = output(Command::new(&cli).args(["volume", "inspect", id]), "volume")
                .await
                .is_ok();
            if !exists {
                let what = format!("volume de {name}");
                output(Command::new(&cli).args(["volume", "create", id]), &what).await?;
            }
        }
        Ok((cli, run(id, name, svc, port)))
    }
}

/// Télécharge l'installeur d'Apple dans `tmp`, le vérifie et range le moteur dans `dest`.
async fn install(tmp: &Path, dest: &Path) -> Result<(), String> {
    let pkg = tmp.join("container.pkg");
    let url = format!(
        "https://github.com/apple/container/releases/download/{VERSION}/container-{VERSION}-installer-signed.pkg"
    );
    tracing::info!("téléchargement du moteur de conteneurs d'Apple ({VERSION})");
    output(
        Command::new("/usr/bin/curl")
            .args(["-fsSL", "--proto", "=https", "--max-time", "1800", "-o"])
            .arg(&pkg)
            .arg(&url),
        "téléchargement du moteur de conteneurs d'Apple",
    )
    .await?;
    let sum = output(
        Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .arg(&pkg),
        "empreinte",
    )
    .await?;
    if !String::from_utf8_lossy(&sum).starts_with(SHA256) {
        return Err(
            "moteur de conteneurs d'Apple : empreinte incorrecte, rien n'est installé".into(),
        );
    }
    let expanded = tmp.join("pkg");
    output(
        Command::new("/usr/sbin/pkgutil")
            .arg("--expand-full")
            .arg(&pkg)
            .arg(&expanded),
        "extraction du moteur de conteneurs d'Apple",
    )
    .await?;
    let payload = find_payload(&expanded)
        .ok_or("moteur de conteneurs d'Apple : contenu de l'installeur inattendu")?;
    std::fs::rename(payload, dest).map_err(|e| e.to_string())
}

/// Dossier `Payload` qui contient `bin/container` : à la racine du paquet ou un niveau dessous.
fn find_payload(expanded: &Path) -> Option<PathBuf> {
    let inner = std::fs::read_dir(expanded)
        .ok()?
        .flatten()
        .map(|d| d.path());
    std::iter::once(expanded.to_path_buf())
        .chain(inner)
        .map(|d| d.join("Payload"))
        .find(|p| p.join("bin/container").is_file())
}

/// Arguments de `container run`. Chaque conteneur a son propre réseau : le service garde son port
/// habituel, publié sur `port` de l'hôte. Utilisateur et commande viennent de l'image.
fn run(id: &str, name: &str, svc: &Service, port: Option<u16>) -> Run {
    let mut args: Vec<String> = ["run", "--rm", "--progress", "none", "--name", id]
        .map(str::to_owned)
        .to_vec();
    let mut opt = |flag: &str, value: String| args.extend([flag.to_owned(), value]);
    let env = service::service_env(svc);
    for e in &env {
        opt("--env", e.clone());
    }
    if let (Some(host), Some(inner)) = (port, svc.port) {
        opt("--publish", format!("127.0.0.1:{host}:{inner}"));
    }
    if let Some(path) = service::data_path(&svc.image) {
        opt("--volume", format!("{id}:{path}"));
        // Le volume est un disque ext4, avec son `lost+found` : PostgreSQL veut un dossier vide.
        if path == service::POSTGRES_DATA && !env.iter().any(|e| e.starts_with("PGDATA=")) {
            opt("--env", format!("PGDATA={path}/pgdata"));
        }
    }
    if let Some(user) = &svc.user {
        opt("--user", user.clone());
    }
    let mut command = svc.command.iter().flatten();
    if let Some(program) = command.next() {
        opt("--entrypoint", program.clone());
    }
    args.push(svc.image.clone());
    args.extend(command.cloned());
    Run {
        args,
        agent_env: service::agent_env(name, &svc.image, &env, port),
    }
}

/// Le service répond-il ? Le relais d'Apple accepte la connexion avant que le service écoute,
/// puis la ferme : une connexion qui reste ouverte est la preuve cherchée.
pub fn answers(port: u16) -> bool {
    let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
    match stream.read(&mut [0u8; 1]) {
        Ok(n) => n > 0,
        Err(e) => matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(toml: &str) -> Service {
        crate::config::parse(&format!("[services.s]\n{toml}"))
            .expect("config")
            .services["s"]
            .clone()
    }

    #[test]
    fn old_or_unknown_macos_is_refused() {
        assert!(recent_enough("26.0") && recent_enough("27.2.1"));
        assert!(!recent_enough("15.7.3") && !recent_enough(""));
    }

    #[test]
    fn postgres_keeps_its_port_and_its_data() {
        let svc = service("image = \"postgres:16\"\nport = 5432\nenv = { POSTGRES_DB = \"api\" }");
        let r = run("postgres-s1", "postgres", &svc, Some(50123));
        let line = r.args.join(" ");
        assert!(line.contains("--publish 127.0.0.1:50123:5432"), "{line}");
        assert!(line.contains("--volume postgres-s1:/var/lib/postgresql/data"));
        assert!(line.contains("--env PGDATA=/var/lib/postgresql/data/pgdata"));
        assert!(line.contains("--env POSTGRES_PASSWORD=dev"));
        assert!(line.ends_with(" postgres:16"));
        assert!(r.agent_env.contains(&(
            "DATABASE_URL".into(),
            "postgresql://postgres:dev@127.0.0.1:50123/api".into()
        )));
    }

    #[test]
    fn command_replaces_the_entrypoint() {
        let svc = service("image = \"alpine\"\nuser = \"nobody\"\ncommand = [\"sleep\", \"60\"]");
        let line = run("s-1", "s", &svc, None).args.join(" ");
        assert!(
            line.ends_with("--user nobody --entrypoint sleep alpine 60"),
            "{line}"
        );
    }

    #[test]
    fn a_closed_connection_is_not_an_answer() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
        let port = listener.local_addr().expect("adresse").port();
        // Première connexion fermée aussitôt (relais sans service), la suivante reste ouverte.
        let t = std::thread::spawn(move || {
            drop(listener.accept());
            let kept = listener.accept();
            std::thread::sleep(Duration::from_millis(800));
            drop(kept);
        });
        assert!(!answers(port));
        assert!(answers(port));
        t.join().expect("relais");
    }
}
