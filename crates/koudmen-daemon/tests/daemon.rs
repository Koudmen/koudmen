//! Intégration : koudmend sur un port libre, faux agent bash, flux terminal aller-retour.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use koudmen_proto::{PROTOCOL_VERSION, Request, Response, SessionState, TerminalInput};

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_addr() -> String {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind");
    l.local_addr().expect("addr").to_string()
}

fn temp_repo(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("koudmen-it-{name}-{}", std::process::id()));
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

fn connect(addr: &str) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match TcpStream::connect(addr) {
            Ok(s) => {
                s.set_read_timeout(Some(Duration::from_secs(10)))
                    .expect("timeout");
                return s;
            }
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => panic!("daemon injoignable : {e}"),
        }
    }
}

fn line<T: serde::Serialize>(s: &mut TcpStream, msg: &T) {
    let mut out = serde_json::to_vec(msg).expect("json");
    out.push(b'\n');
    s.write_all(&out).expect("write");
}

fn call(r: &mut BufReader<TcpStream>, req: &Request) -> Response {
    line(r.get_mut(), req);
    let mut reply = String::new();
    r.read_line(&mut reply).expect("read");
    serde_json::from_str(&reply).expect("réponse JSON")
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

fn hello(r: &mut BufReader<TcpStream>) {
    assert!(matches!(
        call(
            r,
            &Request::Hello {
                protocol: PROTOCOL_VERSION
            }
        ),
        Response::Welcome { .. }
    ));
}

#[test]
fn fake_agent_session_round_trip() {
    let addr = free_addr();
    let repo = temp_repo("round-trip");
    let _daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_koudmend"))
            .args([
                "--addr",
                &addr,
                "--",
                "bash",
                "-c",
                "echo bonjour; read x; echo reçu:$x",
            ])
            .spawn()
            .expect("lancement de koudmend"),
    );

    let mut cmd = BufReader::new(connect(&addr));
    hello(&mut cmd);
    let created = call(
        &mut cmd,
        &Request::CreateSession {
            repo_path: repo.clone(),
            base_branch: "main".into(),
            title: "Essai intégration".into(),
            cols: 80,
            rows: 24,
        },
    );
    let Response::SessionCreated { session } = created else {
        panic!("création refusée : {created:?}");
    };
    assert_eq!(session.state, SessionState::Running);
    assert_eq!(session.branch, "koudmen/essai-int-gration");
    assert!(Path::new(&session.worktree).join(".git").exists());

    let mut term = BufReader::new(connect(&addr));
    hello(&mut term);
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

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let Response::Sessions { sessions } = call(&mut cmd, &Request::ListSessions) else {
            panic!("ListSessions");
        };
        if sessions[0].state == SessionState::Done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "état final : {:?}",
            sessions[0].state
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // Un nouveau client qui s'attache après coup reçoit l'historique.
    let mut late = BufReader::new(connect(&addr));
    hello(&mut late);
    call(&mut late, &Request::AttachTerminal { id: session.id });
    let mut replay = Vec::new();
    read_until(&mut late, "reçu:salut", &mut replay);
}

#[test]
fn stop_session_marks_it_stopped() {
    let addr = free_addr();
    let repo = temp_repo("stop");
    let _daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_koudmend"))
            .args(["--addr", &addr, "--", "sleep", "60"])
            .spawn()
            .expect("lancement"),
    );
    let mut cmd = BufReader::new(connect(&addr));
    hello(&mut cmd);
    let Response::SessionCreated { session } = call(
        &mut cmd,
        &Request::CreateSession {
            repo_path: repo,
            base_branch: "main".into(),
            title: "stop".into(),
            cols: 80,
            rows: 24,
        },
    ) else {
        panic!("création");
    };
    assert_eq!(
        call(&mut cmd, &Request::StopSession { id: session.id }),
        Response::Ok
    );
    std::thread::sleep(Duration::from_millis(300));
    let Response::Sessions { sessions } = call(&mut cmd, &Request::ListSessions) else {
        panic!();
    };
    assert_eq!(sessions[0].state, SessionState::Stopped);
}
