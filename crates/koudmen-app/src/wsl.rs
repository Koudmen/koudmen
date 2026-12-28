//! Daemon local sous Windows : il vit dans WSL2, que rien d'autre ne démarre. L'interface y lance
//! `koudmend` quand il ne répond pas, et garde WSL allumé tant qu'elle est ouverte : un service
//! systemd ne suffit pas à l'empêcher de s'éteindre.

use std::io::{self, BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

/// Lance `koudmend` s'il ne tourne pas : par son service s'il est installé, sinon directement.
/// `$1` : adresse d'écoute. Un daemon déjà lancé, même injoignable, n'est jamais touché ni doublé.
/// Sur une seule ligne : le script passe par la ligne de commande de `wsl.exe`.
const START: &str = concat!(
    r#"k=$(command -v koudmend || echo "$HOME/.local/bin/koudmend"); "#,
    r#"u="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/default.target.wants/koudmend.service"; "#,
    r#"d="${XDG_DATA_HOME:-$HOME/.local/share}/koudmen"; "#,
    // Le daemon n'a pas d'argument, ou que des options ; hooks et conteneurs ne comptent pas.
    r#"if pgrep -u "$(id -u)" -f '(^|/)koudmend( --|$)' > /dev/null; then :; "#,
    r#"elif [ ! -x "$k" ]; then "#,
    r#"echo "koudmend introuvable dans la distribution WSL par défaut (${WSL_DISTRO_NAME:-?})" >&2; exit 1; "#,
    r#"elif [ "$1" = "$2" ] && [ -e "$u" ]; then "#,
    // WSL vient peut-être de démarrer : le systemd de l'utilisateur n'est pas prêt tout de suite.
    r#"n=0; until systemctl --user start koudmend.service 2> /dev/null; do n=$((n+1)); "#,
    r#"if [ "$n" -ge 10 ]; then "#,
    r#"echo "le service koudmend ne démarre pas : voir journalctl --user -u koudmend" >&2; exit 1; fi; "#,
    r#"sleep 1; done; "#,
    r#"else mkdir -p "$d"; "#,
    r#"NO_COLOR=1 setsid "$k" --addr "$1" < /dev/null > "$d/koudmend.log" 2>&1 & p=$!; sleep 2; "#,
    r#"if ! kill -0 "$p" 2> /dev/null; then tail -n 1 "$d/koudmend.log" >&2; exit 1; fi; fi; "#,
);

/// Garde WSL allumé : lit l'entrée standard, un tube que seule l'interface tient ouvert.
const HOLD: &str = "exec cat > /dev/null";

/// Échecs de connexion (un par seconde environ) avant de lancer le daemon quand on y était
/// connecté : le temps d'un `koudmend restart`.
const GRACE: u32 = 5;
/// Échecs entre deux nouveaux essais.
const AGAIN: u32 = 30;

/// Faut-il lancer le daemon au `failures`-ième échec de suite ?
fn start_due(failures: u32, was_connected: bool) -> bool {
    let first = if was_connected { GRACE } else { 1 };
    failures >= first && (failures - first).is_multiple_of(AGAIN)
}

/// L'adresse désigne-t-elle cette machine ? Sinon, le daemon n'est pas à lancer ici.
fn is_local(addr: &str) -> bool {
    addr.starts_with("127.") || addr.starts_with("localhost:")
}

/// Processus `wsl.exe` tenu par l'interface.
pub struct Wsl {
    addr: String,
    child: Option<Child>,
    /// Dernière ligne écrite par `wsl.exe` ou par le script.
    last_line: Arc<Mutex<String>>,
    failures: u32,
    was_connected: bool,
}

impl Wsl {
    /// `None` hors de Windows, ou si l'adresse est celle d'une autre machine.
    pub fn new(addr: &str) -> Option<Self> {
        (cfg!(windows) && is_local(addr)).then(|| Self {
            addr: addr.to_owned(),
            child: None,
            last_line: Default::default(),
            failures: 0,
            was_connected: false,
        })
    }

    /// Daemon joint : il ne reste qu'à garder WSL allumé.
    pub fn connected(&mut self) {
        self.failures = 0;
        self.was_connected = true;
        if !self.running() {
            // Sans ce processus, l'interface marche quand même : l'échec n'est pas signalé.
            let _ = self.spawn(HOLD);
        }
    }

    /// Daemon injoignable : le lance s'il le faut. Renvoie ce qu'il y a à dire de plus utile que
    /// l'échec de la connexion.
    pub fn unreachable(&mut self) -> Option<String> {
        self.failures += 1;
        if start_due(self.failures, self.was_connected) {
            if let Err(e) = self.spawn(&format!("{START}{HOLD}")) {
                return Some(format!("wsl.exe ne se lance pas : {e}"));
            }
            return Some("démarrage de koudmend dans WSL2…".to_owned());
        }
        if self.running() {
            return None;
        }
        self.child.as_ref()?;
        let line = self.last_line.lock().ok()?.clone();
        (!line.is_empty()).then_some(line)
    }

    fn running(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    fn spawn(&mut self, script: &str) -> io::Result<()> {
        let mut cmd = crate::client::quiet("wsl.exe");
        // Sans quoi les erreurs de `wsl.exe` lui-même sortent en UTF-16.
        cmd.env("WSL_UTF8", "1").arg("-e");
        let (child, last_line) = run(cmd, script, &self.addr)?;
        self.close();
        self.child = Some(child);
        self.last_line = last_line;
        Ok(())
    }

    /// Ferme l'entrée du processus tenu : il se termine seul, sans toucher au daemon.
    fn close(&mut self) {
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            std::thread::spawn(move || child.wait());
        }
    }
}

impl Drop for Wsl {
    fn drop(&mut self) {
        self.close();
    }
}

/// Complète `cmd` par `sh -lc <script>` ; renvoie aussi la dernière ligne qu'il écrit.
fn run(mut cmd: Command, script: &str, addr: &str) -> io::Result<(Child, Arc<Mutex<String>>)> {
    let mut child = cmd
        .args(["sh", "-lc", script, "sh", addr, koudmen_proto::DEFAULT_ADDR])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let last_line = Arc::new(Mutex::new(String::new()));
    // `wsl.exe` écrit ses erreurs sur l'une ou l'autre sortie.
    let outputs: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|o| Box::new(o) as _),
        child.stderr.take().map(|o| Box::new(o) as _),
    ];
    for output in outputs.into_iter().flatten() {
        let last = last_line.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let line = line.trim();
                if !line.is_empty()
                    && let Ok(mut l) = last.lock()
                {
                    *l = line.to_owned();
                }
            }
        });
    }
    Ok((child, last_line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_started_at_once_then_after_a_grace() {
        let due = |connected| (1..=70).filter(|n| start_due(*n, connected)).collect();
        let first: Vec<u32> = due(false);
        assert_eq!(first, [1, 31, 61]);
        let after: Vec<u32> = due(true);
        assert_eq!(after, [5, 35, 65], "laisse finir un koudmend restart");
    }

    #[test]
    fn only_a_local_daemon_is_started() {
        assert!(is_local(koudmen_proto::DEFAULT_ADDR) && is_local("localhost:5000"));
        assert!(!is_local("192.168.1.20:47321"));
        assert!(!START.contains('\n'), "une seule ligne pour wsl.exe");
    }

    /// Le script, avec le `sh` de Linux et de faux `koudmend` et `systemctl`.
    #[cfg(target_os = "linux")]
    mod script {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::path::{Path, PathBuf};
        use std::time::{Duration, Instant};

        /// Les scripts cherchent un `koudmend` parmi tous les processus : un test à la fois.
        static ONE: Mutex<()> = Mutex::new(());

        struct Home(PathBuf);

        impl Home {
            fn new(name: &str) -> Self {
                let dir =
                    std::env::temp_dir().join(format!("koudmen-wsl-{name}-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(dir.join(".local/bin")).expect("dossier");
                Self(dir)
            }

            fn program(&self, name: &str, body: &str) {
                let path = self.0.join(".local/bin").join(name);
                std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("programme");
                std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).expect("droits");
            }

            fn start(&self, addr: &str) -> (Child, Arc<Mutex<String>>) {
                let mut cmd = Command::new("env");
                let path = format!("{}/.local/bin:/usr/bin:/bin", self.0.display());
                cmd.env_clear().env("HOME", &self.0).env("PATH", &path);
                // Un profil système peut refaire le PATH : le profil du dossier le remet.
                std::fs::write(self.0.join(".profile"), format!("PATH='{path}'\n"))
                    .expect("profil");
                run(cmd, &format!("{START}{HOLD}"), addr).expect("sh")
            }

            fn read(&self, name: &str) -> String {
                std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
            }
        }

        impl Drop for Home {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn until(what: &str, mut ok: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !ok() {
                assert!(Instant::now() < deadline, "{what}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        fn alive(pid: &str) -> bool {
            Path::new("/proc").join(pid.trim()).exists()
        }

        #[test]
        fn starts_once_and_survives_the_interface() {
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let home = Home::new("lance");
            home.program(
                "koudmend",
                r#"echo "$@" >> "$HOME/args"; echo $$ > "$HOME/pid"; while :; do sleep 0.2; done"#,
            );
            let (mut child, _) = home.start("127.0.0.1:5000");
            until("lancé", || !home.read("pid").is_empty());
            assert_eq!(home.read("args"), "--addr 127.0.0.1:5000\n");
            // Un second lancement laisse celui qui tourne tranquille.
            let (mut second, _) = home.start("127.0.0.1:5000");
            std::thread::sleep(Duration::from_millis(500));
            assert!(second.try_wait().expect("état").is_none(), "WSL gardé");
            assert_eq!(home.read("args").lines().count(), 1, "pas de doublon");
            // Interface fermée : les processus tenus s'arrêtent, le daemon reste.
            for c in [&mut child, &mut second] {
                drop(c.stdin.take());
                until("fin du processus tenu", || {
                    c.try_wait().expect("état").is_some()
                });
            }
            let pid = home.read("pid");
            assert!(alive(&pid));
            let _ = Command::new("kill").arg(pid.trim()).status();
            until("arrêt du faux daemon", || !alive(&pid));
        }

        #[test]
        fn uses_the_service_when_installed() {
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let home = Home::new("service");
            home.program("koudmend", r#"echo direct > "$HOME/args""#);
            home.program("systemctl", r#"echo "$@" > "$HOME/systemctl""#);
            let wants = home.0.join(".config/systemd/user/default.target.wants");
            std::fs::create_dir_all(&wants).expect("dossier");
            std::fs::write(wants.join("koudmend.service"), "").expect("service");
            let (mut child, _) = home.start(koudmen_proto::DEFAULT_ADDR);
            until("service", || !home.read("systemctl").is_empty());
            assert_eq!(home.read("systemctl"), "--user start koudmend.service\n");
            assert!(home.read("args").is_empty());
            drop(child.stdin.take());
            let _ = child.wait();
        }

        #[test]
        fn failures_are_explained() {
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let home = Home::new("echec");
            let (mut child, line) = home.start("127.0.0.1:5000");
            assert!(!child.wait().expect("fin").success());
            until("koudmend absent", || {
                line.lock().is_ok_and(|l| l.contains("introuvable"))
            });
            home.program("koudmend", "echo base illisible >&2; exit 1");
            let (mut child, line) = home.start("127.0.0.1:5000");
            assert!(!child.wait().expect("fin").success());
            until("dernière ligne du daemon", || {
                line.lock().is_ok_and(|l| *l == "base illisible")
            });
        }
    }
}
