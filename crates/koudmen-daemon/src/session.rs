//! Sessions : un worktree, un agent dans un PTY, et la diffusion de sa sortie.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use koudmen_proto::{SessionState, SessionSummary};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::broadcast;

use crate::worktree;

/// Historique rejoué à chaque client qui s'attache.
// ponytail: tampon d'octets borné ; un historique en lignes viendra avec koudmen-store.
const HISTORY_LIMIT: usize = 1 << 20;

/// Commande lancée dans chaque session.
#[derive(Debug, Clone)]
pub struct Agent {
    pub program: String,
    pub args: Vec<String>,
}

impl Default for Agent {
    fn default() -> Self {
        Self {
            program: "claude".into(),
            args: Vec::new(),
        }
    }
}

/// Verrouille un mutex même si un thread a paniqué en le tenant : l'état reste utilisable.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct Session {
    summary: Mutex<SessionSummary>,
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// Historique et diffuseur sous le même verrou : un client qui s'attache ne perd rien.
    output: Mutex<Output>,
}

struct Output {
    history: Vec<u8>,
    /// `None` une fois le PTY fermé : les abonnés reçoivent alors `Closed`.
    tx: Option<broadcast::Sender<Arc<[u8]>>>,
}

/// Ce qu'un client reçoit en s'attachant : l'historique, puis le direct.
pub struct Attachment {
    pub history: Vec<u8>,
    pub live: Option<broadcast::Receiver<Arc<[u8]>>>,
}

impl Session {
    pub fn summary(&self) -> SessionSummary {
        lock(&self.summary).clone()
    }

    pub fn attach(&self) -> Attachment {
        let out = lock(&self.output);
        Attachment {
            history: out.history.clone(),
            live: out.tx.as_ref().map(broadcast::Sender::subscribe),
        }
    }

    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        // ponytail: écriture bloquante sous verrou ; un thread d'écriture si un agent cesse de lire.
        let mut w = lock(&self.writer);
        w.write_all(data)?;
        w.flush()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        lock(&self.master)
            .resize(size(cols, rows))
            .map_err(io::Error::other)
    }

    pub fn stop(&self) {
        let mut s = lock(&self.summary);
        if s.state.is_terminal() {
            return;
        }
        s.state = SessionState::Stopped;
        drop(s);
        if let Err(err) = lock(&self.killer).kill() {
            tracing::warn!("arrêt de l'agent : {err}");
        }
    }

    fn set_state(&self, state: SessionState) {
        let mut s = lock(&self.summary);
        if s.state.can_transition_to(state) {
            s.state = state;
        }
    }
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
fn agent_path() -> std::ffi::OsString {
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
fn find_in_path(program: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    if Path::new(program).components().count() > 1 {
        return Path::new(program).is_file().then(|| program.into());
    }
    std::env::split_paths(path).find_map(|dir| {
        let candidates = [dir.join(program), dir.join(format!("{program}.exe"))];
        candidates.into_iter().find(|c| c.is_file())
    })
}

struct Spawned {
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    reader: Box<dyn Read + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

pub struct Sessions {
    agent: Agent,
    map: Mutex<BTreeMap<String, Arc<Session>>>,
}

impl Sessions {
    pub fn new(agent: Agent) -> Self {
        Self {
            agent,
            map: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn list(&self) -> Vec<SessionSummary> {
        lock(&self.map).values().map(|s| s.summary()).collect()
    }

    pub fn get(&self, id: &str) -> Option<Arc<Session>> {
        lock(&self.map).get(id).cloned()
    }

    pub fn stop_all(&self) {
        for s in lock(&self.map).values() {
            s.stop();
        }
    }

    /// Bloquant (git, création du PTY) : à appeler depuis `spawn_blocking`.
    pub fn create(
        &self,
        repo: &Path,
        base: &str,
        title: &str,
        cols: u16,
        rows: u16,
    ) -> io::Result<SessionSummary> {
        let program = &self.agent.program;
        let path = agent_path();
        let Some(resolved) = find_in_path(program, &path) else {
            return Err(io::Error::other(format!(
                "agent introuvable : `{program}` n'est pas dans le PATH du daemon. \
                 Installe-le (pour Claude Code : https://claude.com/claude-code) \
                 ou lance koudmend avec `-- <commande>`."
            )));
        };
        let wt = worktree::create(repo, base, title)?;
        let spawned = match self.spawn(&resolved, &path, &wt.path, cols, rows) {
            Ok(spawned) => spawned,
            Err(err) => {
                if let Err(e) = worktree::remove(repo, &wt) {
                    tracing::warn!("nettoyage du worktree : {e}");
                }
                return Err(err);
            }
        };
        let session = Arc::new(Session {
            summary: Mutex::new(SessionSummary {
                id: wt.slug.clone(),
                title: title.to_owned(),
                branch: wt.branch.clone(),
                worktree: wt.path.clone(),
                state: SessionState::Running,
                agent: Path::new(&self.agent.program).file_stem().map_or_else(
                    || self.agent.program.clone(),
                    |s| s.to_string_lossy().into(),
                ),
                started_at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
            }),
            writer: Mutex::new(spawned.writer),
            master: Mutex::new(spawned.master),
            killer: Mutex::new(spawned.child.clone_killer()),
            output: Mutex::new(Output {
                history: Vec::new(),
                tx: Some(broadcast::channel(1024).0),
            }),
        });
        start_threads(&session, spawned.reader, spawned.child);
        lock(&self.map).insert(wt.slug.clone(), session.clone());
        tracing::info!(id = %wt.slug, path = %wt.path.display(), "session créée");
        Ok(session.summary())
    }

    fn spawn(
        &self,
        program: &Path,
        path: &std::ffi::OsStr,
        cwd: &Path,
        cols: u16,
        rows: u16,
    ) -> io::Result<Spawned> {
        let pair = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(io::Error::other)?;
        let mut cmd = CommandBuilder::new(program);
        cmd.args(&self.agent.args);
        cmd.env("PATH", path);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let child = pair.slave.spawn_command(cmd).map_err(|e| {
            io::Error::other(format!("lancement de `{}` : {e}", self.agent.program))
        })?;
        // Sans le côté esclave dans le daemon, la lecture voit EOF quand l'agent se termine.
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;
        Ok(Spawned {
            writer,
            master: pair.master,
            reader,
            child,
        })
    }
}

fn start_threads(
    session: &Arc<Session>,
    mut reader: Box<dyn Read + Send>,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
) {
    let s = session.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                // Linux renvoie EIO quand l'esclave est fermé : même sens qu'EOF.
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut out = lock(&s.output);
                    out.history.extend_from_slice(&buf[..n]);
                    if out.history.len() > HISTORY_LIMIT {
                        let excess = out.history.len() - HISTORY_LIMIT;
                        out.history.drain(..excess);
                    }
                    if let Some(tx) = &out.tx {
                        let _ = tx.send(Arc::from(&buf[..n]));
                    }
                }
            }
        }
        lock(&s.output).tx = None;
    });
    let s = session.clone();
    std::thread::spawn(move || {
        let state = match child.wait() {
            Ok(status) if status.success() => SessionState::Done,
            _ => SessionState::Failed,
        };
        s.set_state(state);
        tracing::info!(id = %s.summary().id, ?state, "agent terminé");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_agent_is_a_clear_error_and_leaves_no_worktree() {
        let repo = worktree::temp_repo("missing-agent");
        let sessions = Sessions::new(Agent {
            program: "koudmen-agent-qui-n-existe-pas".into(),
            args: vec![],
        });
        let err = sessions
            .create(&repo, "main", "x", 80, 24)
            .expect_err("agent absent");
        assert!(err.to_string().contains("introuvable"), "{err}");
        assert!(
            !repo
                .parent()
                .expect("parent")
                .join(".koudmen-worktrees/x")
                .exists()
        );
        assert!(sessions.list().is_empty());
    }
}
