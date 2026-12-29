//! `koudmend hook [--addr ADDR] <session>` : lancé par les hooks de Claude Code.
//!
//! Lit l'événement JSON sur l'entrée standard et le transmet au daemon. Ne bloque jamais
//! l'agent : délai court, et toujours un code de sortie 0.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use koudmen_proto::{PROTOCOL_VERSION, Request};

const TIMEOUT: Duration = Duration::from_secs(2);

/// Événement, message et chemin du transcript, d'après l'entrée JSON du hook.
///
/// `None` aussi pour un `Stop` pendant qu'un sous-agent travaille : l'agent reprendra seul à son
/// rapport, son tour n'est pas fini. Un serveur de dev resté en arrière-plan ne compte pas.
pub fn parse(input: &str) -> Option<(String, Option<String>, Option<String>)> {
    let v: serde_json::Value = serde_json::from_str(input).ok()?;
    let event = v.get("hook_event_name")?.as_str()?.to_owned();
    let delegating = v
        .get("background_tasks")
        .and_then(|t| t.as_array())
        .is_some_and(|t| t.iter().any(|t| t["type"] == "subagent"));
    if event == "Stop" && delegating {
        return None;
    }
    let s = |k: &str| v.get(k).and_then(|m| m.as_str()).map(str::to_owned);
    Some((event, s("message"), s("transcript_path")))
}

fn send(addr: &str, token: String, request: &Request) -> std::io::Result<()> {
    let sock = addr
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::other("adresse invalide"))?;
    let stream = TcpStream::connect_timeout(&sock, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    let mut conn = BufReader::new(stream);
    for req in [
        Request::Hello {
            protocol: PROTOCOL_VERSION,
            token,
        },
        request.clone(),
    ] {
        let mut line = serde_json::to_vec(&req).map_err(std::io::Error::other)?;
        line.push(b'\n');
        conn.get_mut().write_all(&line)?;
        let mut reply = String::new();
        conn.read_line(&mut reply)?;
    }
    Ok(())
}

pub fn run(addr: &str, session_id: &str) {
    let mut input = String::new();
    let _ = std::io::stdin().take(1 << 20).read_to_string(&mut input);
    let Some((event, message, transcript)) = parse(&input) else {
        return;
    };
    let Some(token) = koudmen_proto::read_token() else {
        eprintln!("koudmend hook : jeton introuvable");
        return;
    };
    let request = Request::Hook {
        session_id: session_id.to_owned(),
        event,
        message,
        transcript,
    };
    if let Err(e) = send(addr, token, &request) {
        eprintln!("koudmend hook : {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_hook_input() {
        let input = r#"{"session_id":"abc","hook_event_name":"Notification",
            "message":"Claude needs your permission to use Bash","cwd":"/w"}"#;
        assert_eq!(
            parse(input),
            Some((
                "Notification".into(),
                Some("Claude needs your permission to use Bash".into()),
                None
            ))
        );
        assert_eq!(
            parse(r#"{"hook_event_name":"Stop","stop_hook_active":false}"#),
            Some(("Stop".into(), None, None))
        );
        assert_eq!(parse("pas du json"), None);
        let stop = |kind: &str| {
            parse(&format!(
                r#"{{"hook_event_name":"Stop","background_tasks":[{{"id":"1","type":"{kind}"}}]}}"#
            ))
        };
        assert_eq!(stop("subagent"), None, "un sous-agent travaille encore");
        assert!(stop("shell").is_some(), "serveur de dev en arrière-plan");
    }
}
