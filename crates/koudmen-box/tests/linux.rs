//! Vrais conteneurs : Linux seulement, `KOUDMEND=<chemin de koudmend>` et réseau requis.
//!
//! ```text
//! KOUDMEND=target/debug/koudmend cargo test -p koudmen-box --test linux -- --ignored
//! ```
#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use koudmen_box::{bundle, config, image::ImageStore, service};

#[tokio::test]
#[ignore = "conteneur réel : KOUDMEND et réseau requis"]
async fn redis_runs_rootless_and_stops_on_sigterm() {
    let koudmend = PathBuf::from(std::env::var("KOUDMEND").expect("KOUDMEND"));
    let root = std::env::temp_dir().join(format!("koudmen-box-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = ImageStore::new(root.join("images"));
    let image = store.pull("redis:7-alpine").await.expect("tirage");
    let svc = config::parse("[services.cache]\nimage = \"redis:7-alpine\"\nport = 6379\n")
        .expect("config")
        .services["cache"]
        .clone();
    let port = service::free_port().expect("port");
    let data = root.join("data");
    std::fs::create_dir_all(&data).expect("données");
    let host = koudmen_box::runner::host().expect("utilisateur et plages subordonnées");
    let plan = service::plan("cache", &svc, &image, &data, &host, Some(port));
    let passwd = std::fs::read_to_string(image.rootfs.join("etc/passwd"));
    let etc: Vec<String> = std::fs::read_dir(image.rootfs.join("etc"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        plan.spec.uid, 999,
        "utilisateur redis de l'image alpine ; config {:?} ; passwd {passwd:?} ; etc {etc:?}",
        image.config
    );
    let dir = root.join("bundle");
    bundle::write(&dir, &plan.spec).expect("bundle");

    let log = std::fs::File::create(root.join("cache.log")).expect("journal");
    // Comme le daemon : un scope systemd --user délégué quand c'est possible.
    let systemd = Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "-p", "Delegate=yes", "true"])
        .status()
        .is_ok_and(|s| s.success());
    let mut cmd = if systemd {
        let mut c = Command::new("systemd-run");
        c.args([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "-p",
            "Delegate=yes",
        ])
        .arg(&koudmend);
        c
    } else {
        Command::new(&koudmend)
    };
    let mut child = cmd
        .arg("box-run")
        .arg(&dir)
        .arg("koudmen-test-cache")
        .arg(root.join("state"))
        .stdout(log.try_clone().expect("journal"))
        .stderr(log)
        .stdin(Stdio::null())
        .spawn()
        .expect("box-run");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut stream = loop {
        if let Ok(s) = TcpStream::connect(("127.0.0.1", port)) {
            break s;
        }
        if let Ok(Some(status)) = child.try_wait() {
            let log = std::fs::read_to_string(root.join("cache.log")).unwrap_or_default();
            panic!("conteneur terminé ({status}) :\n{log}");
        }
        assert!(Instant::now() < deadline, "Redis ne répond pas");
        std::thread::sleep(Duration::from_millis(100));
    };
    stream.write_all(b"PING\r\n").expect("PING");
    let mut buf = [0u8; 7];
    stream.read_exact(&mut buf).expect("réponse");
    assert_eq!(&buf, b"+PONG\r\n");

    // SIGTERM au lanceur : transmis à Redis, qui s'arrête proprement.
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .expect("SIGTERM");
    let status = child.wait().expect("fin");
    assert!(status.success(), "code de sortie : {status}");
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "port libéré"
    );
}
