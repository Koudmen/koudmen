//! Un agent dans un PTY : diffusion de sa sortie (avec historique) et fin du processus.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::broadcast;

/// Historique rejoué à chaque client qui s'attache.
// ponytail: tampon d'octets borné, perdu au redémarrage du daemon ; la reprise relance l'agent.
const HISTORY_LIMIT: usize = 1 << 20;

/// Verrouille un mutex même si un thread a paniqué en le tenant : l'état reste utilisable.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Ce qu'un client reçoit en s'attachant : l'historique, puis le direct.
pub struct Attachment {
    pub history: Vec<u8>,
    pub live: Option<broadcast::Receiver<Arc<[u8]>>>,
}

struct Output {
    history: Vec<u8>,
    /// Octets reçus depuis le lancement (l'historique n'en garde que la fin).
    total: u64,
    /// `None` une fois le PTY fermé : les abonnés reçoivent alors `Closed`.
    tx: Option<broadcast::Sender<Arc<[u8]>>>,
}

pub struct Pty {
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// Historique et diffuseur sous le même verrou : un client qui s'attache ne perd rien.
    output: Mutex<Output>,
    /// Dernière sortie, en secondes Unix (heuristique d'inactivité).
    last_output: AtomicU64,
    /// Dernière saisie envoyée à l'agent (clavier ou message), en secondes Unix.
    last_input: AtomicU64,
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(1),
        cols: cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// PATH donné aux agents : celui du daemon, complété des emplacements usuels. Lancé depuis
/// le Finder ou un menu, le daemon n'hérite que d'un PATH minimal, sans `~/.local/bin`.
pub fn agent_path() -> OsString {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let extra = [
        home.as_ref().map(|h| h.join(".local/bin")),
        home.as_ref().map(|h| h.join(".claude/local")),
        home.as_ref().map(|h| h.join(".cargo/bin")),
        Some("/opt/homebrew/bin".into()),
        Some("/usr/local/bin".into()),
        Some("/usr/bin".into()),
        Some("/bin".into()),
    ];
    for dir in extra.into_iter().flatten() {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Résout `program` dans `path`, pour une erreur claire avant de créer quoi que ce soit.
pub fn find_in_path(program: &str, path: &OsStr) -> Option<PathBuf> {
    if Path::new(program).components().count() > 1 {
        return Path::new(program).is_file().then(|| program.into());
    }
    std::env::split_paths(path).find_map(|dir| {
        let candidates = [dir.join(program), dir.join(format!("{program}.exe"))];
        candidates.into_iter().find(|c| c.is_file())
    })
}

/// Ce qu'il faut pour lancer un processus dans un PTY.
pub struct Command<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub path: &'a OsStr,
    /// Variables ajoutées (accès aux services de dev…).
    pub env: &'a [(String, String)],
    pub cols: u16,
    pub rows: u16,
}

impl Pty {
    /// Lance le processus ; `on_exit(succès)` est appelé depuis un thread à sa fin.
    pub fn spawn(
        cmd: Command,
        on_exit: impl FnOnce(bool) + Send + 'static,
    ) -> io::Result<Arc<Self>> {
        let pair = native_pty_system()
            .openpty(size(cmd.cols, cmd.rows))
            .map_err(io::Error::other)?;
        let mut builder = CommandBuilder::new(cmd.program);
        builder.args(cmd.args);
        builder.cwd(cmd.cwd);
        builder.env("PATH", cmd.path);
        for (k, v) in cmd.env {
            builder.env(k, v);
        }
        builder.env("TERM", "xterm-256color");
        builder.env("COLORTERM", "truecolor");
        let mut child = pair.slave.spawn_command(builder).map_err(|e| {
            io::Error::other(format!("lancement de `{}` : {e}", cmd.program.display()))
        })?;
        // Sans le côté esclave dans le daemon, la lecture voit EOF quand l'agent se termine.
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let pty = Arc::new(Self {
            writer: Mutex::new(pair.master.take_writer().map_err(io::Error::other)?),
            killer: Mutex::new(child.clone_killer()),
            master: Mutex::new(pair.master),
            output: Mutex::new(Output {
                history: Vec::new(),
                total: 0,
                tx: Some(broadcast::channel(1024).0),
            }),
            last_output: AtomicU64::new(now()),
            last_input: AtomicU64::new(0),
        });
        let p = pty.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    // Linux renvoie EIO quand l'esclave est fermé : même sens qu'EOF.
                    Ok(0) | Err(_) => break,
                    Ok(n) => p.push_output(&buf[..n]),
                }
            }
            lock(&p.output).tx = None;
        });
        std::thread::spawn(move || {
            let success = child.wait().map(|s| s.success()).unwrap_or(false);
            on_exit(success);
        });
        Ok(pty)
    }

    fn push_output(&self, chunk: &[u8]) {
        self.last_output.store(now(), Ordering::Relaxed);
        let mut out = lock(&self.output);
        out.total += chunk.len() as u64;
        out.history.extend_from_slice(chunk);
        if out.history.len() > HISTORY_LIMIT {
            let excess = out.history.len() - HISTORY_LIMIT;
            out.history.drain(..excess);
        }
        if let Some(tx) = &out.tx {
            let _ = tx.send(Arc::from(chunk));
        }
    }

    pub fn attach(&self) -> Attachment {
        let out = lock(&self.output);
        Attachment {
            history: out.history.clone(),
            live: out.tx.as_ref().map(broadcast::Sender::subscribe),
        }
    }

    /// Sortie reçue depuis la position `since` (octets depuis le lancement), et la nouvelle position.
    pub fn output_since(&self, since: u64) -> (Vec<u8>, u64) {
        let out = lock(&self.output);
        let start = out.total - out.history.len() as u64;
        let from = since.clamp(start, out.total);
        (out.history[(from - start) as usize..].to_vec(), out.total)
    }

    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        // ponytail: écriture bloquante sous verrou ; un thread d'écriture si un agent cesse de lire.
        self.last_input.store(now(), Ordering::Relaxed);
        let mut w = lock(&self.writer);
        w.write_all(data)?;
        w.flush()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        lock(&self.master)
            .resize(size(cols, rows))
            .map_err(io::Error::other)
    }

    pub fn kill(&self) {
        if let Err(err) = lock(&self.killer).kill() {
            tracing::warn!("arrêt de l'agent : {err}");
        }
    }

    pub fn last_output(&self) -> u64 {
        self.last_output.load(Ordering::Relaxed)
    }

    pub fn last_input(&self) -> u64 {
        self.last_input.load(Ordering::Relaxed)
    }
}
