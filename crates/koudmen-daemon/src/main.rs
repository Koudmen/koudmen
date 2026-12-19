//! koudmend — daemon Koudmen : sessions d'agents dans des worktrees, terminaux PTY.
//!
//! Usage : `koudmend [--addr ADDR] [--version] [-- commande args…]` (agent par défaut : `claude`).

mod session;
mod worktree;

use std::sync::Arc;

use koudmen_proto::{DEFAULT_ADDR, PROTOCOL_VERSION, Request, Response, TerminalInput};
use session::{Agent, Sessions};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::error::RecvError;

struct Args {
    addr: String,
    agent: Agent,
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut addr = std::env::var("KOUDMEN_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_owned());
    let mut agent = Agent::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("koudmend {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--addr" => addr = it.next().ok_or("--addr attend une adresse")?,
            "--" => {
                agent.program = it.next().ok_or("`--` doit être suivi d'une commande")?;
                agent.args = it.by_ref().collect();
            }
            other => {
                return Err(format!(
                    "argument inconnu : {other}\nusage : koudmend [--addr ADDR] [--version] [-- commande args…]"
                ));
            }
        }
    }
    Ok(Some(Args { addr, agent }))
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let args = match parse_args() {
        Ok(Some(args)) => args,
        Ok(None) => return std::process::ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            return std::process::ExitCode::from(2);
        }
    };
    if let Err(err) = serve(args).await {
        tracing::error!("{err}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

async fn serve(args: Args) -> std::io::Result<()> {
    let listener = TcpListener::bind(&args.addr).await?;
    tracing::info!(
        "koudmend {} à l'écoute sur {} (agent : {} {})",
        env!("CARGO_PKG_VERSION"),
        args.addr,
        args.agent.program,
        args.agent.args.join(" ")
    );
    let sessions = Arc::new(Sessions::new(args.agent));
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = accepted?;
                let sessions = sessions.clone();
                tokio::spawn(async move {
                    if let Err(err) = handle(stream, sessions).await {
                        tracing::debug!(%peer, "connexion fermée : {err}");
                    }
                });
            }
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("arrêt demandé : fin des sessions");
                sessions.stop_all();
                return Ok(());
            }
        }
    }
}

async fn send(write: &mut OwnedWriteHalf, response: &Response) -> std::io::Result<()> {
    let mut out = serde_json::to_vec(response).map_err(std::io::Error::other)?;
    out.push(b'\n');
    write.write_all(&out).await
}

async fn handle(stream: TcpStream, sessions: Arc<Sessions>) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    while let Some(line) = lines.next_line().await? {
        let request = match serde_json::from_str::<Request>(&line) {
            Ok(request) => request,
            Err(err) => {
                send(
                    &mut write,
                    &Response::Error {
                        message: err.to_string(),
                    },
                )
                .await?;
                continue;
            }
        };
        if let Request::AttachTerminal { id } = request {
            let Some(session) = sessions.get(&id) else {
                let message = format!("session inconnue : {id}");
                send(&mut write, &Response::Error { message }).await?;
                continue;
            };
            send(&mut write, &Response::Attached { id }).await?;
            return terminal(lines, write, session).await;
        }
        let response = respond(request, &sessions).await;
        send(&mut write, &response).await?;
    }
    Ok(())
}

/// La connexion devient un flux terminal : octets bruts vers le client, `TerminalInput` en retour.
async fn terminal(
    mut lines: Lines<BufReader<OwnedReadHalf>>,
    mut write: OwnedWriteHalf,
    session: Arc<session::Session>,
) -> std::io::Result<()> {
    let attachment = session.attach();
    let output = tokio::spawn(async move {
        write.write_all(&attachment.history).await?;
        if let Some(mut live) = attachment.live {
            loop {
                match live.recv().await {
                    Ok(chunk) => write.write_all(&chunk).await?,
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!("client en retard : {n} blocs perdus")
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        }
        // Fin de l'agent : on ferme le flux pour que le client le sache.
        write.shutdown().await
    });
    while let Some(line) = lines.next_line().await? {
        let result = match serde_json::from_str::<TerminalInput>(&line) {
            Ok(TerminalInput::Input { data }) => session.write(&data),
            Ok(TerminalInput::Resize { cols, rows }) => session.resize(cols, rows),
            Err(err) => Err(std::io::Error::other(err)),
        };
        if let Err(err) = result {
            tracing::warn!("flux terminal : {err}");
        }
    }
    output.abort();
    Ok(())
}

async fn respond(request: Request, sessions: &Arc<Sessions>) -> Response {
    match request {
        Request::Hello { protocol } if protocol == PROTOCOL_VERSION => Response::Welcome {
            protocol: PROTOCOL_VERSION,
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        Request::Hello { protocol } => Response::Error {
            message: format!(
                "protocole {protocol} non pris en charge (attendu {PROTOCOL_VERSION}) : \
                 mets à jour Koudmen et koudmend"
            ),
        },
        Request::ListSessions => Response::Sessions {
            sessions: sessions.list(),
        },
        Request::CreateSession {
            repo_path,
            base_branch,
            title,
            cols,
            rows,
        } => {
            let sessions = sessions.clone();
            let created = tokio::task::spawn_blocking(move || {
                sessions.create(&repo_path, &base_branch, &title, cols, rows)
            })
            .await;
            match created {
                Ok(Ok(session)) => Response::SessionCreated { session },
                Ok(Err(err)) => Response::Error {
                    message: err.to_string(),
                },
                Err(err) => Response::Error {
                    message: err.to_string(),
                },
            }
        }
        Request::StopSession { id } => match sessions.get(&id) {
            Some(s) => {
                s.stop();
                Response::Ok
            }
            None => Response::Error {
                message: format!("session inconnue : {id}"),
            },
        },
        Request::AttachTerminal { .. } => Response::Error {
            message: "AttachTerminal est traité par la connexion".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hello_with_wrong_protocol_is_refused() {
        let sessions = Arc::new(Sessions::new(Agent::default()));
        assert!(matches!(
            respond(Request::Hello { protocol: 0 }, &sessions).await,
            Response::Error { .. }
        ));
    }
}
