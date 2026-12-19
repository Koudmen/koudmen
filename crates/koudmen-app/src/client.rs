//! Connexions au daemon : commandes (bloquantes, courtes) et flux terminal.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use koudmen_proto::{PROTOCOL_VERSION, Request, Response, SessionSummary, TerminalInput};

const TIMEOUT: Duration = Duration::from_secs(3);

/// Ce que l'interface sait du daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    Connected { version: String },
    Unreachable { error: String },
}

fn connect(addr: &str) -> io::Result<BufReader<TcpStream>> {
    let sock = addr
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::other(format!("adresse invalide : {addr}")))?;
    let stream = TcpStream::connect_timeout(&sock, TIMEOUT)?;
    stream.set_nodelay(true)?;
    Ok(BufReader::new(stream))
}

fn send_line<T: serde::Serialize>(stream: &mut TcpStream, msg: &T) -> io::Result<()> {
    let mut out = serde_json::to_vec(msg).map_err(io::Error::other)?;
    out.push(b'\n');
    stream.write_all(&out)
}

fn call(conn: &mut BufReader<TcpStream>, request: &Request) -> io::Result<Response> {
    send_line(conn.get_mut(), request)?;
    let mut reply = String::new();
    if conn.read_line(&mut reply)? == 0 {
        return Err(io::Error::other("le daemon a fermé la connexion"));
    }
    match serde_json::from_str(&reply).map_err(io::Error::other)? {
        Response::Error { message } => Err(io::Error::other(message)),
        response => Ok(response),
    }
}

/// Ouvre une connexion et la salue ; renvoie la version du daemon.
fn hello(addr: &str) -> io::Result<(BufReader<TcpStream>, String)> {
    let mut conn = connect(addr)?;
    conn.get_ref().set_read_timeout(Some(TIMEOUT))?;
    match call(
        &mut conn,
        &Request::Hello {
            protocol: PROTOCOL_VERSION,
        },
    )? {
        Response::Welcome { daemon_version, .. } => Ok((conn, daemon_version)),
        other => Err(io::Error::other(format!("réponse inattendue : {other:?}"))),
    }
}

/// Un aller-retour complet : état de la connexion et liste des sessions.
pub fn poll(addr: &str) -> (ConnState, Vec<SessionSummary>) {
    let result = hello(addr).and_then(|(mut conn, version)| {
        match call(&mut conn, &Request::ListSessions)? {
            Response::Sessions { sessions } => Ok((version, sessions)),
            other => Err(io::Error::other(format!("réponse inattendue : {other:?}"))),
        }
    });
    match result {
        Ok((version, sessions)) => (ConnState::Connected { version }, sessions),
        Err(err) => (
            ConnState::Unreachable {
                error: err.to_string(),
            },
            Vec::new(),
        ),
    }
}

/// Requête simple sur une connexion neuve (création, arrêt).
pub fn request(addr: &str, request: &Request) -> io::Result<Response> {
    let (mut conn, _) = hello(addr)?;
    // La création d'une session lance git : on laisse plus de temps.
    conn.get_ref()
        .set_read_timeout(Some(Duration::from_secs(60)))?;
    call(&mut conn, request)
}

/// Lance le `koudmend` livré à côté de l'interface (macOS, Linux). Sous Windows, le daemon
/// tourne dans WSL2 et se lance à la main. Le daemon survit à la fermeture de l'interface.
pub fn spawn_bundled_daemon(addr: &str) -> bool {
    if cfg!(windows) {
        return false;
    }
    let Some(daemon) = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("koudmend"))
        .filter(|d| d.is_file())
    else {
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

pub fn attach(addr: &str, id: &str) -> io::Result<TerminalStream> {
    let (mut conn, _) = hello(addr)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use koudmen_proto::SessionState;
    use std::net::TcpListener;

    #[test]
    fn unreachable_daemon_is_reported() {
        // Un port qu'on vient de libérer : personne n'écoute.
        let addr = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("port")
            .to_string();
        let (state, sessions) = poll(&addr);
        assert!(matches!(state, ConnState::Unreachable { .. }), "{state:?}");
        assert!(sessions.is_empty());
    }

    #[test]
    fn connected_daemon_lists_sessions() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut conn = BufReader::new(stream);
            let replies = [
                Response::Welcome {
                    protocol: PROTOCOL_VERSION,
                    daemon_version: "9.9".into(),
                },
                Response::Sessions {
                    sessions: vec![SessionSummary {
                        id: "a".into(),
                        title: "A".into(),
                        branch: "koudmen/a".into(),
                        worktree: "/w/a".into(),
                        state: SessionState::Running,
                        agent: "claude".into(),
                        started_at: 0,
                    }],
                },
            ];
            for reply in replies {
                let mut line = String::new();
                conn.read_line(&mut line).expect("read");
                send_line(conn.get_mut(), &reply).expect("write");
            }
        });
        let (state, sessions) = poll(&addr);
        assert_eq!(
            state,
            ConnState::Connected {
                version: "9.9".into()
            }
        );
        assert_eq!(sessions[0].id, "a");
    }
}
