//! Une seule application à la fois par daemon : relancer Koudmen alors qu'il tourne en
//! arrière-plan rouvre sa fenêtre au lieu d'ajouter une deuxième icône système.
//!
//! L'instance en place tient un verrou (`interface*.lock`) dans le dossier de données et écoute
//! sur un port local, écrit à côté (`interface*.port`). La suivante y demande la fenêtre.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use async_channel::Sender;

use crate::tray::Command;

const SHOW: &str = "koudmen-montrer";
const SHOWN: &str = "koudmen-ok";
const TIMEOUT: Duration = Duration::from_secs(2);

/// Le verrou tenu, et son chemin pour le reprendre.
static LOCK: Mutex<Option<(PathBuf, Option<File>)>> = Mutex::new(None);

/// Vrai si cette instance est la seule (ou si on ne peut pas le savoir) ; faux si une autre a
/// répondu qu'elle montre sa fenêtre.
pub fn acquire(addr: &str, commands: Sender<Command>) -> bool {
    let Some(dir) = koudmen_proto::data_dir() else {
        return true;
    };
    let base = dir.join(name(addr));
    let (lock, port) = (base.with_extension("lock"), base.with_extension("port"));
    // Quelques essais : l'instance en place peut être en train de démarrer ou de quitter.
    for _ in 0..15 {
        match try_lock(&lock) {
            Ok(Some(file)) => {
                *LOCK.lock().unwrap_or_else(PoisonError::into_inner) = Some((lock, Some(file)));
                if let Err(e) = listen(&port, commands) {
                    eprintln!("koudmen : instance unique indisponible : {e}");
                }
                return true;
            }
            Ok(None) => {
                allow_foreground();
                if ask(&port).is_ok() {
                    return false;
                }
            }
            Err(e) => {
                eprintln!("koudmen : instance unique indisponible : {e}");
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    true
}

/// Rend le verrou : la version suivante (mise à jour) démarre avant la fin de celle-ci.
pub fn release() {
    if let Some((_, file)) = &mut *LOCK.lock().unwrap_or_else(PoisonError::into_inner) {
        *file = None;
    }
}

/// Reprend le verrou quand la mise à jour n'a pas pu se lancer.
pub fn relock() {
    if let Some((path, file)) = &mut *LOCK.lock().unwrap_or_else(PoisonError::into_inner) {
        *file = try_lock(path).ok().flatten();
    }
}

/// Un verrou par adresse de daemon : une interface d'essai (`KOUDMEN_ADDR`) vit à côté.
fn name(addr: &str) -> String {
    if addr == koudmen_proto::DEFAULT_ADDR {
        return "interface".into();
    }
    let safe: String = addr
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("interface-{safe}")
}

/// `None` si une autre instance le tient. Le système le rend à la fin du processus, même planté.
fn try_lock(path: &Path) -> io::Result<Option<File>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

fn listen(port_file: &Path, commands: Sender<Command>) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    std::fs::write(port_file, listener.local_addr()?.port().to_string())?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = answer(stream, &commands);
        }
    });
    Ok(())
}

fn answer(mut stream: TcpStream, commands: &Sender<Command>) -> io::Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    if read_line(&stream)? == SHOW && commands.try_send(Command::Show).is_ok() {
        writeln!(stream, "{SHOWN}")?;
    }
    Ok(())
}

fn ask(port_file: &Path) -> io::Result<()> {
    let port: u16 = std::fs::read_to_string(port_file)?
        .trim()
        .parse()
        .map_err(io::Error::other)?;
    let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    writeln!(stream, "{SHOW}")?;
    if read_line(&stream)? == SHOWN {
        Ok(())
    } else {
        Err(io::Error::other("réponse inattendue"))
    }
}

/// Une ligne courte : le correspondant peut être n'importe quel programme local.
fn read_line(stream: &TcpStream) -> io::Result<String> {
    let mut line = String::new();
    BufReader::new(io::Read::take(stream, 64)).read_line(&mut line)?;
    Ok(line.trim_end().to_owned())
}

/// Windows réserve le premier plan au programme que l'on vient de lancer : on cède ce droit à
/// l'instance en place, sans quoi sa fenêtre clignoterait seulement dans la barre des tâches.
fn allow_foreground() {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn AllowSetForegroundWindow(process_id: u32) -> i32;
        }
        const ASFW_ANY: u32 = u32::MAX;
        // SAFETY : fonction de user32 sans pointeur ni état partagé ; un échec est sans effet.
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("koudmen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn lock_is_exclusive_and_released() {
        let dir = dir("verrou");
        let path = dir.join("interface.lock");
        let held = try_lock(&path).unwrap();
        assert!(held.is_some());
        assert!(try_lock(&path).unwrap().is_none());
        drop(held);
        // Un programme lancé au même instant par un autre test le garde jusqu'à son `exec`.
        let freed = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            try_lock(&path).unwrap().is_some()
        });
        assert!(freed);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn second_instance_asks_for_the_window() {
        let dir = dir("port");
        std::fs::create_dir_all(&dir).unwrap();
        let port = dir.join("interface.port");
        assert!(ask(&port).is_err());
        let (tx, rx) = async_channel::unbounded();
        listen(&port, tx).unwrap();
        ask(&port).unwrap();
        assert_eq!(rx.try_recv(), Ok(Command::Show));
        // Application en train de quitter : pas de réponse, la suivante prendra sa place.
        drop(rx);
        assert!(ask(&port).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_lock_per_daemon_address() {
        assert_eq!(name(koudmen_proto::DEFAULT_ADDR), "interface");
        assert_eq!(name("127.0.0.1:47399"), "interface-127-0-0-1-47399");
    }
}
