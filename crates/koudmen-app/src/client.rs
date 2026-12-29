//! Connexions au daemon : commandes (bloquantes, courtes), flux d'événements, flux terminal.
//!
//! Chaque connexion commence par `Hello` avec le jeton du daemon : lu dans son dossier de
//! données (macOS, Linux), dans WSL2 par `wsl.exe` (Windows), ou par `ssh` sur une machine
//! distante. Une machine distante est jointe par un tunnel `ssh -L` : son daemon n'écoute
//! toujours que sur `127.0.0.1`, et l'accès passe par les clés SSH de l'utilisateur.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Duration;

use koudmen_proto::{Event, PROTOCOL_VERSION, Request, Response, TerminalInput};

const TIMEOUT: Duration = Duration::from_secs(3);

/// Ce que l'interface sait du daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    Connected {
        version: String,
        max_sessions: usize,
        /// Conteneurs disponibles côté daemon (Linux, WSL2).
        containers: bool,
        host: String,
    },
    Unreachable {
        error: String,
    },
}

/// Lit le jeton du daemon. Sous Windows, il vit dans WSL2.
fn fetch_token() -> io::Result<String> {
    if let Some(token) = koudmen_proto::read_token() {
        return Ok(token);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("wsl.exe")
            .args([
                "-e",
                "sh",
                "-c",
                r#"cat "${XDG_DATA_HOME:-$HOME/.local/share}/koudmen/token""#,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if out.status.success() && !token.is_empty() {
            return Ok(token);
        }
    }
    Err(io::Error::other(
        "jeton du daemon introuvable : koudmend a-t-il déjà démarré ?",
    ))
}

fn send_line<T: serde::Serialize>(stream: &mut TcpStream, msg: &T) -> io::Result<()> {
    let mut out = serde_json::to_vec(msg).map_err(io::Error::other)?;
    out.push(b'\n');
    stream.write_all(&out)
}

fn read_line<T: for<'de> serde::Deserialize<'de>>(
    conn: &mut BufReader<TcpStream>,
) -> io::Result<T> {
    let mut line = String::new();
    if conn.read_line(&mut line)? == 0 {
        return Err(io::Error::other("le daemon a fermé la connexion"));
    }
    serde_json::from_str(&line).map_err(io::Error::other)
}

fn call(conn: &mut BufReader<TcpStream>, request: &Request) -> io::Result<Response> {
    send_line(conn.get_mut(), request)?;
    match read_line(conn)? {
        Response::Error { message } => Err(io::Error::other(message)),
        response => Ok(response),
    }
}

/// Commande sans fenêtre de console (Windows).
pub fn quiet(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Options SSH : jamais de question (clés ou agent SSH seulement), coupure détectée vite.
const SSH_OPTS: [&str; 6] = [
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ServerAliveInterval=15",
];

/// `ssh [options] [-p port] hôte` : nos options, puis `extra`, puis la destination, dont le port
/// éventuel (`moi@serveur:2222`) passe par `-p`. `KOUDMEN_SSH_CONFIG` désigne un fichier de
/// configuration SSH à part. Le reste des arguments est la commande distante.
fn ssh_command(dest: &str, extra: &[&str]) -> std::process::Command {
    let mut cmd = quiet("ssh");
    if let Some(config) = std::env::var_os("KOUDMEN_SSH_CONFIG") {
        cmd.arg("-F").arg(config);
    }
    cmd.args(SSH_OPTS).args(extra);
    let (host, port) = crate::hosts::split(dest);
    if let Some(port) = port {
        cmd.arg("-p").arg(port);
    }
    cmd.arg(host);
    cmd
}

/// Explique l'échec d'une connexion SSH à partir de la dernière ligne d'erreur de `ssh`. Un refus
/// d'authentification est de genre `PermissionDenied` : le réessayer en boucle ferait bannir
/// l'utilisateur par le serveur (pénalités de sshd, fail2ban).
fn ssh_failure(dest: &str, why: &str) -> io::Error {
    let (kind, hint) = if why.contains("Permission denied") {
        (
            io::ErrorKind::PermissionDenied,
            " : clé SSH refusée (ajoute ta clé publique au serveur, ou charge-la dans ton agent SSH)",
        )
    } else if why.contains("Host key verification failed") {
        (
            io::ErrorKind::PermissionDenied,
            " : clé d'hôte inconnue (connecte-toi une première fois à la main : ssh <machine>)",
        )
    } else {
        (io::ErrorKind::Other, "")
    };
    let why = if why.is_empty() {
        "ssh s'est arrêté"
    } else {
        why
    };
    io::Error::new(
        kind,
        format!("connexion SSH à {dest} impossible{hint} — {why}"),
    )
}

/// Machine distante : destination SSH et tunnel vers son daemon.
struct Ssh {
    dest: String,
    tunnel: Mutex<Option<std::process::Child>>,
    /// Client fermé (changement de machine) : plus de tunnel relancé.
    closed: std::sync::atomic::AtomicBool,
}

pub struct Client {
    addr: String,
    token: Mutex<Option<String>>,
    ssh: Option<Ssh>,
}

impl Client {
    pub fn new(addr: String) -> Self {
        Self {
            addr,
            token: Mutex::new(None),
            ssh: None,
        }
    }

    /// Daemon d'une machine distante (`moi@serveur`), joint par un tunnel SSH vers un port local
    /// libre.
    pub fn ssh(dest: String) -> io::Result<Self> {
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        Ok(Self {
            addr: format!("127.0.0.1:{port}"),
            token: Mutex::new(None),
            ssh: Some(Ssh {
                dest,
                tunnel: Mutex::new(None),
                closed: Default::default(),
            }),
        })
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    /// Destination SSH de la machine distante ; `None` : cette machine.
    pub fn remote(&self) -> Option<&str> {
        self.ssh.as_ref().map(|s| s.dest.as_str())
    }

    fn token(&self) -> io::Result<String> {
        let mut cached = self.token.lock().map_err(|_| io::Error::other("verrou"))?;
        if let Some(t) = cached.as_ref() {
            return Ok(t.clone());
        }
        let t = match &self.ssh {
            Some(ssh) => {
                let out = ssh_command(&ssh.dest, &[])
                    .arg(r#"cat "${XDG_DATA_HOME:-$HOME/.local/share}/koudmen/token""#)
                    .output()?;
                let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !out.status.success() || token.is_empty() {
                    let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                    return Err(io::Error::other(format!(
                        "jeton de {} illisible ({why}) : koudmend y a-t-il démarré ?",
                        ssh.dest
                    )));
                }
                token
            }
            None => fetch_token()?,
        };
        *cached = Some(t.clone());
        Ok(t)
    }

    /// Tunnel SSH vers le daemon distant, relancé s'il est tombé.
    fn ensure_tunnel(&self) -> io::Result<()> {
        let Some(ssh) = &self.ssh else {
            return Ok(());
        };
        let mut tunnel = ssh.tunnel.lock().map_err(|_| io::Error::other("verrou"))?;
        if let Some(child) = tunnel.as_mut()
            && child.try_wait()?.is_none()
        {
            return Ok(());
        }
        if ssh.closed.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(io::Error::other("machine quittée"));
        }
        let port = self.addr.rsplit(':').next().unwrap_or_default();
        let forward = format!("{port}:{}", koudmen_proto::DEFAULT_ADDR);
        // Pas de `-N` : la commande distante lit l'entrée standard, un tube que seul ce processus
        // tient ouvert. Si l'interface se ferme ou plante, le tube se ferme, `cat` se termine et
        // ssh avec lui : aucun tunnel orphelin, sous Windows comme ailleurs.
        let mut child = ssh_command(
            &ssh.dest,
            &["-T", "-o", "ExitOnForwardFailure=yes", "-L", &forward],
        )
        .arg("cat > /dev/null")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| io::Error::other(format!("ssh introuvable : {e}")))?;
        // La sortie d'erreur de ssh est lue jusqu'au bout (un tube plein bloquerait le tunnel) ;
        // sa dernière ligne explique un échec.
        let last_error = std::sync::Arc::new(Mutex::new(String::new()));
        let reader = child.stderr.take().map(|err| {
            let last = last_error.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let line = line.trim();
                    if !line.is_empty()
                        && let Ok(mut l) = last.lock()
                    {
                        *l = line.to_owned();
                    }
                }
            })
        });
        *tunnel = Some(child);
        // Le tunnel écoute quand la connexion SSH est établie.
        let deadline = std::time::Instant::now() + Duration::from_secs(12);
        while TcpStream::connect(&self.addr).is_err() {
            if let Some(child) = tunnel.as_mut()
                && child.try_wait()?.is_some()
            {
                *tunnel = None;
                if let Some(reader) = reader {
                    let _ = reader.join();
                }
                let why = last_error.lock().map(|l| l.clone()).unwrap_or_default();
                return Err(ssh_failure(&ssh.dest, &why));
            }
            if std::time::Instant::now() > deadline {
                return Err(io::Error::other(format!(
                    "tunnel vers {} trop lent",
                    ssh.dest
                )));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Ouvre une connexion saluée ; renvoie aussi la version et la limite du daemon.
    fn hello(&self) -> io::Result<(BufReader<TcpStream>, ConnState)> {
        self.ensure_tunnel()?;
        let sock = self
            .addr
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::other(format!("adresse invalide : {}", self.addr)))?;
        let stream = TcpStream::connect_timeout(&sock, TIMEOUT)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        let mut conn = BufReader::new(stream);
        let hello = Request::Hello {
            protocol: PROTOCOL_VERSION,
            token: self.token()?,
        };
        match call(&mut conn, &hello) {
            Ok(Response::Welcome {
                daemon_version,
                max_sessions,
                containers,
                host,
                ..
            }) => Ok((
                conn,
                ConnState::Connected {
                    version: daemon_version,
                    max_sessions,
                    containers,
                    host,
                },
            )),
            Ok(other) => Err(io::Error::other(format!("réponse inattendue : {other:?}"))),
            Err(e) => {
                // Jeton périmé (daemon réinstallé…) : on le relira à la prochaine tentative.
                if let Ok(mut t) = self.token.lock() {
                    *t = None;
                }
                Err(e)
            }
        }
    }

    /// Requête simple sur une connexion neuve.
    pub fn request(&self, request: &Request) -> io::Result<Response> {
        let (mut conn, _) = self.hello()?;
        // Création et reprise lancent git et l'agent : on laisse plus de temps.
        conn.get_ref()
            .set_read_timeout(Some(Duration::from_secs(60)))?;
        call(&mut conn, request)
    }

    /// S'abonne : renvoie l'état de la connexion et la connexion qui livrera les [`Event`].
    pub fn subscribe(&self) -> io::Result<(ConnState, Events)> {
        let (mut conn, state) = self.hello()?;
        match call(&mut conn, &Request::Subscribe)? {
            Response::Subscribed => {}
            other => return Err(io::Error::other(format!("réponse inattendue : {other:?}"))),
        }
        conn.get_ref().set_read_timeout(None)?;
        Ok((state, Events(conn)))
    }

    pub fn attach(&self, id: &str) -> io::Result<TerminalStream> {
        let (mut conn, _) = self.hello()?;
        match call(&mut conn, &Request::AttachTerminal { id: id.to_owned() })? {
            Response::Attached { .. } => {}
            other => return Err(io::Error::other(format!("réponse inattendue : {other:?}"))),
        }
        conn.get_ref().set_read_timeout(None)?;
        let writer = TerminalWriter(conn.get_ref().try_clone()?);
        // Le BufReader peut déjà contenir les premiers octets du PTY : on le garde comme lecteur.
        Ok(TerminalStream {
            reader: Box::new(conn),
            writer,
        })
    }
}

impl Client {
    /// Ferme le tunnel d'une machine distante et n'en rouvre plus : les flux en cours (événements,
    /// terminaux) s'arrêtent, même si un fil tient encore ce client.
    pub fn close(&self) {
        if let Some(ssh) = &self.ssh {
            ssh.closed.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Ok(mut tunnel) = ssh.tunnel.lock()
                && let Some(mut child) = tunnel.take()
            {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.close();
    }
}

/// Flux d'événements d'un abonnement.
pub struct Events(BufReader<TcpStream>);

impl Iterator for Events {
    type Item = io::Result<Event>;
    fn next(&mut self) -> Option<Self::Item> {
        Some(read_line(&mut self.0))
    }
}

/// Compare le protocole attendu par le daemon au nôtre, d'après son refus du salut (message de
/// `koudmend`, inchangé depuis la 1.0) : `Less`, le daemon est plus ancien que l'interface.
pub fn protocol_gap(error: &str) -> Option<std::cmp::Ordering> {
    let expected = error
        .strip_prefix("protocole ")?
        .split_once("(attendu ")?
        .1
        .split_once(')')?
        .0;
    let gap = expected.parse::<u32>().ok()?.cmp(&PROTOCOL_VERSION);
    gap.is_ne().then_some(gap)
}

/// Met à jour puis redémarre `koudmend`, là où il tourne (PATH d'un shell de connexion, sinon
/// l'emplacement de l'installation).
const UPGRADE: &str =
    r#"k=$(command -v koudmend || echo "$HOME/.local/bin/koudmend"); "$k" update; "$k" restart"#;

impl Client {
    /// Remplace un daemon d'une version antérieure par celui de la dernière release.
    pub fn upgrade_daemon(&self) -> io::Result<()> {
        let mut cmd = match &self.ssh {
            Some(ssh) => {
                let mut cmd = ssh_command(&ssh.dest, &[]);
                cmd.arg(UPGRADE);
                cmd
            }
            None if cfg!(windows) => {
                let mut cmd = quiet("wsl.exe");
                cmd.args(["-e", "sh", "-lc", UPGRADE]);
                cmd
            }
            None => {
                // Le daemon livré avec l'application est déjà à sa version.
                let bundled = bundled_daemon()
                    .ok_or_else(|| io::Error::other("koudmend introuvable à côté de Koudmen"))?;
                let mut cmd = std::process::Command::new(bundled);
                cmd.args(["restart", "--addr", &self.addr]);
                cmd
            }
        };
        let out = cmd.stdin(std::process::Stdio::null()).output()?;
        if out.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        // La première ligne dit pourquoi ; `koudmend` affiche ensuite son mode d'emploi.
        let why = err.lines().find(|l| !l.trim().is_empty());
        Err(io::Error::other(
            why.unwrap_or("koudmend n'a pas redémarré").to_owned(),
        ))
    }
}

/// Le `koudmend` livré à côté de l'interface (macOS, Linux).
fn bundled_daemon() -> Option<std::path::PathBuf> {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("koudmend"))
        .filter(|d| d.is_file())
}

/// Démarre koudmend par son service (launchd ou systemd) ; échoue s'il n'est pas installé. Un
/// service déjà lancé, ou qui redémarre, n'est ni touché ni doublé.
const SERVICE: &str = concat!(
    r#"if [ "$(uname)" = Darwin ]; then "#,
    r#"exec launchctl kickstart "gui/$(id -u)/io.github.koudmen.koudmend"; fi; "#,
    r#"[ -e "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/default.target.wants/koudmend.service" ] "#,
    r#"&& exec systemctl --user start koudmend.service"#,
);

fn start_service(mut sh: std::process::Command) -> bool {
    sh.args(["-c", SERVICE])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Lance le daemon de cette machine (macOS, Linux) : par son service s'il en a un, sinon le
/// `koudmend` livré à côté de l'interface. Sous Windows, il tourne dans WSL2 : voir
/// [`crate::wsl`]. Le daemon survit à la fermeture de l'interface.
pub fn spawn_bundled_daemon(addr: &str) -> bool {
    if cfg!(windows) {
        return false;
    }
    // Lancé à côté, il prendrait le port du service pendant un `koudmend restart`.
    if addr == koudmen_proto::DEFAULT_ADDR && start_service(std::process::Command::new("sh")) {
        return true;
    }
    let Some(daemon) = bundled_daemon() else {
        return false;
    };
    std::process::Command::new(daemon)
        .args(["--addr", addr])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

/// Flux terminal d'une session : on lit les octets bruts, on écrit des [`TerminalInput`].
pub struct TerminalStream {
    pub reader: Box<dyn Read + Send>,
    pub writer: TerminalWriter,
}

pub struct TerminalWriter(TcpStream);

impl TerminalWriter {
    #[cfg(all(test, target_os = "macos"))]
    pub fn for_test(stream: TcpStream) -> Self {
        Self(stream)
    }

    pub fn input(&mut self, data: &[u8]) -> io::Result<()> {
        send_line(
            &mut self.0,
            &TerminalInput::Input {
                data: data.to_vec(),
            },
        )
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        send_line(&mut self.0, &TerminalInput::Resize { cols, rows })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn client(addr: String) -> Client {
        let c = Client::new(addr);
        *c.token.lock().expect("verrou") = Some("jeton".into());
        c
    }

    #[test]
    fn daemon_of_another_version_recognized() {
        use std::cmp::Ordering;
        let refused = |n: u32| {
            format!(
                "protocole {PROTOCOL_VERSION} non pris en charge (attendu {n}) : mets à jour \
                 Koudmen et koudmend"
            )
        };
        assert_eq!(protocol_gap(&refused(8)), Some(Ordering::Less));
        assert_eq!(
            protocol_gap(&refused(PROTOCOL_VERSION + 1)),
            Some(Ordering::Greater)
        );
        assert_eq!(protocol_gap("connexion refusée"), None);
    }

    #[cfg(unix)]
    #[test]
    fn daemon_started_by_its_service() {
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::temp_dir().join(format!("koudmen-service-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let wants = home.join(".config/systemd/user/default.target.wants");
        std::fs::create_dir_all(&wants).expect("dossier");
        let program = |name: &str, body: &str| {
            let path = home.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("programme");
            std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).expect("droits");
        };
        let start = || {
            let mut sh = std::process::Command::new("/bin/sh");
            sh.env_clear().env("HOME", &home).env("PATH", &home);
            start_service(sh)
        };
        let calls = || std::fs::read_to_string(home.join("appels")).unwrap_or_default();
        program("id", "echo 501");
        program("systemctl", r#"echo "$@" >> "$HOME/appels""#);
        program("uname", "echo Linux");
        assert!(!start(), "pas de service");
        std::fs::write(wants.join("koudmend.service"), "").expect("service");
        assert!(start());
        assert_eq!(calls(), "--user start koudmend.service\n");

        program("uname", "echo Darwin");
        program("launchctl", "exit 113");
        assert!(!start(), "pas de service");
        program("launchctl", r#"echo "$@" > "$HOME/appels""#);
        assert!(start());
        assert_eq!(calls(), "kickstart gui/501/io.github.koudmen.koudmend\n");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Daemon distant par SSH : `KOUDMEN_TEST_SSH=<destination> cargo test -p koudmen-app ssh --
    /// --ignored` (clé SSH acceptée, koudmend lancé là-bas).
    #[test]
    #[ignore = "machine distante"]
    fn remote_daemon_over_ssh() {
        let dest = std::env::var("KOUDMEN_TEST_SSH").expect("KOUDMEN_TEST_SSH");
        let c = Client::ssh(dest.clone()).expect("client");
        assert_eq!(c.remote(), Some(dest.as_str()));
        let (state, _events) = c.subscribe().expect("abonnement");
        assert!(matches!(state, ConnState::Connected { .. }), "{state:?}");
        assert!(matches!(
            c.request(&Request::ListProjects),
            Ok(Response::Projects { .. })
        ));
        let addr = c.addr().to_owned();
        drop(c);
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            TcpStream::connect(&addr).is_err(),
            "tunnel fermé avec le client"
        );
        // Interface fermée ou plantée : le tube d'entrée de ssh se ferme, le tunnel s'arrête seul.
        let c = Client::ssh(dest.clone()).expect("client");
        assert!(c.request(&Request::ListProjects).is_ok());
        let ssh = c.ssh.as_ref().expect("ssh");
        let mut child = ssh.tunnel.lock().expect("verrou").take().expect("tunnel");
        drop(child.stdin.take());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while child.try_wait().expect("état").is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "ssh survit à l'interface"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        // Changement de machine : client fermé, plus de tunnel rouvert.
        let c = Client::ssh(dest.clone()).expect("client");
        assert!(c.request(&Request::ListProjects).is_ok());
        c.close();
        assert!(c.request(&Request::ListProjects).is_err());
        let bad = Client::ssh("koudmen-hote-inexistant.invalid".into()).expect("client");
        let err = bad
            .request(&Request::ListProjects)
            .expect_err("hôte inexistant");
        assert!(err.to_string().contains("koudmen-hote-inexistant"), "{err}");
    }

    #[test]
    fn ssh_failures_are_explained() {
        let refused = ssh_failure("moi@serveur", "moi@serveur: Permission denied (publickey).");
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        let refused = refused.to_string();
        assert!(refused.contains("clé SSH refusée") && refused.contains("Permission denied"));
        let host_key = ssh_failure("serveur", "Host key verification failed.");
        assert_eq!(host_key.kind(), io::ErrorKind::PermissionDenied);
        assert!(host_key.to_string().contains("clé d'hôte inconnue"));
        assert!(
            ssh_failure("serveur", "")
                .to_string()
                .ends_with("ssh s'est arrêté")
        );
        let timeout = ssh_failure(
            "serveur",
            "ssh: connect to host 10.0.0.1 port 22: Connection timed out",
        );
        assert_eq!(timeout.kind(), io::ErrorKind::Other, "réessayé plus tard");
        assert!(timeout.to_string().ends_with("Connection timed out"));
    }

    #[test]
    fn unreachable_daemon_is_an_error() {
        // Un port qu'on vient de libérer : personne n'écoute.
        let addr = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("port")
            .to_string();
        assert!(client(addr).subscribe().is_err());
    }

    #[test]
    fn subscription_delivers_events_and_refused_token_is_forgotten() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        std::thread::spawn(move || {
            // 1re connexion : jeton refusé. 2e : abonnement accepté.
            for accept in [false, true] {
                let (stream, _) = listener.accept().expect("accept");
                let mut conn = BufReader::new(stream);
                let hello: Request = read_line(&mut conn).expect("hello");
                assert!(matches!(
                    hello,
                    Request::Hello {
                        protocol: PROTOCOL_VERSION,
                        ..
                    }
                ));
                if !accept {
                    let _ = send_line(
                        conn.get_mut(),
                        &Response::Error {
                            message: "jeton refusé".into(),
                        },
                    );
                    continue;
                }
                let welcome = Response::Welcome {
                    protocol: PROTOCOL_VERSION,
                    daemon_version: "9.9".into(),
                    max_sessions: 4,
                    containers: false,
                    host: String::new(),
                };
                send_line(conn.get_mut(), &welcome).expect("welcome");
                let _: Request = read_line(&mut conn).expect("subscribe");
                send_line(conn.get_mut(), &Response::Subscribed).expect("subscribed");
                let snapshot = Event::Snapshot {
                    projects: vec![],
                    sessions: vec![],
                    goals: vec![],
                    plans: vec![],
                };
                send_line(conn.get_mut(), &snapshot).expect("snapshot");
            }
        });
        let c = client(addr);
        let err = c.subscribe().err().expect("jeton refusé");
        assert!(err.to_string().contains("jeton"));
        assert!(c.token.lock().expect("verrou").is_none(), "jeton oublié");
        *c.token.lock().expect("verrou") = Some("jeton".into());
        let (state, mut events) = c.subscribe().expect("abonnement");
        assert_eq!(
            state,
            ConnState::Connected {
                version: "9.9".into(),
                max_sessions: 4,
                containers: false,
                host: String::new(),
            }
        );
        assert!(matches!(events.next(), Some(Ok(Event::Snapshot { .. }))));
        assert!(matches!(events.next(), Some(Err(_))), "fin du flux");
    }
}
