//! koudmend — squelette : écoute en local et répond au protocole.

use koudmen_proto::{DEFAULT_ADDR, PROTOCOL_VERSION, Request, Response};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let addr = std::env::var("KOUDMEN_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_owned());
    let listener = TcpListener::bind(&addr).await?;
    eprintln!(
        "koudmend {} à l'écoute sur {addr}",
        env!("CARGO_PKG_VERSION")
    );
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                tokio::spawn(async move {
                    if let Err(err) = handle(stream).await {
                        eprintln!("connexion fermée : {err}");
                    }
                });
            }
            _ = tokio::signal::ctrl_c() => return Ok(()),
        }
    }
}

async fn handle(stream: TcpStream) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    while let Some(line) = lines.next_line().await? {
        let response = match serde_json::from_str::<Request>(&line) {
            Ok(request) => respond(request),
            Err(err) => Response::Error {
                message: err.to_string(),
            },
        };
        let mut out = serde_json::to_vec(&response).map_err(std::io::Error::other)?;
        out.push(b'\n');
        write.write_all(&out).await?;
    }
    Ok(())
}

fn respond(request: Request) -> Response {
    match request {
        Request::Hello { protocol } if protocol == PROTOCOL_VERSION => Response::Welcome {
            protocol: PROTOCOL_VERSION,
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        Request::Hello { protocol } => Response::Error {
            message: format!(
                "protocole {protocol} non pris en charge (attendu {PROTOCOL_VERSION})"
            ),
        },
        Request::ListSessions => Response::Sessions {
            sessions: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_with_wrong_protocol_is_refused() {
        assert!(matches!(
            respond(Request::Hello { protocol: 0 }),
            Response::Error { .. }
        ));
    }
}
