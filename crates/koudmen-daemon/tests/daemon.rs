//! Intégration : koudmend sur un port libre et un dossier de données jetable, faux agent bash.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use koudmen_proto::{
    Event, PROTOCOL_VERSION, Request, Response, ReviewStatus, SessionState, SessionSummary,
    TerminalInput,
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
        // Sans commande imposée, l'agent est celui du catalogue choisi par la session.
        let forced: &[&str] = if agent.is_empty() { &[] } else { &["--"] };
        let child = Command::new(env!("CARGO_BIN_EXE_koudmend"))
            .args(["--addr", &addr])
            .args(forced)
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

    /// Arrêt par SIGTERM, comme `systemctl stop` ou `pkill` : doit être propre (code 0).
    fn terminate(mut self) -> PathBuf {
        let pid = nix::unistd::Pid::from_raw(self.child.id() as i32);
        nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM).expect("SIGTERM");
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("état") {
                break status;
            }
            assert!(Instant::now() < deadline, "koudmend ignore SIGTERM");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(status.success(), "arrêt propre attendu : {status}");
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
            if let Ok(logs) = std::fs::read_dir(self.data.join("box/logs")) {
                for f in logs.flatten() {
                    let text = std::fs::read_to_string(f.path()).unwrap_or_default();
                    let tail: Vec<&str> = text.lines().rev().take(15).collect();
                    let tail: Vec<&str> = tail.into_iter().rev().collect();
                    eprintln!("--- {} ---\n{}", f.path().display(), tail.join("\n"));
                }
            }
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
        let n = r.read(&mut buf).unwrap_or_else(|e| {
            panic!(
                "lecture terminal ({e}), reçu : {}",
                String::from_utf8_lossy(seen)
            )
        });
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
        agent: None,
        model: None,
        effort: None,
        cols: 80,
        rows: 24,
    };
    match call(c, &req) {
        Response::SessionCreated { session } => *session,
        other => panic!("création refusée : {other:?}"),
    }
}

/// Lit les événements jusqu'à voir la session `id` dans l'état voulu.
fn wait_state(events: &mut BufReader<TcpStream>, id: &str, state: SessionState) -> SessionSummary {
    loop {
        match read::<Event>(events) {
            Event::Session { session } if session.id == id && session.state == state => {
                return *session;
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

    // Entrées relevées avec Claude Code 2.1.353 : l'agent délègue, son tour s'arrête, le rôle
    // travaille, puis son rapport relance l'agent. Seul le second `Stop` finit le tour.
    hook(
        r#"{"hook_event_name":"Stop","stop_hook_active":false,"background_tasks":[{"id":"a54f5b04bb2d7b9b4","type":"subagent","status":"running","description":"Débogue moyenne([]) dans m.py","agent_type":"koudmen-debogueur"}],"session_crons":[]}"#,
    );
    let Response::Sessions { sessions } = call(&mut cmd, &Request::ListSessions) else {
        panic!("sessions");
    };
    assert_eq!(sessions[0].state, SessionState::Running, "rôle en cours");
    hook(r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","agent_type":"koudmen-debogueur"}"#);
    hook(r#"{"hook_event_name":"UserPromptSubmit","prompt":"<agent-message from=…>"}"#);
    hook(
        r#"{"hook_event_name":"Stop","stop_hook_active":false,"background_tasks":[],"session_crons":[]}"#,
    );
    let over = wait_state(&mut events, &session.id, SessionState::WaitingForUser);
    assert_eq!(
        over.attention.as_deref(),
        Some("A terminé son tour : à toi de répondre")
    );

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
fn sigterm_stops_sessions_cleanly() {
    let agent = ["bash", "-c", "echo démarré; sleep 30"];
    let d = Daemon::start("sigterm", &agent);
    let repo = temp_repo("sigterm");
    let mut cmd = d.connect();
    let project = add_project(&mut cmd, &repo);
    create(&mut cmd, &project, "Arrêt propre");
    drop(cmd);
    let d = Daemon::start_in(d.terminate(), &agent);
    let mut cmd = d.connect();
    let Response::Sessions { sessions } = call(&mut cmd, &Request::ListSessions) else {
        panic!("sessions");
    };
    assert_eq!(sessions[0].state, SessionState::Stopped);
    let notice = sessions[0].attention.as_deref().unwrap_or("");
    assert!(notice.contains("koudmend arrêté"), "{notice}");
}

/// Lancé par une application de bureau, le daemon hérite parfois de signaux bloqués.
#[test]
fn stops_even_when_sigterm_was_blocked() {
    let data =
        std::env::temp_dir().join(format!("koudmen-it-sigterm-blocked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let addr = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("port")
        .to_string();
    let block = "use POSIX; sigprocmask(SIG_BLOCK, POSIX::SigSet->new(SIGTERM)); exec @ARGV";
    let child = Command::new("perl")
        .args(["-e", block, env!("CARGO_BIN_EXE_koudmend"), "--addr", &addr])
        .env("KOUDMEN_DATA_DIR", &data)
        .stderr(log_file(&data))
        .spawn()
        .expect("lancement de koudmend");
    let d = Daemon { child, addr, data };
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(&d.addr).is_err() {
        assert!(Instant::now() < deadline, "koudmend n'a pas démarré");
        std::thread::sleep(Duration::from_millis(50));
    }
    d.terminate();
}

/// Un second daemon sur la même base n'y marque pas arrêtées les sessions du premier.
#[test]
fn second_daemon_leaves_the_sessions_alone() {
    let agent = ["bash", "-c", "echo démarré; sleep 30"];
    let d = Daemon::start("second", &agent);
    let repo = temp_repo("second");
    let mut cmd = d.connect();
    let project = add_project(&mut cmd, &repo);
    create(&mut cmd, &project, "Continue");
    let base = d.data.join("koudmen.db");
    let state = || std::fs::read(&base).expect("base");
    let before = state();
    let out = Command::new(env!("CARGO_BIN_EXE_koudmend"))
        .args(["--addr", &d.addr])
        .env("KOUDMEN_DATA_DIR", &d.data)
        .env("NO_COLOR", "1")
        .output()
        .expect("second koudmend");
    assert!(!out.status.success());
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("adresse déjà prise"), "{log}");
    assert!(before == state(), "base inchangée");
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

/// Faux `gh` : `pr create` renvoie une URL ; `pr view` lit `pr.json` ; `pr merge` le passe à MERGED.
fn fake_gh(dir: &Path) -> PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let state = dir.join("pr.json");
    let script = format!(
        r#"#!/bin/sh
case "$1 $2" in
  "pr create") echo "https://github.com/o/r/pull/41" ;;
  "pr view") cat '{s}' ;;
  "pr merge") sed -i.bak 's/"OPEN"/"MERGED"/' '{s}' ;;
  *) echo "faux gh : $*" >&2; exit 1 ;;
esac
"#,
        s = state.display()
    );
    let gh = bin.join("gh");
    std::fs::write(&gh, script).expect("script");
    let mut perms = std::fs::metadata(&gh).expect("meta").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(&gh, perms).expect("chmod");
    bin
}

fn set_pr(dir: &Path, checks: &str, conclusion: &str) {
    set_pr_at(dir, checks, conclusion, "h");
}

fn set_pr_at(dir: &Path, checks: &str, conclusion: &str, head: &str) {
    let json = format!(
        r#"{{"number":41,"url":"https://github.com/o/r/pull/41","state":"OPEN","mergeable":"MERGEABLE",
        "reviewDecision":"","headRefOid":"{head}","comments":[],"reviews":[],
        "statusCheckRollup":[{{"__typename":"CheckRun","name":"tests","status":"{checks}","conclusion":"{conclusion}"}}]}}"#
    );
    std::fs::write(dir.join("pr.json"), json).expect("pr.json");
}

#[test]
fn pull_request_loop() {
    let name = "pr-loop";
    let root = std::env::temp_dir().join(format!("koudmen-it-{name}-gh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("dossier");
    let bin = fake_gh(&root);
    set_pr(&root, "IN_PROGRESS", "");
    // Dépôt avec un « origin » nu, pour que `git push` marche.
    let repo = temp_repo(name);
    let origin = root.join("origin.git");
    let git = |dir: &Path, args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .expect("git")
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&root, &["init", "-q", "--bare", "origin.git"]);
    git(
        &repo,
        &["remote", "add", "origin", &origin.to_string_lossy()],
    );
    git(&repo, &["push", "-q", "origin", "main"]);

    // L'agent : un shell qui affiche ce qu'on lui tape.
    let data = std::env::temp_dir().join(format!("koudmen-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let addr = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("port")
        .to_string();
    let child = Command::new(env!("CARGO_BIN_EXE_koudmend"))
        .args([
            "--addr",
            &addr,
            "--",
            "bash",
            "-c",
            "while read l; do echo \"reçu: $l\"; done",
        ])
        .env("KOUDMEN_DATA_DIR", &data)
        .env("PATH", &path)
        .stderr(log_file(&data))
        .spawn()
        .expect("koudmend");
    let d = Daemon { child, addr, data };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !d.data.join("token").exists() || TcpStream::connect(&d.addr).is_err() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    let project = add_project(&mut cmd, &repo);
    let s = create(&mut cmd, &project, "Export CSV");
    assert_eq!(s.base_branch, "main");

    // Rien à proposer, puis travail non commité : refus explicites.
    let refused =
        |cmd: &mut BufReader<TcpStream>| match call(cmd, &Request::OpenPr { id: s.id.clone() }) {
            Response::Error { message } => message,
            other => panic!("PR acceptée : {other:?}"),
        };
    assert!(refused(&mut cmd).contains("Aucun commit"));
    std::fs::write(s.worktree.join("export.rs"), "fn export() {}\n").expect("écriture");
    assert!(refused(&mut cmd).contains("pas commitées"));

    // Le diff montre le nouveau fichier.
    let Response::Diff { files } = call(&mut cmd, &Request::GetDiff { id: s.id.clone() }) else {
        panic!("diff");
    };
    assert_eq!(files[0].path, "export.rs");

    git(&s.worktree, &["add", "."]);
    git(&s.worktree, &["commit", "-qm", "Export"]);
    let Response::SessionCreated { session } =
        call(&mut cmd, &Request::OpenPr { id: s.id.clone() })
    else {
        panic!("PR refusée");
    };
    assert_eq!(session.pr.as_ref().map(|p| p.number), Some(41));
    wait_state(&mut events, &s.id, SessionState::PrOpen);

    // CI rouge : la session passe « À corriger » et la consigne arrive dans le terminal.
    let mut term = d.connect();
    call(&mut term, &Request::AttachTerminal { id: s.id.clone() });
    set_pr(&root, "COMPLETED", "FAILURE");
    // Relevé immédiat : la fin de tour (hook Stop) le déclenche.
    let hook = Request::Hook {
        session_id: s.id.clone(),
        event: "Stop".into(),
        message: None,
        transcript: None,
    };
    assert_eq!(call(&mut cmd, &hook), Response::Ok);
    let fix = wait_state(&mut events, &s.id, SessionState::NeedsFix);
    assert!(fix.attention.as_deref().unwrap_or("").contains("tests"));
    read_until(&mut term, "gh run view --log-failed", &mut Vec::new());

    // Message libre au worker.
    assert_eq!(
        call(
            &mut cmd,
            &Request::SendMessage {
                id: s.id.clone(),
                text: "Merci".into()
            }
        ),
        Response::Ok
    );
    read_until(&mut term, "Merci", &mut Vec::new());

    // CI verte → prête à merger → merge → nettoyée.
    set_pr(&root, "COMPLETED", "SUCCESS");
    call(&mut cmd, &hook);
    wait_state(&mut events, &s.id, SessionState::ReadyToMerge);
    assert_eq!(
        call(&mut cmd, &Request::MergePr { id: s.id.clone() }),
        Response::Ok
    );
    wait_state(&mut events, &s.id, SessionState::Done);
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.worktree.exists() {
        assert!(Instant::now() < deadline, "worktree pas nettoyé");
        std::thread::sleep(Duration::from_millis(50));
    }

    let Response::Journal { entries } = call(&mut cmd, &Request::GetJournal { id: s.id.clone() })
    else {
        panic!("journal");
    };
    let text: Vec<_> = entries.iter().map(|e| e.text.as_str()).collect();
    assert!(
        text.iter().any(|t| t.contains("PR #41 ouverte")),
        "{text:?}"
    );
    assert!(text.iter().any(|t| t.contains("Merci")), "{text:?}");
}

/// `[review]` : la PR n'est prête qu'une fois approuvée par le relecteur ; ses corrections
/// partent au worker.
#[test]
fn reviewer_gates_the_merge() {
    let name = "review";
    let root = std::env::temp_dir().join(format!("koudmen-it-{name}-gh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("dossier");
    let bin = fake_gh(&root);
    set_pr_at(&root, "COMPLETED", "SUCCESS", "h1");
    let verdict = root.join("verdict.txt");
    std::fs::write(
        &verdict,
        "1. export.rs:1 division par zéro\nVERDICT: CORRECTIONS\n",
    )
    .expect("verdict");
    let repo = temp_repo(name);
    let git = |dir: &Path, args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .expect("git")
            .success();
        assert!(ok, "git {args:?}");
    };
    std::fs::write(repo.join("koudmen.toml"), "[review]\n").expect("toml");
    git(&repo, &["add", "koudmen.toml"]);
    git(&repo, &["commit", "-qm", "relecteur"]);
    git(&root, &["init", "-q", "--bare", "origin.git"]);
    let origin = root.join("origin.git");
    git(
        &repo,
        &["remote", "add", "origin", &origin.to_string_lossy()],
    );
    git(&repo, &["push", "-q", "origin", "main"]);

    let data = std::env::temp_dir().join(format!("koudmen-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let addr = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("port")
        .to_string();
    let reviewer = format!("cat {}", verdict.display());
    let child = Command::new(env!("CARGO_BIN_EXE_koudmend"))
        .args(["--addr", &addr, "--reviewer", &reviewer, "--", "bash", "-c"])
        .arg("while read l; do echo \"reçu: $l\"; done")
        .env("KOUDMEN_DATA_DIR", &data)
        .env("PATH", &path)
        .stderr(log_file(&data))
        .spawn()
        .expect("koudmend");
    let d = Daemon { child, addr, data };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !d.data.join("token").exists() || TcpStream::connect(&d.addr).is_err() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    let project = add_project(&mut cmd, &repo);
    let s = create(&mut cmd, &project, "Export");
    std::fs::write(s.worktree.join("export.rs"), "fn export() {}\n").expect("écriture");
    git(&s.worktree, &["add", "."]);
    git(&s.worktree, &["commit", "-qm", "Export"]);
    let mut term = d.connect();
    call(&mut term, &Request::AttachTerminal { id: s.id.clone() });
    assert!(matches!(
        call(&mut cmd, &Request::OpenPr { id: s.id.clone() }),
        Response::SessionCreated { .. }
    ));

    // CI verte, mais le relecteur demande une correction : elle part au worker.
    let fix = wait_state(&mut events, &s.id, SessionState::NeedsFix);
    assert!(
        fix.attention.as_deref().unwrap_or("").contains("relecteur"),
        "{fix:?}"
    );
    let review = fix.review.expect("avis");
    assert_eq!(review.status, ReviewStatus::ChangesRequested);
    assert_eq!(review.head, "h1");
    read_until(&mut term, "division par z", &mut Vec::new());

    // Nouveau commit, approuvé : la PR devient prête.
    std::fs::write(&verdict, "Rien à signaler.\nVERDICT: OK\n").expect("verdict");
    set_pr_at(&root, "COMPLETED", "SUCCESS", "h2");
    let hook = Request::Hook {
        session_id: s.id.clone(),
        event: "Stop".into(),
        message: None,
        transcript: None,
    };
    assert_eq!(call(&mut cmd, &hook), Response::Ok);
    let ready = wait_state(&mut events, &s.id, SessionState::ReadyToMerge);
    let review = ready.review.expect("avis");
    assert_eq!(
        (review.status, review.head.as_str()),
        (ReviewStatus::Approved, "h2")
    );
}

#[test]
fn tokens_and_quota_are_followed() {
    let d = Daemon::start(
        "quota",
        &[
            "bash",
            "-c",
            "sleep 1; printf '\\033[31mUsage limit reached\\033[0m · limit resets 5:30pm\\n'; sleep 30",
        ],
    );
    let repo = temp_repo("quota");
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    let project = add_project(&mut cmd, &repo);
    let s = create(&mut cmd, &project, "Quota");

    // Annonce de limite d'usage dans la sortie de l'agent.
    let waiting = wait_state(&mut events, &s.id, SessionState::WaitingForUser);
    assert!(
        waiting
            .attention
            .as_deref()
            .unwrap_or("")
            .contains("Usage limit reached"),
        "{:?}",
        waiting.attention
    );

    // Fin de tour : les tokens du transcript remontent dans la session.
    let transcript = d.data.join("transcript.jsonl");
    std::fs::write(
        &transcript,
        r#"{"message":{"id":"m1","usage":{"input_tokens":100,"output_tokens":20,"cache_read_input_tokens":3000}}}
{"message":{"id":"m1","usage":{"input_tokens":100,"output_tokens":40,"cache_read_input_tokens":3000}}}
"#,
    )
    .expect("transcript");
    // Un sous-agent a son propre transcript ; ses tokens s'ajoutent.
    let subagents = d.data.join("transcript").join("subagents");
    std::fs::create_dir_all(&subagents).expect("dossier des sous-agents");
    std::fs::write(
        subagents.join("agent-a1.jsonl"),
        r#"{"message":{"id":"m2","usage":{"input_tokens":7,"output_tokens":5}}}"#,
    )
    .expect("transcript du sous-agent");
    let hook = Request::Hook {
        session_id: s.id.clone(),
        event: "Stop".into(),
        message: None,
        transcript: Some(transcript.to_string_lossy().into_owned()),
    };
    assert_eq!(call(&mut cmd, &hook), Response::Ok);
    loop {
        if let Event::Session { session } = read::<Event>(&mut events)
            && session.id == s.id
            && let Some(u) = session.usage
        {
            assert_eq!((u.input, u.output, u.cache_read), (107, 45, 3000));
            break;
        }
    }
}

#[test]
fn dialog_is_seen_after_switching_agent() {
    // Un premier agent bavard, puis un agent qui pose une question de confiance : la veille doit
    // lire la sortie du second depuis son début, pas depuis la position atteinte dans la première.
    let data = std::env::temp_dir().join(format!("koudmen-it-switch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).expect("dossier de données");
    std::fs::write(
        data.join("agents.toml"),
        r#"[bavard]
name = "Bavard"
program = "bash"
args = ["-c", "for i in $(seq 200); do echo ligne $i de sortie; done; sleep 60"]
prompt = []

[prudent]
name = "Prudent"
program = "bash"
args = ["-c", "printf 'Do you trust the files in this folder?\\nenter to confirm\\n'; sleep 60"]
prompt = []
"#,
    )
    .expect("agents.toml");
    let d = Daemon::start_in(data, &[]);
    let repo = temp_repo("switch");
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    let project = add_project(&mut cmd, &repo);
    let req = Request::CreateSession {
        project_id: project,
        title: "Relais".into(),
        prompt: None,
        base_branch: None,
        agent: Some("bavard".into()),
        model: None,
        effort: None,
        cols: 80,
        rows: 24,
    };
    let Response::SessionCreated { session } = call(&mut cmd, &req) else {
        panic!("création refusée");
    };
    let mut term = d.connect();
    call(
        &mut term,
        &Request::AttachTerminal {
            id: session.id.clone(),
        },
    );
    read_until(&mut term, "ligne 200", &mut Vec::new());
    // Laisse la veille parcourir toute la sortie du premier agent.
    std::thread::sleep(Duration::from_secs(2));

    let switch = Request::SwitchAgent {
        id: session.id.clone(),
        agent: "prudent".into(),
        model: None,
        effort: None,
        cols: 80,
        rows: 24,
    };
    assert!(matches!(
        call(&mut cmd, &switch),
        Response::SessionCreated { .. }
    ));
    loop {
        let s = wait_state(&mut events, &session.id, SessionState::WaitingForUser);
        if s.attention.as_deref().unwrap_or("").contains("confiance") {
            break;
        }
    }
}

#[test]
fn prompt_waits_for_the_answer_to_a_dialog() {
    // Agent du catalogue sans hooks ni argument de consigne : Koudmen la tape quand il est prêt.
    // Il commence par une question de confiance, à laquelle la consigne ne doit pas répondre.
    let data = std::env::temp_dir().join(format!("koudmen-it-dialog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).expect("dossier de données");
    let typed = data.join("typed.log");
    let script = format!(
        "printf 'Do you trust the files in this folder?\\n> 1. Yes\\n  2. No\\nenter to confirm\\n'; \
         while read -r l; do echo \"$l\" >> '{}'; echo \"vu:$l\"; done",
        typed.display()
    );
    std::fs::write(
        data.join("agents.toml"),
        format!(
            "[faux]\nname = \"Faux\"\nprogram = \"bash\"\nargs = [\"-c\", {}]\n",
            toml_string(&script)
        ),
    )
    .expect("agents.toml");
    let d = Daemon::start_in(data, &[]);
    let repo = temp_repo("dialog");
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    let project = add_project(&mut cmd, &repo);
    let req = Request::CreateSession {
        project_id: project,
        title: "Dialogue".into(),
        prompt: Some("la-consigne".into()),
        base_branch: None,
        agent: Some("faux".into()),
        model: None,
        effort: None,
        cols: 80,
        rows: 24,
    };
    let Response::SessionCreated { session } = call(&mut cmd, &req) else {
        panic!("création refusée");
    };
    let waiting = wait_state(&mut events, &session.id, SessionState::WaitingForUser);
    assert!(
        waiting
            .attention
            .as_deref()
            .unwrap_or("")
            .contains("confiance"),
        "{:?}",
        waiting.attention
    );

    // Le silence ne suffit pas : personne n'a répondu, rien n'est tapé.
    std::thread::sleep(Duration::from_secs(4));
    assert!(!typed.exists(), "consigne tapée dans le dialogue");

    // L'utilisateur répond ; la consigne part ensuite, sur sa propre ligne.
    let mut term = d.connect();
    call(&mut term, &Request::AttachTerminal { id: session.id });
    line(
        term.get_mut(),
        &TerminalInput::Input {
            data: b"1\r".to_vec(),
        },
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    let lines = loop {
        let text = std::fs::read_to_string(&typed).unwrap_or_default();
        if text.lines().count() >= 2 || Instant::now() > deadline {
            break text;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let lines: Vec<_> = lines.lines().collect();
    // La consigne est collée (marqueurs de collage autour).
    assert!(
        lines.len() == 2 && lines[0] == "1" && lines[1].contains("la-consigne"),
        "{lines:?}"
    );
}

/// Chaîne TOML littérale de base (guillemets et barres obliques inverses échappés).
fn toml_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

#[test]
fn orchestrator_plans_and_schedules_tasks() {
    use koudmen_proto::GoalStatus;
    let root = std::env::temp_dir().join(format!("koudmen-it-goal-bin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("dossier");
    // Faux orchestrateur : ignore la consigne et renvoie un plan au format de `claude -p`.
    let planner = root.join("planner");
    let plan = r#"{"tasks":[{"title":"Entité","prompt":"Ajoute le champ centre","depends_on":[]},{"title":"Endpoint","prompt":"Ajoute GET /export","depends_on":[1]},{"title":"Tests","prompt":"Tests fonctionnels","depends_on":[]}]}"#;
    let envelope =
        serde_json::json!({ "type": "result", "is_error": false, "result": plan }).to_string();
    std::fs::write(
        &planner,
        format!("#!/bin/sh\ncat <<'FIN'\n{envelope}\nFIN\n"),
    )
    .expect("script");
    let mut perms = std::fs::metadata(&planner).expect("meta").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(&planner, perms).expect("chmod");

    let data = std::env::temp_dir().join(format!("koudmen-it-goal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let addr = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("port")
        .to_string();
    // Les agents finissent tout de suite (succès) : la tâche est faite.
    let child = Command::new(env!("CARGO_BIN_EXE_koudmend"))
        .args([
            "--addr",
            &addr,
            "--planner",
            &planner.to_string_lossy(),
            "--",
            "sh",
            "-c",
            "sleep 1",
        ])
        .env("KOUDMEN_DATA_DIR", &data)
        .stderr(log_file(&data))
        .spawn()
        .expect("koudmend");
    let d = Daemon { child, addr, data };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !d.data.join("token").exists() || TcpStream::connect(&d.addr).is_err() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    let project = add_project(&mut cmd, &temp_repo("goal"));
    let Response::GoalCreated { goal } = call(
        &mut cmd,
        &Request::CreateGoal {
            project_id: project,
            text: "Export CSV des devis".into(),
            plan: true,
        },
    ) else {
        panic!("objectif refusé");
    };
    assert_eq!(goal.status, GoalStatus::Planning);

    let wait_goal = |events: &mut BufReader<TcpStream>, status: GoalStatus| loop {
        if let Event::Goal { goal: g } = read::<Event>(events)
            && g.id == goal.id
            && g.status == status
        {
            return *g;
        }
    };
    let draft = wait_goal(&mut events, GoalStatus::Draft);
    assert_eq!(draft.tasks.len(), 3);
    assert_eq!(draft.tasks[1].depends_on, vec![0]);

    // Lancement : les tâches 1 et 3 partent (2 en parallèle), la 2 attend la 1.
    assert_eq!(
        call(
            &mut cmd,
            &Request::LaunchGoal {
                id: goal.id.clone()
            }
        ),
        Response::Ok
    );
    let running = loop {
        let g = wait_goal(&mut events, GoalStatus::Running);
        if g.tasks.iter().any(|t| t.session_id.is_some()) {
            break g;
        }
    };
    let launched: Vec<bool> = running
        .tasks
        .iter()
        .map(|t| t.session_id.is_some())
        .collect();
    assert_eq!(launched, [true, false, true]);

    // Les agents se terminent : la tâche 2 démarre, puis l'objectif est atteint.
    let done = wait_goal(&mut events, GoalStatus::Done);
    assert!(done.tasks.iter().all(|t| t.session_id.is_some()));
    let Response::Sessions { sessions } = call(&mut cmd, &Request::ListSessions) else {
        panic!("sessions");
    };
    let endpoint = sessions
        .iter()
        .find(|s| s.title == "Endpoint")
        .expect("tâche 2 lancée");
    let entite = sessions
        .iter()
        .find(|s| s.title == "Entité")
        .expect("tâche 1");
    assert!(
        endpoint.started_at >= entite.updated_at,
        "la 2 attend la fin de la 1"
    );

    // Le même parcours en une commande : découpage, lancement, attente de la fin.
    let out = Command::new(env!("CARGO_BIN_EXE_koudmend"))
        .args([
            "task",
            "start",
            "repo",
            "Un autre objectif",
            "--wait",
            "--json",
        ])
        .args(["--parallel", "3", "--addr", &d.addr])
        .env("KOUDMEN_DATA_DIR", &d.data)
        .output()
        .expect("koudmend task");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let goal: koudmen_proto::Goal = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!((goal.status, goal.tasks.len()), (GoalStatus::Done, 3));
    assert_eq!(goal.max_parallel, 3);
}

/// Vrais conteneurs : `cargo test -p koudmen-daemon --test daemon services -- --ignored`
/// (réseau ; sous Linux : uidmap, plages subordonnées, cgroup délégué ; sur Mac : puce Apple, macOS 26).
#[cfg(unix)]
#[test]
#[ignore = "conteneurs réels"]
fn services_start_before_the_agent_and_stop_with_it() {
    use koudmen_proto::ServiceState;
    let repo = temp_repo("services");
    std::fs::write(
        repo.join("koudmen.toml"),
        "[services.cache]\nimage = \"redis:7-alpine\"\nport = 6379\n",
    )
    .expect("koudmen.toml");
    for args in [
        &["add", "koudmen.toml"][..],
        &["commit", "-qm", "services"][..],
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
    let d = Daemon::start(
        "services",
        &["bash", "-c", "echo \"url=$REDIS_URL\"; sleep 60"],
    );
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    // Premier tirage de l'image et, sur Mac, installation du moteur d'Apple.
    events
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(180)))
        .expect("délai");
    let project = add_project(&mut cmd, &repo);
    let s = create(&mut cmd, &project, "Avec Redis");
    assert_eq!(s.state, SessionState::Preparing);

    let running = wait_state(&mut events, &s.id, SessionState::Running);
    let svc = &running.services[0];
    assert_eq!(
        (svc.name.as_str(), svc.state),
        ("cache", ServiceState::Running)
    );
    let port = svc.port.expect("port publié");

    let mut term = d.connect();
    call(&mut term, &Request::AttachTerminal { id: s.id.clone() });
    read_until(
        &mut term,
        &format!("url=redis://127.0.0.1:{port}"),
        &mut Vec::new(),
    );
    let mut redis = TcpStream::connect(("127.0.0.1", port)).expect("Redis");
    redis.write_all(b"PING\r\n").expect("PING");
    let mut pong = [0u8; 7];
    redis.read_exact(&mut pong).expect("PONG");
    assert_eq!(&pong, b"+PONG\r\n");

    // La session s'arrête : son service aussi.
    assert_eq!(
        call(&mut cmd, &Request::StopSession { id: s.id.clone() }),
        Response::Ok
    );
    loop {
        if let Event::Session { session } = read::<Event>(&mut events)
            && session.id == s.id
            && session
                .services
                .first()
                .is_some_and(|x| x.state == ServiceState::Stopped)
        {
            break;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(Instant::now() < deadline, "Redis tourne encore");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// PostgreSQL isolé par session (critère de la v1) : même parcours qu'avec Redis.
#[cfg(unix)]
#[test]
#[ignore = "conteneurs réels"]
fn postgres_per_session() {
    use koudmen_proto::ServiceState;
    let repo = temp_repo("postgres");
    std::fs::write(
        repo.join("koudmen.toml"),
        "[services.postgres]\nimage = \"postgres:16-alpine\"\nport = 5432\nenv = { POSTGRES_PASSWORD = \"dev\", POSTGRES_DB = \"api\" }\n",
    )
    .expect("koudmen.toml");
    for args in [&["add", "koudmen.toml"][..], &["commit", "-qm", "pg"][..]] {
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
    let d = Daemon::start(
        "postgres",
        &["bash", "-c", "echo \"db=$DATABASE_URL\"; sleep 60"],
    );
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    // Premier tirage de l'image et initdb : bien plus que les 10 s habituelles.
    events
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(180)))
        .expect("délai");
    let project = add_project(&mut cmd, &repo);
    let a = create(&mut cmd, &project, "Session A");
    let b = create(&mut cmd, &project, "Session B");
    // Les deux sessions démarrent dans un ordre quelconque : on attend les deux ensemble.
    let (mut pa, mut pb) = (None, None);
    while pa.is_none() || pb.is_none() {
        if let Event::Session { session } = read::<Event>(&mut events)
            && session.state == SessionState::Running
        {
            let svc = session.services.first().cloned();
            if session.id == a.id {
                pa = svc;
            } else if session.id == b.id {
                pb = svc;
            }
        }
    }
    let (pa, pb) = (pa.expect("service A"), pb.expect("service B"));
    assert_eq!(pa.state, ServiceState::Running);
    assert_ne!(pa.port, pb.port, "une base par session");
    assert_ne!(pa.container, pb.container);

    let port = pa.port.expect("port");
    let mut term = d.connect();
    call(&mut term, &Request::AttachTerminal { id: a.id.clone() });
    read_until(
        &mut term,
        &format!("db=postgresql://postgres:dev@127.0.0.1:{port}/api"),
        &mut Vec::new(),
    );
    // Le serveur accepte une connexion (le protocole lui-même est l'affaire de l'agent).
    TcpStream::connect(("127.0.0.1", port)).expect("PostgreSQL");
    // Les données appartiennent à l'utilisateur de l'hôte (sur Mac : dans un volume du moteur).
    #[cfg(target_os = "linux")]
    {
        let pgdata = d
            .data
            .join("box/volumes")
            .join(&pa.container)
            .join("PG_VERSION");
        assert!(pgdata.exists(), "{}", pgdata.display());
    }

    // Sur Mac, un client authentifié encore connecté ne doit pas retenir la base.
    #[cfg(target_os = "macos")]
    let _client = {
        let mut c = TcpStream::connect(("127.0.0.1", port)).expect("client");
        let params = b"user\0postgres\0database\0api\0\0";
        let mut hello = ((params.len() + 8) as i32).to_be_bytes().to_vec();
        hello.extend(196_608i32.to_be_bytes()); // protocole 3.0
        hello.extend(params);
        c.write_all(&hello).expect("salut");
        let mut kind = [0u8; 1];
        c.read_exact(&mut kind).expect("réponse");
        assert_eq!(&kind, b"R", "PostgreSQL répond sur le port publié");
        c
    };
    // `systemctl --user restart koudmend` envoie SIGTERM : aucune base ne doit rester.
    d.terminate();
    let deadline = Instant::now() + Duration::from_secs(20);
    for port in [port, pb.port.expect("port B")] {
        while TcpStream::connect(("127.0.0.1", port)).is_ok() {
            assert!(Instant::now() < deadline, "PostgreSQL tourne encore");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Bac à sable de l'agent : il tourne dans le conteneur, voit son worktree, pas le reste.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "conteneurs réels"]
fn agent_runs_in_its_sandbox() {
    let repo = temp_repo("sandbox");
    std::fs::write(
        repo.join("koudmen.toml"),
        "[sandbox]\nimage = \"debian:bookworm-slim\"\n",
    )
    .expect("toml");
    for args in [&["add", "koudmen.toml"][..], &["commit", "-qm", "sbx"][..]] {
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
    let data = std::env::temp_dir().join(format!("koudmen-it-sandbox-{}", std::process::id()));
    let script = format!(
        "echo host=$(cat /proc/sys/kernel/hostname); test -e {db} && echo voit-le-daemon || echo isolé; \
         test -f koudmen.toml && touch fait-dans-le-bac && echo wt=ok; read x; echo reçu:$x",
        db = data.join("koudmen.db").display()
    );
    let _ = std::fs::remove_dir_all(&data);
    let d = Daemon::start_in(data, &["bash", "-c", &script]);
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    events
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(180)))
        .expect("délai");
    let project = add_project(&mut cmd, &repo);
    let s = create(&mut cmd, &project, "Isolée");
    assert_eq!(s.state, SessionState::Preparing);
    wait_state(&mut events, &s.id, SessionState::Running);

    let mut term = d.connect();
    call(&mut term, &Request::AttachTerminal { id: s.id.clone() });
    let mut seen = Vec::new();
    read_until(&mut term, "wt=ok", &mut seen);
    let out = String::from_utf8_lossy(&seen).into_owned();
    assert!(out.contains("host=koudmen"), "{out}");
    assert!(out.contains("isolé"), "{out}");
    line(
        term.get_mut(),
        &TerminalInput::Input {
            data: b"salut\r".to_vec(),
        },
    );
    read_until(&mut term, "reçu:salut", &mut seen);
    wait_state(&mut events, &s.id, SessionState::Done);
    // Écrit dans le worktree depuis le conteneur, au nom de l'utilisateur de l'hôte.
    let written = std::fs::metadata(s.worktree.join("fait-dans-le-bac")).expect("fichier écrit");
    use std::os::unix::fs::MetadataExt;
    assert_eq!(written.uid(), nix::unistd::getuid().as_raw());
}

/// `koudmend status|project|session…` : le CLI pilote le daemon.
#[test]
fn command_line_client() {
    let d = Daemon::start("cli", &["true"]);
    let repo = temp_repo("cli");
    let cli = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_koudmend"))
            .args(args)
            .args(["--addr", &d.addr])
            .env("KOUDMEN_DATA_DIR", &d.data)
            .current_dir(&repo)
            .output()
            .expect("koudmend");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, project, err) = cli(&["project", "add", "."]);
    assert!(ok, "{err}");
    assert_eq!(project.trim(), "repo");

    // « . » : le projet du dossier courant ; l'agent (`true`) finit aussitôt.
    let (ok, out, err) = cli(&["session", "new", ".", "Depuis le CLI", "--wait", "--json"]);
    assert!(ok, "{err}");
    let s: SessionSummary = serde_json::from_str(&out).expect("json");
    assert_eq!(
        (s.title.as_str(), s.state),
        ("Depuis le CLI", SessionState::Done)
    );

    let (ok, out, _) = cli(&["status", "--json"]);
    assert!(ok);
    let v: serde_json::Value = serde_json::from_str(&out).expect("json");
    assert_eq!(v["sessions"][0]["id"], s.id.as_str());
    let (ok, out, _) = cli(&["agents"]);
    assert!(ok && out.contains("Claude Code"), "{out}");

    let (ok, _, err) = cli(&["send", &s.id, "bonjour"]);
    assert!(!ok && err.contains("ne tourne pas"), "{err}");
    let (ok, _, err) = cli(&["session", "frobnique"]);
    assert!(!ok && err.contains("commande inconnue"), "{err}");
}

/// `session wait --timeout` rend la main à l'échéance, même si la session ne bouge pas.
#[test]
fn command_line_wait_times_out() {
    let d = Daemon::start("cli-delai", &["sleep", "30"]);
    let repo = temp_repo("cli-delai");
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_koudmend"))
            .args(args)
            .args(["--addr", &d.addr])
            .env("KOUDMEN_DATA_DIR", &d.data)
            .current_dir(&repo)
            .output()
            .expect("koudmend")
    };
    assert!(cli(&["project", "add", "."]).status.success());
    let out = cli(&["session", "new", ".", "Longue", "--json"]);
    assert!(out.status.success());
    let s: SessionSummary = serde_json::from_slice(&out.stdout).expect("json");
    let start = Instant::now();
    let out = cli(&["session", "wait", &s.id, "--timeout", "1"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("délai dépassé"),
        "{err}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
}

/// Une adresse locale affichée par l'agent devient un aperçu de la session.
#[test]
fn local_urls_become_previews() {
    let d = Daemon::start(
        "apercu",
        &[
            "sh",
            "-c",
            "echo '  Local:   http://localhost:4321/'; sleep 30",
        ],
    );
    let mut cmd = d.connect();
    let mut events = subscribe(&d);
    let project = add_project(&mut cmd, &temp_repo("apercu"));
    let s = create(&mut cmd, &project, "Aperçu");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "pas d'aperçu");
        if let Event::Session { session } = read::<Event>(&mut events)
            && session.id == s.id
            && session.previews == ["http://localhost:4321/"]
        {
            break;
        }
    }
    // Pas de capture d'une adresse qui n'est pas locale.
    let r = call(
        &mut cmd,
        &Request::Screenshot {
            id: s.id.clone(),
            url: "https://example.com/".into(),
        },
    );
    assert!(matches!(r, Response::Error { .. }), "{r:?}");
}

/// `koudmend restart` remplace un daemon lancé à la main par un neuf, sur la même adresse.
#[cfg(unix)]
#[test]
fn restart_replaces_a_running_daemon() {
    let mut d = Daemon::start("redemarrage", &["sleep", "30"]);
    let out = Command::new(env!("CARGO_BIN_EXE_koudmend"))
        .args(["restart", "--addr", &d.addr])
        .env("KOUDMEN_DATA_DIR", &d.data)
        .output()
        .expect("koudmend restart");
    // Le nouveau daemon n'est pas notre enfant : arrêté par son adresse, avant toute vérification.
    let old = d.child.try_wait().expect("état");
    let answers = TcpStream::connect(&d.addr).is_ok();
    let killed = Command::new("pkill")
        .args(["-f", &format!("koudmend --addr {}", d.addr)])
        .status()
        .expect("pkill");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(old.is_some_and(|s| s.success()), "{old:?}");
    assert!(answers && killed.success());
}

/// Écrit un script exécutable.
fn script(path: &Path, text: &str) {
    std::fs::write(path, text).expect("script");
    let mut perms = std::fs::metadata(path).expect("meta").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(path, perms).expect("chmod");
}

/// Sortie de `git`, qui doit réussir.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?} : {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Daemon des tests du pilote, avec les faux `gh` et `claude` de `root`.
fn pilot_daemon(root: &Path, data: PathBuf) -> Daemon {
    let bin = root.join("bin");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let addr = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("port")
        .to_string();
    let child = Command::new(env!("CARGO_BIN_EXE_koudmend"))
        .args(["--addr", &addr])
        .env("KOUDMEN_DATA_DIR", &data)
        .env("PATH", &path)
        .env("KOUDMEN_TABLEAU_SECS", "1")
        .env("KOUDMEN_PR_SECS", "2")
        .stderr(log_file(&data))
        .spawn()
        .expect("koudmend");
    let d = Daemon { child, addr, data };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !d.data.join("token").exists() || TcpStream::connect(&d.addr).is_err() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    d
}

/// Dépôt, fiches (`id`, jalon, dépendance, lignes d'en-tête en plus), faux GitHub, faux Claude
/// Code et daemon d'un test du pilote. Renvoie aussi le dossier des traces, puis le dépôt.
fn pilot_world(
    name: &str,
    toml: &str,
    fiches: &[(&str, &str, &str, &str)],
) -> (Daemon, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("koudmen-it-{name}-gh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let r = root.display().to_string();
    // Faux GitHub : une PR par branche, la CI est rouge tant que `casse.txt` est là.
    script(
        &bin.join("gh"),
        &r##"#!/bin/bash
root='@R@'; o="$root/origin.git"
echo "$*" | head -1 >> "$root/gh.log"
[ -n "$GH_TOKEN" ] && { [ "$GH_TOKEN" = jeton-secret ] || exit 1; echo "$*" | head -1 >> "$root/robot.log"; }
case "$1 $2" in
  "api user") echo moi ;;
  "auth token") [ "$4" = robot ] && echo jeton-secret || exit 1 ;;
  "api repos/"*reactions) echo "$2" >> "$root/pouces.log" ;;
  "api repos/"*) cat "$root/comments.json" 2>/dev/null || echo '[]' ;;
  "issue create") echo "https://github.com/o/r/issues/9" ;;
  "issue pin") ;;
  "issue edit") echo "$5" > "$root/tableau.md" ;;
  "issue comment") echo "$5" >> "$root/annonces.log" ;;
  "release view") exit 1 ;;
  "release create")
    [ "$5" = "$(git -C "$o" rev-parse main)" ] || { echo "cible $5" >&2; exit 1; }
    echo "$*" >> "$root/release.log"; echo "https://github.com/o/r/releases/tag/$3" ;;
  "pr create")
    while [ $# -gt 0 ]; do [ "$1" = --head ] && b=$2; shift; done
    n=$(( $(ls "$root"/pr.* 2>/dev/null | wc -l) + 1 ))
    echo "$b" > "$root/pr.$n"
    echo "https://github.com/o/r/pull/$n" ;;
  "pr view")
    if [ "$5" = mergeCommit ]; then git -C "$o" rev-parse main; exit; fi
    state=OPEN; ci=SUCCESS; run=COMPLETED
    # CI lente : tant que ce fichier est là, rien n'est fini.
    if [ -f "$root/ci-lente" ]; then ci=; run=IN_PROGRESS; fi
    if [ -f "$root/merged.$3" ]; then state=MERGED; head=$(cat "$root/merged.$3")
    else
      b=$(cat "$root/pr.$3"); head=$(git -C "$o" rev-parse "$b")
      git -C "$o" cat-file -e "$b:casse.txt" 2>/dev/null && { ci=FAILURE; run=COMPLETED; }
    fi
    echo "{\"number\":$3,\"url\":\"https://github.com/o/r/pull/$3\",\"state\":\"$state\",\"mergeable\":\"MERGEABLE\",\"mergeStateStatus\":\"CLEAN\",\"reviewDecision\":\"\",\"headRefOid\":\"$head\",\"comments\":[],\"reviews\":[],\"statusCheckRollup\":[{\"__typename\":\"CheckRun\",\"name\":\"tests\",\"status\":\"$run\",\"conclusion\":\"$ci\"}]}" ;;
  "pr merge")
    b=$(cat "$root/pr.$3"); head=$(git -C "$o" rev-parse "$b")
    if [ "$5" = --match-head-commit ] && [ "$6" != "$head" ]; then echo "tête $head" >&2; exit 1; fi
    rm -rf "$root/m"; git clone -q -b main "$o" "$root/m"
    git -C "$root/m" -c user.name=t -c user.email=t@t merge -q --no-ff -m "PR $3" "origin/$b" >&2 || exit 1
    git -C "$root/m" push -q origin main >&2 || exit 1
    echo "$head" > "$root/merged.$3" ;;
  *) echo "faux gh : $*" >&2; exit 1 ;;
esac
"##
        .replace("@R@", &r),
    );
    // Faux Claude Code : hooks lus dans `--settings`, comme le vrai. Écrit pour le bash 3.2 et le
    // sed de macOS (pas de `case` dans `$(…)`, pas de `\|`).
    script(
        &bin.join("claude"),
        &r##"#!/bin/bash
root='@R@'; prev=
for a in "$@"; do [ "$prev" = --settings ] && settings=$a; prev=$a; done
echo "$*" >> "$root/claude.log"
cmd=$(printf %s "$settings" | sed -E 's/.*"command":"((\\.|[^"\\])*)".*/\1/; s/\\"/"/g')
hook() { printf '{"hook_event_name":"%s"}' "$1" | eval "$cmd"; }
lit() { while read -r l; do [[ $l = *"$1"* ]] && break; done; echo "lu: $1" >> "$root/messages.log"; hook UserPromptSubmit; }
case $prev in "Tu es le relecteur"*)
  echo "Date écrite en dur."; echo "VERDICT: CORRECTIONS"; exit ;;
"Tu es le bureau"*)
  hook UserPromptSubmit
  f=docs/taches/M1/C.md
  c() { git add docs/taches; git -c user.name=b -c user.email=b@b commit -qm "$1"; }
  case $prev in
    *"L'agent de la fiche C"*)
      # Le premier essai ne donne rien : le pilote en fait un second, qui te laisse la décision.
      if [ -f "$root/essai" ]; then
        sed -i.bak "s/^statut: .*/statut: en_attente/" "$f"; rm -f "$f.bak"
        printf '\n## Questions\n\nDate courte ou ISO ? Je recommande ISO.\n' >> "$f"; c "Question au porteur"
      fi
      touch "$root/essai" ;;
    *"Le porteur a tranché"*)
      # Limite d'usage dont l'heure de reprise vient de passer : le pilote doit le relancer.
      at=$(date -v-2M '+%I:%M%p' 2>/dev/null || date -d '2 minutes ago' '+%I:%M%p')
      echo "Usage limit reached · limit resets $at"
      read -r l; echo "bureau: $l" >> "$root/messages.log"
      hook UserPromptSubmit
      rep=$(printf '%s' "$prev" | sed -n '/^<<<REPONSE/,/^REPONSE/p' | sed '1d;$d')
      printf -- '---\nid: C\nlot: M1\ntitre: Fiche C\nstatut: a_faire\ndepend_de: [B]\n---\n\nFormat : %s\n' "$rep" > "$f"
      c "Décision" ;;
    *"déborde du plan"*)
      echo x > docs/taches/M1/E.md; echo x > code.rs; git add code.rs; c "Trop large" ;;
    *) if [ -f "$root/relu" ]; then
      printf -- '---\nid: E\nlot: M1\ntitre: Fiche E\nstatut: a_faire\ndepend_de: [Z]\n---\n\nFaire E.\n' > docs/taches/M1/E.md
      c "Fiche E"; hook Stop
      # Corrige sans commiter, commite à la relance, puis ne fait plus rien.
      lit "Date écrite"; echo "Date lue." >> docs/taches/M1/E.md; hook Stop
      lit "pas commitées"; c "Corrige"; hook Stop
      lit "Date écrite"
    fi ;;
  esac
  hook Stop
  while read -r l; do :; done; exit ;;
esac
if [ "$1" = --resume ]; then
  # Conversation reprise pour une correction : le commit fautif est arrivé par GitHub.
  b=$(git branch --show-current); pwd >> "$root/reprises.log"
  # La première Entrée se perd, comme dans un agent qui finit de démarrer.
  read -r l; read -r _; echo "reprise: $l" >> "$root/messages.log"
  hook UserPromptSubmit
  git fetch -q origin "$b"; git -c user.name=a -c user.email=a@a merge -q FETCH_HEAD
  git rm -q casse.txt; git -c user.name=a -c user.email=a@a commit -qm "Corrige"
  hook Stop
  while read -r l; do :; done; exit
fi
f=$(printf '%s' "$prev" | sed -n '1s/^[^`]*`\([^`]*\)`.*/\1/p')
id=$(sed -n 's/^id: //p' "$f")
commit() { git add -A; git -c user.name=a -c user.email=a@a commit -qm "$1"; }
status() { sed -i.bak "s/^statut: .*/statut: $1/" "$f"; rm -f "$f.bak"; }
finish() { status faite; echo ok > "$id.txt"; commit "Fiche $id"; fini=1; }
hook UserPromptSubmit
case $id in
  A|F) finish ;;
  B|C) ;;
  D) printf '# Changelog\n\n## [0.1.0]\n\n- Tout\n' > CHANGELOG.md
     echo x > casse.txt; finish; fini= ;;
esac
hook Stop
while read -r l; do
  echo "$id: $l" >> "$root/messages.log"
  [ -n "$fini" ] && continue
  hook UserPromptSubmit
  n=$((n+1))
  # C s'arrête sans rien faire avant sa question, puis avant de finir : deux relances.
  case $id$n in
    D*) git rm -q casse.txt; commit "Corrige"; fini=1 ;;
    C1) status bloquee; printf '\n## Questions\n\nQuel format de date ?\n' >> "$f"; commit "Question"
        echo brouillon > brouillon.txt ;;
    C2) ;;
    *) finish ;;
  esac
  hook Stop
done
"##
        .replace("@R@", &r),
    );

    let repo = temp_repo(name);
    std::fs::write(repo.join("koudmen.toml"), toml).expect("toml");
    for (id, lot, dep, extra) in fiches {
        let dir = repo.join("docs/taches").join(lot);
        std::fs::create_dir_all(&dir).expect("dossier");
        std::fs::write(
            dir.join(format!("{id}.md")),
            format!("---\nid: {id}\nlot: {lot}\ntitre: Fiche {id}\nstatut: a_faire\ndepend_de: [{dep}]\n{extra}---\n\nFaire {id}.\n"),
        )
        .expect("fiche");
    }
    // Koudmen fusionne lui-même la réponse du bureau dans la branche de l'agent.
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["config", "user.email", "t@t"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "Plan"]);
    git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    let origin = root.join("origin.git");
    git(
        &repo,
        &["remote", "add", "origin", &origin.to_string_lossy()],
    );
    git(&repo, &["push", "-q", "origin", "main"]);

    let data = std::env::temp_dir().join(format!("koudmen-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    (pilot_daemon(&root, data), root, repo)
}

/// Deux ateliers : A et F (iOS) dans l'un, B dans l'autre, en même temps. F part pendant la CI de A ;
/// quand celle-ci casse, l'agent de A revient dans son atelier, pas dans le premier.
#[test]
fn ateliers_work_side_by_side() {
    let (d, root, repo) = pilot_world(
        "ateliers",
        "[projet]\nvalidation = \"publication\"\n[pilote]\nseuil_fiches = 0\n\
         [worktrees]\nfixes = true\n\
         [worktrees.ateliers.ios]\nsi = { couche = \"ios\" }\nsauf = { pile = \"oui\" }\n",
        &[
            ("A", "M1", "", "couche: ios\n"),
            ("B", "M1", "", "couche: ios\npile: oui\n"),
            ("F", "M1", "", "couche: ios\n"),
        ],
    );
    let slow = root.join("ci-lente");
    std::fs::write(&slow, "").expect("CI lente");
    let repo_path = repo.canonicalize().expect("dépôt");
    let ios = repo_path.with_file_name("repo-atelier-ios");
    let main = repo_path.with_file_name("repo-atelier");
    let mut cmd = d.connect();
    let project_id = add_project(&mut cmd, &repo);
    let on = Request::Pilot {
        project_id,
        action: koudmen_proto::PilotAction::On,
    };
    assert!(matches!(call(&mut cmd, &on), Response::Plan { .. }));
    let mut wait = |what: &str, ok: &dyn Fn(&[SessionSummary]) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            let Response::Sessions { sessions } = call(&mut cmd, &Request::ListSessions) else {
                panic!("sessions");
            };
            if ok(&sessions) {
                return sessions;
            }
            assert!(Instant::now() < deadline, "{what} : {sessions:#?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let of = |l: &[SessionSummary], fiche: &str| -> Option<SessionSummary> {
        l.iter()
            .find(|s| s.fiche.as_deref() == Some(fiche))
            .cloned()
    };
    let list = wait("trois PR en CI", &|l| {
        ["A", "B", "F"]
            .iter()
            .all(|f| of(l, f).is_some_and(|s| s.state == SessionState::PrOpen && s.pr.is_some()))
    });
    let (a, b, f) = (of(&list, "A"), of(&list, "B"), of(&list, "F"));
    let (a, b, f) = (a.expect("A"), b.expect("B"), f.expect("F"));
    assert_eq!((&b.worktree, &f.worktree), (&main, &ios));
    let parked = a.worktree.parent().and_then(|p| p.file_name());
    assert_eq!(parked, Some("retenues-ios".as_ref()), "{a:?}");
    assert!(a.worktree.join("A.txt").exists());

    let other = root.join("autre");
    let origin = root.join("origin.git");
    let from = origin.to_string_lossy();
    git(&root, &["clone", "-q", "-b", &a.branch, &from, "autre"]);
    std::fs::write(other.join("casse.txt"), "x").expect("casse");
    git(&other, &["add", "."]);
    git(&other, &["commit", "-qm", "Casse"]);
    git(&other, &["push", "-q", "origin", &a.branch]);
    wait("A revenue", &|l| {
        root.join("reprises.log").exists()
            && of(l, "A").is_some_and(|a| a.state == SessionState::PrOpen && a.worktree == ios)
    });
    let log = std::fs::read_to_string(root.join("reprises.log")).expect("reprises");
    assert!(log.trim().ends_with("repo-atelier-ios"), "{log}");

    std::fs::remove_file(&slow).expect("CI finie");
    wait("tout est mergé", &|l| {
        l.iter().all(|s| s.state == SessionState::Done)
    });
    let files = git(&origin, &["ls-tree", "--name-only", "main"]);
    for f in ["A.txt", "B.txt", "F.txt"] {
        assert!(files.contains(f), "{f} absent : {files}");
    }
    assert!(!files.contains("casse.txt"));
}

/// Worktree fixe : A, sensible, attend sa validation et laisse la place à B. Sa CI casse alors
/// qu'elle est mise de côté : son agent revient dans le même dossier, une fois B mergée.
#[test]
fn fixed_worktree_serves_one_fiche_after_another() {
    use koudmen_proto::{PilotAction, Plan};
    let (d, root, repo) = pilot_world(
        "fixe",
        "[projet]\nfusion = \"merge\"\n\n[pilote]\nseuil_fiches = 0\n\n[worktrees]\nfixes = true\n\
         copier = [\".env\"]\npreparation = \"cat .env >> ../prep.log\"\n",
        &[("A", "M1", "", "sensible: oui\n"), ("B", "M1", "", "")],
    );
    std::fs::write(repo.join(".git/info/exclude"), ".env\n").expect("exclude");
    std::fs::write(repo.join(".env"), "SECRET=1\n").expect("env");
    let slot = repo
        .canonicalize()
        .expect("dépôt")
        .with_file_name("repo-atelier");
    let origin = root.join("origin.git");
    let merged = |n: u32| root.join(format!("merged.{n}")).exists();
    let mut cmd = d.connect();
    let project = add_project(&mut cmd, &repo);
    let mut pilot = |action| {
        let project_id = project.clone();
        call(&mut cmd, &Request::Pilot { project_id, action })
    };
    assert!(matches!(pilot(PilotAction::On), Response::Plan { .. }));

    let mut query = d.connect();
    let mut wait = |what: &str, ok: &dyn Fn(&Plan, &[SessionSummary]) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            let Response::Sessions { sessions } = call(&mut query, &Request::ListSessions) else {
                panic!("sessions");
            };
            let r = Request::ListFiches {
                project_id: project.clone(),
                refresh: false,
            };
            let Response::Plan { plan } = call(&mut query, &r) else {
                panic!("plan");
            };
            if ok(&plan, &sessions) {
                return sessions;
            }
            assert!(
                Instant::now() < deadline,
                "{what} : {:#?}\n{sessions:#?}",
                plan.pilot
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let of = |l: &[SessionSummary], fiche: &str| -> Option<SessionSummary> {
        l.iter()
            .find(|s| s.fiche.as_deref() == Some(fiche))
            .cloned()
    };

    let list = wait("B lancée", &|_, l| of(l, "B").is_some());
    let (a, b) = (of(&list, "A").expect("A"), of(&list, "B").expect("B"));
    assert_eq!(b.worktree, slot);
    assert_ne!(a.worktree, slot);
    let waiting = [SessionState::PrOpen, SessionState::ReadyToMerge];
    assert!(waiting.contains(&a.state), "{a:?}");
    assert!(slot.join(".env").exists() && a.worktree.join("A.txt").exists());

    // Un commit arrivé par GitHub casse la CI de A.
    let other = root.join("autre");
    git(
        &root,
        &[
            "clone",
            "-q",
            "-b",
            &a.branch,
            &origin.to_string_lossy(),
            "autre",
        ],
    );
    std::fs::write(other.join("casse.txt"), "x").expect("casse");
    git(&other, &["add", "."]);
    git(&other, &["commit", "-qm", "Casse"]);
    git(&other, &["push", "-q", "origin", &a.branch]);

    wait("A corrigée, dans le worktree fixe", &|p, l| {
        merged(2)
            && root.join("reprises.log").exists()
            && of(l, "A")
                .is_some_and(|a| a.state == SessionState::ReadyToMerge && a.worktree == slot)
            && p.pilot
                .questions
                .iter()
                .any(|q| q.fiche == "A" && q.can_validate)
    });
    assert!(!merged(1), "PR sensible mergée sans validation");
    assert!(matches!(
        pilot(PilotAction::Validate {
            id: Some("A".into())
        }),
        Response::Plan { .. }
    ));
    wait("A mergée", &|_, l| {
        merged(1) && of(l, "A").is_some_and(|a| a.state == SessionState::Done)
    });

    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    // Une préparation par fiche, ni à la reprise ni pour le bureau (qui a son worktree).
    let r = Request::StartPlanning {
        project_id: project.clone(),
        note: None,
        cols: 80,
        rows: 24,
    };
    let r = call(&mut cmd, &r);
    assert!(!matches!(r, Response::Error { .. }), "{r:?}");
    wait("bureau lancé", &|_, l| {
        l.iter()
            .any(|s| s.planning && s.state != SessionState::Preparing)
    });
    assert_eq!(
        read(repo.with_file_name("prep.log")),
        "SECRET=1\nSECRET=1\n"
    );
    assert!(
        read(root.join("reprises.log"))
            .trim()
            .ends_with("repo-atelier")
    );
    assert!(read(root.join("messages.log")).contains("reprise: "));
    let main = git(&origin, &["ls-tree", "--name-only", "main"]);
    assert!(main.contains("A.txt") && main.contains("B.txt") && !main.contains("casse.txt"));
    // Le worktree fixe reste, prêt pour la suite ; celui d'attente est parti.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !git(&slot, &["branch", "--show-current"]).is_empty() {
        assert!(Instant::now() < deadline, "branche de A encore là");
        std::thread::sleep(Duration::from_millis(100));
    }
    let trees = git(&repo, &["worktree", "list"]);
    assert_eq!(trees.lines().count(), 3, "{trees}");
    assert!(trees.contains("repo-bureau"), "{trees}");
}

/// Le daemon redémarre pendant qu'un agent attend la réponse à sa question : il attend toujours,
/// et personne ne lui dit de continuer sans elle.
#[test]
fn blocked_agent_still_waits_after_a_restart() {
    let (d, root, repo) = pilot_world(
        "coupure",
        "[pilote]\nseuil_fiches = 0\nbureau_par_jour = 0\n",
        &[("C", "M1", "", "")],
    );
    let mut cmd = d.connect();
    let project_id = add_project(&mut cmd, &repo);
    let on = Request::Pilot {
        project_id: project_id.clone(),
        action: koudmen_proto::PilotAction::On,
    };
    assert!(matches!(call(&mut cmd, &on), Response::Plan { .. }));
    let asked = |d: &Daemon| {
        let mut cmd = d.connect();
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            let r = Request::ListFiches {
                project_id: project_id.clone(),
                refresh: false,
            };
            let Response::Plan { plan } = call(&mut cmd, &r) else {
                panic!("plan");
            };
            let mut q = plan.pilot.questions.iter();
            if q.any(|q| q.fiche == "C" && q.text.contains("Quel format de date ?")) {
                return;
            }
            assert!(Instant::now() < deadline, "{:#?}", plan.pilot);
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    asked(&d);
    let d = pilot_daemon(&root, d.terminate());
    asked(&d);
    // Une consigne serait tapée une fois l'agent prêt (1,5 s sans sortie).
    std::thread::sleep(Duration::from_secs(4));
    let told = std::fs::read_to_string(root.join("messages.log")).unwrap_or_default();
    assert!(!told.contains("Continue"), "{told}");
}

/// Le relecteur refuse le plan. Le bureau corrige sans commiter : il est relancé. Il ne corrige pas
/// la seconde fois : l'avis t'est montré, et tu peux valider quand même. Un reste de travail dans
/// son worktree l'empêche ensuite de repartir : le pilote le dit.
#[test]
fn plan_refused_by_the_reviewer_is_not_forgotten() {
    use koudmen_proto::PilotAction;
    let (d, root, repo) = pilot_world(
        "relu",
        "[review]\n\n[projet]\nfusion = \"merge\"\n\n[pilote]\nseuil_fiches = 5\n\n\
         [worktrees]\nfixes = true\n",
        &[("A", "M1", "Z", "")],
    );
    std::fs::write(root.join("relu"), "").expect("scénario");
    let mut cmd = d.connect();
    let project_id = add_project(&mut cmd, &repo);
    let mut pilot = |action| {
        let project_id = project_id.clone();
        call(&mut cmd, &Request::Pilot { project_id, action })
    };
    assert!(matches!(pilot(PilotAction::On), Response::Plan { .. }));
    let mut query = d.connect();
    let mut asked = |what: &str| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let r = Request::ListFiches {
                project_id: project_id.clone(),
                refresh: false,
            };
            let Response::Plan { plan } = call(&mut query, &r) else {
                panic!("plan");
            };
            let mut q = plan.pilot.questions.iter();
            if let Some(q) = q.find(|q| q.text.contains(what)) {
                return q.clone();
            }
            assert!(Instant::now() < deadline, "{what} : {:#?}", plan.pilot);
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let q = asked("sans rien commiter");
    assert!(
        q.can_validate && q.text.contains("Date écrite en dur."),
        "{q:?}"
    );
    let told = std::fs::read_to_string(root.join("messages.log")).unwrap_or_default();
    let turns = ["lu: Date écrite", "lu: pas commitées", "lu: Date écrite"];
    assert_eq!(told.lines().collect::<Vec<_>>(), turns);
    let origin = root.join("origin.git");
    let bureau = repo
        .canonicalize()
        .expect("dépôt")
        .with_file_name("repo-bureau");
    std::fs::write(bureau.join("reste.txt"), "x").expect("reste");
    let r = pilot(PilotAction::Validate { id: None });
    assert!(matches!(r, Response::Plan { .. }), "{r:?}");
    assert!(git(&origin, &["show", "main:docs/taches/M1/E.md"]).contains("Date lue."));
    asked("contient du travail non commité");
    assert!(bureau.join("reste.txt").exists());
}

/// Compte dédié inconnu de `gh` : le pilote le dit, et n'écrit jamais avec le compte de
/// l'utilisateur, ni sur le tableau de bord ni pour ouvrir une PR.
#[test]
fn unknown_account_never_falls_back() {
    let (d, root, repo) = pilot_world(
        "compte",
        "[pilote]\nseuil_fiches = 0\ntableau = true\ncompte = \"absent\"\n",
        &[("A", "M1", "", "")],
    );
    let mut cmd = d.connect();
    let project_id = add_project(&mut cmd, &repo);
    let on = Request::Pilot {
        project_id: project_id.clone(),
        action: koudmen_proto::PilotAction::On,
    };
    assert!(matches!(call(&mut cmd, &on), Response::Plan { .. }));
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        let r = Request::ListFiches {
            project_id: project_id.clone(),
            refresh: false,
        };
        let Response::Plan { plan } = call(&mut cmd, &r) else {
            panic!("plan");
        };
        let said = |fiche: &str| {
            let mut q = plan.pilot.questions.iter();
            q.any(|q| q.fiche == fiche && q.text.contains("« absent »"))
        };
        if said("tableau") && said("A") {
            break;
        }
        assert!(Instant::now() < deadline, "{:#?}", plan.pilot);
        std::thread::sleep(Duration::from_millis(100));
    }
    let calls = std::fs::read_to_string(root.join("gh.log")).expect("gh.log");
    assert!(
        !calls.contains("issue ") && !calls.contains("pr create"),
        "{calls}"
    );
}

/// Mode pilote, de bout en bout : quatre fiches s'enchaînent sans clic. A est sensible : sa PR
/// attend la validation, et B avec elle ; l'agent de B s'arrête avant la fin et est relancé ; C
/// pose une question et a droit à un essai de plus après la réponse ; D casse la CI et la corrige.
/// Koudmen pousse, ouvre les PR et merge ; chaque jalon attend la validation. La question et le
/// premier jalon se règlent par le tableau de bord (issue GitHub) ; D publie la version.
#[test]
fn pilot_chains_the_fiches() {
    use koudmen_proto::{PilotAction, PilotStatus, Plan};
    let (d, root, repo) = pilot_world(
        "pilote",
        "[projet]\nfusion = \"merge\"\neffort_bureau = \"high\"\n\n[agent]\ncommandes = [\"make *\"]\nmodele = \"haiku\"\neffort = \"low\"\n\n[pilote]\ntableau = true\ncompte = \"robot\"\nseuil_fiches = 1\nessais_par_fiche = 1\n",
        &[
            ("A", "M1", "", "sensible: oui\n"),
            ("B", "M1", "A", "effort: medium\n"),
            ("C", "M1", "B", ""),
            ("D", "M2", "C", "publication: oui\n"),
        ],
    );
    let origin = root.join("origin.git");
    let mut cmd = d.connect();
    let project = add_project(&mut cmd, &repo);
    let mut pilot = |action: PilotAction| {
        call(
            &mut cmd,
            &Request::Pilot {
                project_id: project.clone(),
                action,
            },
        )
    };
    assert!(matches!(pilot(PilotAction::Pause), Response::Error { .. }));
    let Response::Plan { plan } = pilot(PilotAction::On) else {
        panic!("pilote refusé");
    };
    assert_eq!(plan.pilot.status, PilotStatus::Running, "{:?}", plan.pilot);
    assert_eq!(plan.pilot.fiches_today, 1);

    // L'agent finit pendant une pause : rien n'est à toi, la suite attend la reprise.
    pilot(PilotAction::Pause);
    let mut query = d.connect();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let Response::Sessions { sessions } = call(&mut query, &Request::ListSessions) else {
            panic!("sessions");
        };
        if sessions[0].state == SessionState::WaitingForUser {
            break;
        }
        assert!(Instant::now() < deadline, "{sessions:#?}");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(5)); // Deux passages du pilote.
    let list = Request::ListFiches {
        project_id: project.clone(),
        refresh: false,
    };
    let Response::Plan { plan } = call(&mut query, &list) else {
        panic!("plan");
    };
    assert_eq!(plan.pilot.status, PilotStatus::Paused);
    assert_eq!(plan.pilot.questions, [], "{:?}", plan.pilot);
    pilot(PilotAction::On);

    let mut wait = |what: &str, ok: &dyn Fn(&Plan) -> bool| -> Plan {
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            let Response::Plan { plan } = call(
                &mut query,
                &Request::ListFiches {
                    project_id: project.clone(),
                    refresh: false,
                },
            ) else {
                panic!("plan");
            };
            if ok(&plan) {
                return *plan;
            }
            assert!(Instant::now() < deadline, "{what} : {:#?}", plan.pilot);
            std::thread::sleep(Duration::from_millis(200));
        }
    };

    // Réponses depuis GitHub : les commentaires d'un autre compte ne comptent pas.
    let comment = |list: &[(u64, &str, &str)]| {
        let json: Vec<_> = list
            .iter()
            .map(|(id, login, body)| {
                let at = format!("2026-12-22T10:00:{id:02}Z");
                serde_json::json!({ "id": id, "body": body, "user": { "login": login },
                    "created_at": at, "updated_at": at })
            })
            .collect();
        // Remplacé d'un coup : le faux `gh` ne lit jamais un fichier à moitié écrit.
        let tmp = root.join("comments.tmp");
        std::fs::write(&tmp, serde_json::Value::from(json).to_string()).expect("json");
        std::fs::rename(&tmp, root.join("comments.json")).expect("json");
    };
    let merged = |n: u32| root.join(format!("merged.{n}")).exists();

    // A est sensible : sa PR est verte, mais rien n'est mergé et B ne part pas sans validation.
    comment(&[(1, "intrus", "/valider A")]);
    let plan = wait("validation de A", &|p| {
        p.pilot.status == PilotStatus::Validation
    });
    let q = &plan.pilot.questions[0];
    assert!(q.fiche == "A" && q.can_validate, "{q:?}");
    assert!(q.text.contains("fiche sensible"), "{q:?}");
    assert_eq!(plan.pilot.awaiting, None, "le jalon n'est pas fini");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(root.join("tableau.md"))
        .is_ok_and(|t| t.contains("fiche sensible"))
    {
        assert!(Instant::now() < deadline, "motif absent du tableau de bord");
        std::thread::sleep(Duration::from_millis(100));
    }
    // Plusieurs pas du pilote et relevés de l'issue plus tard, elle est toujours retenue.
    std::thread::sleep(Duration::from_secs(5));
    let plan = wait("A retenue", &|_| true);
    assert_eq!(plan.pilot.status, PilotStatus::Validation);
    assert!(!merged(1), "PR sensible mergée sans validation");
    assert!(plan.fiche("B").expect("B").session_id.is_none());
    comment(&[(1, "intrus", "/valider A"), (2, "moi", "/valider A")]);

    // A et B mergées ; C est bloquée. Le bureau échoue une fois, puis te laisse la décision par
    // une PR « Plan » mergée seule.
    let plan = wait("décision sur C", &|p| {
        p.pilot.questions.iter().any(|q| q.decision)
    });
    let q = &plan.pilot.questions[0];
    assert_eq!(plan.pilot.questions.len(), 1, "{:?}", plan.pilot);
    assert_eq!(
        (q.fiche.as_str(), q.text.as_str(), q.can_validate),
        ("C", "Date courte ou ISO ? Je recommande ISO.", false)
    );
    assert!(merged(3), "PR du plan pas mergée");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(root.join("annonces.log"))
        .is_ok_and(|t| t.contains("Je recommande ISO."))
    {
        assert!(Instant::now() < deadline, "décision pas annoncée");
        std::thread::sleep(Duration::from_millis(100));
    }
    // Plusieurs pas du pilote plus tard, le jalon n'est toujours pas proposé à la validation.
    std::thread::sleep(Duration::from_secs(5));
    let plan = wait("décision ouverte", &|_| true);
    assert_eq!(plan.pilot.awaiting, None, "{:?}", plan.pilot);
    assert_eq!(plan.pilot.status, PilotStatus::Question);
    let bureaus = |what: &str| {
        std::fs::read_to_string(root.join("claude.log"))
            .unwrap_or_default()
            .matches(what)
            .count()
    };
    assert_eq!(bureaus("L'agent de la fiche C"), 2);
    assert!(matches!(
        pilot(PilotAction::Validate { id: None }),
        Response::Error { .. }
    ));
    assert!(merged(1) && merged(2));
    comment(&[(3, "intrus", "/stop"), (4, "moi", "ISO 8601")]);

    // Dernière fiche du jalon : la PR est prête mais attend la validation, et D ne part pas.
    let plan = wait("jalon M1", &|p| p.pilot.awaiting.as_deref() == Some("M1"));
    assert_eq!(plan.pilot.status, PilotStatus::Validation);
    assert!(plan.fiche("D").expect("D").session_id.is_none());
    comment(&[
        (3, "intrus", "/stop"),
        (4, "moi", "ISO 8601"),
        (5, "moi", "/valider"),
    ]);

    // D : CI rouge, corrigée par l'agent, puis jalon M2.
    let plan = wait("jalon M2", &|p| p.pilot.awaiting.as_deref() == Some("M2"));
    let q = &plan.pilot.questions[0];
    assert!(q.can_validate && q.fiche == "D", "{q:?}");
    assert_eq!(plan.pilot.fiches_today, 4);
    assert!(matches!(
        pilot(PilotAction::Validate {
            id: Some("M2".into())
        }),
        Response::Plan { .. }
    ));
    let plan = wait("fin du plan", &|p| {
        p.pilot.status == PilotStatus::Idle && p.pilot.detail.is_some()
    });
    assert_eq!(plan.pilot.detail.as_deref(), Some("version v0.1.0 publiée"));
    assert!(plan.pilot.dashboard.is_some());
    assert!(plan.pilot.questions.is_empty(), "{:?}", plan.pilot);

    let log = |f: &str| std::fs::read_to_string(root.join(f)).unwrap_or_default();
    let release = log("release.log");
    assert_eq!(release.matches("release create v0.1.0").count(), 1);
    assert!(release.contains("- Tout"), "{release}");
    assert_eq!(log("pouces.log").lines().count(), 3, "trois ordres suivis");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !log("annonces.log").contains("Version **v0.1.0** publiée")
        || !log("tableau.md").contains("| M2 | 1 | 1 |")
    {
        assert!(Instant::now() < deadline, "{}", log("tableau.md"));
        std::thread::sleep(Duration::from_millis(100));
    }
    let announced = log("annonces.log");
    assert!(!announced.contains("Quel format de date ?"), "{announced}");
    assert_eq!(announced.matches("Je recommande ISO.").count(), 1);
    assert!(!announced.contains("Usage limit"), "{announced}");
    // Ta réponse est passée par le bureau, puis dans la branche de C, avec son code commencé.
    assert_eq!(bureaus("Le porteur a tranché"), 1);
    assert!(bureaus("Il ne reste presque plus de fiches") >= 1);
    assert!(git(&origin, &["show", "main:docs/taches/M1/C.md"]).contains("Format : ISO 8601"));
    assert!(git(&origin, &["show", "main:brouillon.txt"]).contains("brouillon"));
    let merges = log("gh.log")
        .lines()
        .filter(|l| l.starts_with("pr merge") && l.contains("--merge --match-head-commit"))
        .count();
    assert_eq!(merges, 6, "{}", log("gh.log"));
    let main = git(&origin, &["ls-tree", "--name-only", "main"]);
    for f in ["A.txt", "B.txt", "C.txt", "D.txt"] {
        assert!(main.contains(f), "{main}");
    }
    assert!(!main.contains("casse.txt"));
    // Le compte dédié écrit le tableau de bord et les PR, te mentionne, et son jeton ne fuit pas.
    let writes = |l: &&str| {
        l.starts_with("issue ")
            || l.contains("/reactions")
            || l.starts_with("pr create")
            || l.starts_with("pr merge")
    };
    // Le daemon tourne encore, et le faux `gh` écrit dans `gh.log` avant `robot.log` : une lecture
    // entre les deux verrait un appel de trop.
    let deadline = Instant::now() + Duration::from_secs(10);
    let calls = loop {
        let calls = log("gh.log");
        let robot = log("robot.log");
        assert!(robot.lines().all(|l| writes(&l)), "{robot}");
        let (by_robot, all) = (robot.lines().count(), calls.lines().filter(writes).count());
        if by_robot == all {
            break calls;
        }
        assert!(Instant::now() < deadline, "{by_robot} sur {all} : {calls}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        announced.contains("@moi\n**C** : Date courte ou ISO"),
        "{announced}"
    );
    let daemon = std::fs::read_to_string(d.data.join("koudmend.log")).expect("journal");
    assert!(!calls.contains("jeton-secret") && !daemon.contains("jeton-secret"));
    // Permissions de l'agent : modifications acceptées, commandes du projet, jamais de push.
    let args = log("claude.log");
    assert!(args.contains("--permission-mode acceptEdits"), "{args}");
    assert!(args.contains("Bash(make *)") && args.contains("Bash(git push *)"));
    // Modèle et effort : ceux du projet, sauf si la fiche en demande d'autres.
    for wanted in [
        "--model haiku --effort low",
        "--model haiku --effort medium",
        "--model opus --effort high",
    ] {
        assert!(args.contains(wanted), "{wanted} : {args}");
    }
    let messages = log("messages.log");
    for m in [
        "Personne n'est devant",
        "Ta question a sa réponse",
        "bureau: ",
        "Continue là où tu en étais",
        "La CI de la PR #6",
    ] {
        assert!(messages.contains(m), "{messages}");
    }

    // Une PR du bureau qui sort du plan et des fiches attend ta validation.
    let text = "déborde du plan".into();
    assert!(matches!(
        pilot(PilotAction::Correct { text }),
        Response::Plan { .. }
    ));
    let plan = wait("plan retenu", &|p| {
        p.pilot.questions.iter().any(|q| q.can_validate)
    });
    let q = &plan.pilot.questions[0];
    assert_eq!(q.fiche, "plan");
    assert!(q.text.contains("elle change `code.rs`"), "{q:?}");
    assert!(!merged(7));
}
