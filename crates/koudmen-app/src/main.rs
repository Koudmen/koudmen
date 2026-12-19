//! Koudmen — point d'entrée de l'application de bureau.
//!
//! L'interface GPUI arrive à l'étape 0 de la feuille de route. En attendant,
//! le binaire vérifie qu'il joint le daemon et affiche sa version.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;

use koudmen_proto::{DEFAULT_ADDR, PROTOCOL_VERSION, Request, Response};

fn main() {
    println!("Koudmen {}", env!("CARGO_PKG_VERSION"));
    let addr = std::env::var("KOUDMEN_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_owned());
    match hello(&addr) {
        Ok(Response::Welcome { daemon_version, .. }) => {
            println!("daemon koudmend {daemon_version} joint sur {addr}")
        }
        Ok(other) => eprintln!("réponse inattendue du daemon : {other:?}"),
        Err(err) => eprintln!("daemon injoignable sur {addr} : {err}"),
    }
}

fn hello(addr: &str) -> std::io::Result<Response> {
    let mut stream = TcpStream::connect(addr)?;
    let mut line = serde_json::to_vec(&Request::Hello {
        protocol: PROTOCOL_VERSION,
    })
    .map_err(std::io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    serde_json::from_str(&reply).map_err(std::io::Error::other)
}
