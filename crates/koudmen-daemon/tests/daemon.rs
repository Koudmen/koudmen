//! Intégration : koudmend sur un port libre et un dossier de données jetable, faux agent bash.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use koudmen_proto::{
    Event, PROTOCOL_VERSION, Request, Response, SessionState, SessionSummary, TerminalInput,
};

struct Daemon {
    child: Child,
    addr: String,
    data: PathBuf,
}

impl Daemon {
    fn start(name: &str, agent: &[&str]) -> Self {
        let data = std::env::temp_dir().join(format!("koudmen-it-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        Self::start_in(data, agent)
    }

    fn start_in(data: PathBuf, agent: &[&str]) -> Self {
        let addr = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("port")
            .to_string();
        let child = Command::new(env!("CARGO_BIN_EXE_koudmend"))
            .args(["--addr", &addr, "--"])
            .args(agent)
            .env("KOUDMEN_DATA_DIR", &data)
            .stderr(log_file(&data))
            .spawn()
            .expect("lancement de koudmend");
        let d = Self { child, addr, data };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !d.data.join("token").exists() || TcpStream::connect(&d.addr).is_err() {
            assert!(Instant::now() < deadline, "koudmend n'a pas démarré");
            std::thread::sleep(Duration::from_millis(50));
        }
        d
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.data.join("token")).expect("jeton")
    }

    /// Connexion saluée avec le bon jeton.
    fn connect(&self) -> BufReader<TcpStream> {
        let s = TcpStream::connect(&self.addr).expect("connexion");
        s.set_read_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        let mut c = BufReader::new(s);
        let hello = Request::Hello {
            protocol: PROTOCOL_VERSION,
            token: self.token(),
        };
        assert!(matches!(call(&mut c, &hello), Response::Welcome { .. }));
        c
    }

    fn kill(mut self) -> PathBuf {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.data.clone()
    }
}

/// Journal du daemon, dans son dossier de données (affiché si le test échoue).
fn log_file(data: &Path) -> Stdio {
    std::fs::create_dir_all(data).expect("dossier");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data.join("koudmend.log"))
        .expect("journal");
    Stdio::from(log)
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            let log = std::fs::read_to_string(self.data.join("koudmend.log")).unwrap_or_default();
            eprintln!("--- journal de koudmend ({}) ---\n{log}", self.addr);
        }
    }
}

fn temp_repo(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("koudmen-it-repo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).expect("mkdir");
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "init"][..],
    ] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .expect("git")
            .success();
        assert!(ok);
    }
    repo
}

fn line<T: serde::Serialize>(s: &mut TcpStream, msg: &T) {
    let mut out = serde_json::to_vec(msg).expect("json");
    out.push(b'\n');
    s.write_all(&out).expect("write");
}

fn read<T: for<'de> serde::Deserialize<'de>>(r: &mut BufReader<TcpStream>) -> T {
    let mut reply = String::new();
    r.read_line(&mut reply).expect("read");
    serde_json::from_str(&reply).unwrap_or_else(|e| panic!("{e} : {reply}"))
}

fn call(r: &mut BufReader<TcpStream>, req: &Request) -> Response {
    line(r.get_mut(), req);
    read(r)
}

fn read_until(r: &mut BufReader<TcpStream>, needle: &str, seen: &mut Vec<u8>) {
    let mut buf = [0u8; 4096];
    while !String::from_utf8_lossy(seen).contains(needle) {
        let n = r.read(&mut buf).expect("lecture terminal");
        assert!(
            n > 0,
            "flux fermé avant « {needle} » : {}",
            String::from_utf8_lossy(seen)
        );
        seen.extend_from_slice(&buf[..n]);
    }
}

fn add_project(c: &mut BufReader<TcpStream>, repo: &Path) -> String {
    match call(c, &Request::AddProject { path: repo.into() }) {
        Response::ProjectAdded { project } => project.id,
        other => panic!("projet refusé : {other:?}"),
    }
}

fn create(c: &mut BufReader<TcpStream>, project: &str, title: &str) -> SessionSummary {
    let req = Request::CreateSession {
        project_id: project.into(),
        title: title.into(),
        prompt: None,
        base_branch: None,
        cols: 80,
        rows: 24,
    };
    match call(c, &req) {
        Response::SessionCreated { session } => session,
        other => panic!("création refusée : {other:?}"),
    }
}

/// Lit les événements jusqu'à voir la session `id` dans l'état voulu.
fn wait_state(events: &mut BufReader<TcpStream>, id: &str, state: SessionState) -> SessionSummary {
    loop {
        match read::<Event>(events) {
            Event::Session { session } if session.id == id && session.state == state => {
                return session;
            }
            Event::Snapshot { sessions, .. } => {
                if let Some(s) = sessions
                    .into_iter()
                    .find(|s| s.id == id && s.state == state)
                {
                    return s;
                }
            }
            _ => {}
        }
    }
}

fn subscribe(d: &Daemon) -> BufReader<TcpStream> {
    let mut events = d.connect();
    assert_eq!(call(&mut events, &Request::Subscribe), Response::Subscribed);
    events
}

#[test]
fn wrong_token_is_refused() {
    let d = Daemon::start("token", &["true"]);
    let mut c = BufReader::new(TcpStream::connect(&d.addr).expect("connexion"));
    let hello = Request::Hello {
        protocol: PROTOCOL_VERSION,
        token: "faux".into(),
    };
    assert!(matches!(call(&mut c, &hello), Response::Error { .. }));
    let mut rest = String::new();
    assert_eq!(
        c.read_line(&mut rest).expect("lecture"),
        0,
        "connexion fermée"
    );

    let mut c = BufReader::new(TcpStream::connect(&d.addr).expect("connexion"));
    assert!(matches!(
        call(&mut c, &Request::ListSessions),
        Response::Error { .. }
    ));
}

#[test]
fn fake_agent_session_round_trip() {
    let d = Daemon::start(
        "round-trip",
        &["bash", "-c", "echo bonjour; read x; echo reçu:$x"],
    );
    let repo = temp_repo("round-trip");
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    assert!(matches!(read::<Event>(&mut events), Event::Snapshot { .. }));

    let project = add_project(&mut cmd, &repo);
    let session = create(&mut cmd, &project, "Essai intégration");
    assert_eq!(session.state, SessionState::Running);
    assert_eq!(session.branch, "koudmen/essai-integration");
    assert_eq!(session.agent, "bash");
    assert!(session.worktree.join(".git").exists());

    let mut term = d.connect();
    assert!(matches!(
        call(
            &mut term,
            &Request::AttachTerminal {
                id: session.id.clone()
            }
        ),
        Response::Attached { .. }
    ));
    let mut seen = Vec::new();
    read_until(&mut term, "bonjour", &mut seen);
    line(
        term.get_mut(),
        &TerminalInput::Resize {
            cols: 100,
            rows: 30,
        },
    );
    line(
        term.get_mut(),
        &TerminalInput::Input {
            data: b"salut\r".to_vec(),
        },
    );
    read_until(&mut term, "reçu:salut", &mut seen);

    wait_state(&mut events, &session.id, SessionState::Done);

    // L'historique reste lisible tant que le daemon tourne… mais plus de PTY : refus clair.
    let mut late = d.connect();
    assert!(matches!(
        call(
            &mut late,
            &Request::AttachTerminal {
                id: session.id.clone()
            }
        ),
        Response::Error { .. }
    ));

    // Retrait : le worktree part, la branche reste.
    assert_eq!(
        call(
            &mut cmd,
            &Request::RemoveSession {
                id: session.id.clone()
            }
        ),
        Response::Ok
    );
    assert!(!session.worktree.exists());
    loop {
        if let Event::SessionRemoved { id } = read::<Event>(&mut events) {
            assert_eq!(id, session.id);
            break;
        }
    }
}

#[test]
fn hook_command_drives_the_state() {
    let d = Daemon::start("hook", &["sleep", "30"]);
    let repo = temp_repo("hook");
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    let project = add_project(&mut cmd, &repo);
    let session = create(&mut cmd, &project, "Hooks");

    // Ce que Claude Code exécute : `koudmend hook --addr … <session>`, l'événement sur stdin.
    let hook = |input: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_koudmend"))
            .args(["hook", "--addr", &d.addr, &session.id])
            .env("KOUDMEN_DATA_DIR", &d.data)
            .stdin(Stdio::piped())
            .spawn()
            .expect("hook");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(input.as_bytes())
            .expect("écriture");
        assert!(child.wait().expect("fin du hook").success());
    };
    hook(
        r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}"#,
    );
    let waiting = wait_state(&mut events, &session.id, SessionState::WaitingForUser);
    assert_eq!(
        waiting.attention.as_deref(),
        Some("Claude needs your permission to use Bash")
    );
    hook(r#"{"hook_event_name":"PostToolUse","tool_name":"Bash"}"#);
    wait_state(&mut events, &session.id, SessionState::Running);
    hook("pas du json");

    assert_eq!(
        call(
            &mut cmd,
            &Request::StopSession {
                id: session.id.clone()
            }
        ),
        Response::Ok
    );
    wait_state(&mut events, &session.id, SessionState::Stopped);
}

#[test]
fn sessions_survive_a_daemon_restart_and_resume() {
    let agent = ["bash", "-c", "echo démarré; sleep 30"];
    let d = Daemon::start("restart", &agent);
    let repo = temp_repo("restart");
    let mut cmd = d.connect();
    let project = add_project(&mut cmd, &repo);
    let session = create(&mut cmd, &project, "Survit");
    drop(cmd);
    let data = d.kill();

    let d = Daemon::start_in(data, &agent);
    let mut cmd = d.connect();
    let Response::Projects { projects } = call(&mut cmd, &Request::ListProjects) else {
        panic!("projets");
    };
    assert_eq!(projects[0].id, project);
    let Response::Sessions { sessions } = call(&mut cmd, &Request::ListSessions) else {
        panic!("sessions");
    };
    assert_eq!(sessions[0].id, session.id);
    assert_eq!(sessions[0].state, SessionState::Stopped);
    assert!(
        sessions[0]
            .attention
            .as_deref()
            .unwrap_or("")
            .contains("Interrompue")
    );

    let resumed = call(
        &mut cmd,
        &Request::ResumeSession {
            id: session.id.clone(),
            cols: 80,
            rows: 24,
        },
    );
    assert!(
        matches!(&resumed, Response::SessionCreated { session } if session.state == SessionState::Running),
        "{resumed:?}"
    );
    let mut term = d.connect();
    call(&mut term, &Request::AttachTerminal { id: session.id });
    read_until(&mut term, "démarré", &mut Vec::new());
}
