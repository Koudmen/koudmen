//! koudmend — daemon Koudmen : projets, sessions d'agents dans des worktrees, terminaux PTY.
//!
//! ```text
//! koudmend [--addr ADDR] [--max-sessions N] [--version] [-- commande args…]
//! koudmend hook [--addr ADDR] <session>      (appelé par les hooks de Claude Code)
//! ```
//!
//! N'écoute que sur une adresse locale, et exige le jeton de `<data_dir>/token` à chaque
//! connexion (`docs/ARCHITECTURE.md`, « Règles de sécurité »).

mod cli;
mod daemon;
mod hook;
mod pty;
mod services;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use daemon::{AgentChoice, Config, Daemon};
use koudmen_proto::{DEFAULT_ADDR, Event, PROTOCOL_VERSION, Request, Response, TerminalInput};
use koudmen_store::Store;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::error::RecvError;

const USAGE: &str = "usage : koudmend [--addr ADDR] [--max-sessions N] [--planner CMD] [--reviewer CMD] [--version] [-- commande args…]\n        koudmend hook [--addr ADDR] <session>";

enum Mode {
    Serve(Config),
    Hook {
        addr: String,
        session: String,
    },
    /// `koudmend box-run <bundle> <id> <état>` : un conteneur, lancé par le daemon.
    BoxRun {
        bundle: std::path::PathBuf,
        id: String,
        state: std::path::PathBuf,
    },
    /// `koudmend status`, `session new`… : client du daemon.
    Cli(Vec<String>),
}

fn parse_args() -> Result<Option<Mode>, String> {
    let mut addr = std::env::var("KOUDMEN_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_owned());
    let mut max_sessions = 4;
    let mut agent_override = None;
    let mut planner = None;
    let mut reviewer = None;
    let mut hook_session = None;
    let mut is_hook = false;
    let mut it = std::env::args().skip(1).peekable();
    if it
        .peek()
        .is_some_and(|a| cli::COMMANDS.contains(&a.as_str()))
    {
        return Ok(Some(Mode::Cli(it.collect())));
    }
    if it.peek().map(String::as_str) == Some("box-run") {
        it.next();
        let usage = "usage : koudmend box-run <bundle> <id> <dossier d'état>";
        let (Some(bundle), Some(id), Some(state)) = (it.next(), it.next(), it.next()) else {
            return Err(usage.into());
        };
        return Ok(Some(Mode::BoxRun {
            bundle: bundle.into(),
            id,
            state: state.into(),
        }));
    }
    if it.peek().map(String::as_str) == Some("hook") {
        is_hook = true;
        it.next();
    }
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("koudmend {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--addr" => addr = it.next().ok_or("--addr attend une adresse")?,
            "--max-sessions" => {
                max_sessions = it
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or("--max-sessions attend un entier positif")?;
            }
            "--planner" => {
                let cmd = it.next().ok_or("--planner attend une commande")?;
                let mut words = cmd.split_whitespace().map(str::to_owned);
                let program = words.next().ok_or("--planner attend une commande")?;
                planner = Some((program, words.collect()));
            }
            "--reviewer" => {
                let cmd = it.next().ok_or("--reviewer attend une commande")?;
                let mut words = cmd.split_whitespace().map(str::to_owned);
                let program = words.next().ok_or("--reviewer attend une commande")?;
                reviewer = Some((program, words.collect()));
            }
            "--" if !is_hook => {
                let program = it.next().ok_or("`--` doit être suivi d'une commande")?;
                agent_override = Some((program, it.by_ref().collect()));
            }
            other if is_hook && hook_session.is_none() && !other.starts_with('-') => {
                hook_session = Some(other.to_owned());
            }
            other => return Err(format!("argument inconnu : {other}\n{USAGE}")),
        }
    }
    if is_hook {
        let session = hook_session.ok_or_else(|| format!("session manquante\n{USAGE}"))?;
        return Ok(Some(Mode::Hook { addr, session }));
    }
    Ok(Some(Mode::Serve(Config {
        addr,
        max_sessions,
        agent_override,
        planner,
        reviewer,
        box_dir: PathBuf::new(),
    })))
}

/// Lit le jeton du dossier de données, ou en crée un (lisible par l'utilisateur seul).
fn load_or_create_token(dir: &Path) -> std::io::Result<String> {
    let path = dir.join("token");
    if let Ok(token) = std::fs::read_to_string(&path)
        && !token.trim().is_empty()
    {
        return Ok(token.trim().to_owned());
    }
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(&path)?, token.as_bytes())?;
    Ok(token)
}

fn main() -> std::process::ExitCode {
    let mode = match parse_args() {
        Ok(Some(mode)) => mode,
        Ok(None) => return std::process::ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            return std::process::ExitCode::from(2);
        }
    };
    let config = match mode {
        Mode::Hook { addr, session } => {
            hook::run(&addr, &session);
            return std::process::ExitCode::SUCCESS;
        }
        // Avant tout runtime : `libcontainer` exige un processus mono-thread.
        Mode::BoxRun { bundle, id, state } => return box_run(&bundle, &id, &state),
        Mode::Cli(args) => return cli::run(args),
        Mode::Serve(config) => config,
    };
    // Lancé par une application de bureau, le daemon peut hériter de signaux bloqués : il ne
    // s'arrêterait plus, et une mise à jour laisserait l'ancien en place.
    #[cfg(unix)]
    {
        use nix::sys::signal::{SigSet, Signal};
        let stop: SigSet = [Signal::SIGTERM, Signal::SIGINT].into_iter().collect();
        let _ = stop.thread_unblock();
    }
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("runtime : {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    if let Err(err) = runtime.block_on(serve(config)) {
        tracing::error!("{err}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(target_os = "linux")]
fn box_run(bundle: &Path, id: &str, state: &Path) -> std::process::ExitCode {
    // Détail de `libcontainer` sur demande (diagnostic) : KOUDMEN_BOX_LOG=debug.
    if let Ok(level) = std::env::var("KOUDMEN_BOX_LOG")
        && let Ok(level) = level.parse::<tracing::Level>()
    {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_max_level(level)
            .init();
    }
    match koudmen_box::runner::run(bundle, id, state) {
        Ok(code) => std::process::ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(e) => {
            eprintln!("koudmend box-run : {e}");
            std::process::ExitCode::from(125)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn box_run(_: &Path, _: &str, _: &Path) -> std::process::ExitCode {
    eprintln!("koudmend box-run : conteneurs disponibles sous Linux (WSL2) seulement");
    std::process::ExitCode::from(125)
}

async fn serve(config: Config) -> Result<(), String> {
    let dir = koudmen_proto::data_dir().ok_or("dossier de données introuvable (HOME absent)")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    let token = load_or_create_token(&dir).map_err(|e| format!("jeton : {e}"))?;
    // Avant d'ouvrir la base : un second daemon y marquerait arrêtées les sessions du premier.
    if tokio::net::TcpStream::connect(&config.addr).await.is_ok() {
        return Err(format!(
            "écoute sur {} : adresse déjà prise (koudmend tourne-t-il déjà ?)",
            config.addr
        ));
    }
    let mut config = config;
    config.box_dir = dir.join("box");
    let store = Store::open(&dir.join("koudmen.db"))
        .await
        .map_err(|e| format!("base {} : {e}", dir.join("koudmen.db").display()))?;
    let agent = config
        .agent_override
        .as_ref()
        .map_or("agent du projet".to_owned(), |(p, a)| {
            format!("{p} {}", a.join(" "))
        });
    let addr = config.addr.clone();
    let daemon = Daemon::open(store, config).await?;
    // On n'écoute qu'une fois prêt : une connexion acceptée est une connexion servie.
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("écoute sur {addr} : {e}"))?;
    daemon.watch_idle();
    // Réglable pour les tests seulement.
    let every = std::env::var("KOUDMEN_PR_SECS").ok();
    let every = every.and_then(|s| s.parse().ok()).unwrap_or(60);
    daemon.watch_prs(std::time::Duration::from_secs(every));
    daemon.load_plans();
    daemon.watch_pilots();
    daemon.watch_tableaux();
    tracing::info!(
        "koudmend {} à l'écoute sur {addr}, données dans {} ({agent}, {} sessions actives au plus)",
        env!("CARGO_PKG_VERSION"),
        dir.display(),
        daemon.max_sessions(),
    );
    let token = Arc::new(token);
    let mut stop = std::pin::pin!(stop_requested());
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = accepted.map_err(|e| e.to_string())?;
                let (daemon, token) = (daemon.clone(), token.clone());
                tokio::spawn(async move {
                    if let Err(err) = handle(stream, daemon, &token).await {
                        tracing::debug!(%peer, "connexion fermée : {err}");
                    }
                });
            }
            _ = &mut stop => {
                tracing::info!("arrêt demandé : les sessions passent en « Arrêtée »");
                daemon.stop_all().await;
                return Ok(());
            }
        }
    }
}

/// Ctrl+C, ou SIGTERM : `systemctl stop|restart` et `pkill` l'envoient. Sans arrêt propre, les
/// services de dev, qui tournent dans leur propre scope systemd, survivraient au daemon.
async fn stop_requested() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
                return;
            }
            Err(e) => tracing::warn!("SIGTERM ne sera pas intercepté : {e}"),
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn send<T: serde::Serialize>(write: &mut OwnedWriteHalf, msg: &T) -> std::io::Result<()> {
    let mut out = serde_json::to_vec(msg).map_err(std::io::Error::other)?;
    out.push(b'\n');
    write.write_all(&out).await
}

/// Compare deux jetons en temps constant.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |acc, (x, y)| acc | (x ^ y))
            == 0
}

async fn handle(stream: TcpStream, daemon: Arc<Daemon>, token: &str) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    let mut authenticated = false;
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
        if let Request::Hello { protocol, token: t } = &request {
            let response = if *protocol != PROTOCOL_VERSION {
                Response::Error {
                    message: format!(
                        "protocole {protocol} non pris en charge (attendu {PROTOCOL_VERSION}) : \
                         mets à jour Koudmen et koudmend"
                    ),
                }
            } else if !same_token(t, token) {
                Response::Error {
                    message: "jeton refusé : relance Koudmen (jeton du daemon dans son dossier de données)"
                        .into(),
                }
            } else {
                authenticated = true;
                Response::Welcome {
                    protocol: PROTOCOL_VERSION,
                    daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
                    max_sessions: daemon.max_sessions(),
                    containers: koudmen_box::supported(),
                    host: services::host_description(),
                }
            };
            send(&mut write, &response).await?;
            if !authenticated {
                return Ok(());
            }
            continue;
        }
        if !authenticated {
            send(
                &mut write,
                &Response::Error {
                    message: "Hello d'abord".into(),
                },
            )
            .await?;
            return Ok(());
        }
        match request {
            Request::AttachTerminal { id } => {
                let Some(pty) = daemon.pty(&id) else {
                    let message = format!("pas de terminal pour {id} : la session est arrêtée");
                    send(&mut write, &Response::Error { message }).await?;
                    continue;
                };
                send(&mut write, &Response::Attached { id }).await?;
                return terminal(lines, write, pty).await;
            }
            Request::Subscribe => {
                send(&mut write, &Response::Subscribed).await?;
                return events(lines, write, daemon).await;
            }
            request => {
                let response = respond(request, &daemon).await;
                send(&mut write, &response).await?;
            }
        }
    }
    Ok(())
}

/// La connexion devient un flux d'événements, jusqu'à ce que le client la ferme.
async fn events(
    mut lines: Lines<BufReader<OwnedReadHalf>>,
    mut write: OwnedWriteHalf,
    daemon: Arc<Daemon>,
) -> std::io::Result<()> {
    let (snapshot, mut rx) = daemon.subscribe();
    send(&mut write, &snapshot).await?;
    loop {
        tokio::select! {
            event = rx.recv() => match event {
                Ok(event) => send(&mut write, &event).await?,
                // Abonné en retard : on renvoie l'état complet plutôt que de perdre des changements.
                Err(RecvError::Lagged(_)) => {
                    let snapshot = Event::Snapshot { projects: daemon.projects(), sessions: daemon.sessions(), goals: daemon.goals(), plans: daemon.plans() };
                    send(&mut write, &snapshot).await?;
                }
                Err(RecvError::Closed) => return Ok(()),
            },
            line = lines.next_line() => if line?.is_none() { return Ok(()) },
        }
    }
}

/// La connexion devient un flux terminal : octets bruts vers le client, `TerminalInput` en retour.
async fn terminal(
    mut lines: Lines<BufReader<OwnedReadHalf>>,
    mut write: OwnedWriteHalf,
    pty: Arc<pty::Pty>,
) -> std::io::Result<()> {
    let attachment = pty.attach();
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
            Ok(TerminalInput::Input { data }) => pty.write(&data),
            Ok(TerminalInput::Resize { cols, rows }) => pty.resize(cols, rows),
            Err(err) => Err(std::io::Error::other(err)),
        };
        if let Err(err) = result {
            tracing::warn!("flux terminal : {err}");
        }
    }
    output.abort();
    Ok(())
}

fn reply<T>(result: Result<T, String>, ok: impl FnOnce(T) -> Response) -> Response {
    match result {
        Ok(v) => ok(v),
        Err(message) => Response::Error { message },
    }
}

async fn respond(request: Request, daemon: &Arc<Daemon>) -> Response {
    match request {
        Request::ListProjects => Response::Projects {
            projects: daemon.projects(),
        },
        Request::AddProject { path } => reply(daemon.add_project(path).await, |project| {
            Response::ProjectAdded { project }
        }),
        Request::NewProject {
            name,
            source,
            parent,
            github,
            plan,
        } => reply(
            daemon
                .new_project(&name, source, parent, github, plan)
                .await,
            |project| Response::ProjectAdded { project },
        ),
        Request::RemoveProject { id } => reply(daemon.remove_project(&id).await, |()| Response::Ok),
        Request::ListSessions => Response::Sessions {
            sessions: daemon.sessions(),
        },
        Request::CreateSession {
            project_id,
            title,
            prompt,
            base_branch,
            agent,
            model,
            effort,
            cols,
            rows,
        } => reply(
            daemon
                .create_session(
                    &project_id,
                    &title,
                    prompt,
                    base_branch,
                    AgentChoice {
                        agent,
                        model,
                        effort,
                    },
                    cols,
                    rows,
                )
                .await,
            |session| Response::SessionCreated {
                session: Box::new(session),
            },
        ),
        Request::StopSession { id } => reply(
            daemon.stop_session(&id, "Arrêtée à ta demande.").await,
            |()| Response::Ok,
        ),
        Request::ResumeSession { id, cols, rows } => {
            reply(daemon.resume_session(&id, cols, rows).await, |session| {
                Response::SessionCreated {
                    session: Box::new(session),
                }
            })
        }
        Request::ListAgents => Response::Agents {
            agents: daemon.agents(),
        },
        Request::SwitchAgent {
            id,
            agent,
            model,
            effort,
            cols,
            rows,
        } => reply(
            daemon
                .switch_agent(
                    &id,
                    AgentChoice {
                        agent: Some(agent),
                        model,
                        effort,
                    },
                    cols,
                    rows,
                )
                .await,
            |session| Response::SessionCreated {
                session: Box::new(session),
            },
        ),
        Request::ReviewSession { id } => reply(daemon.review_session(&id).await, |()| Response::Ok),
        Request::GetConversation { id } => reply(daemon.conversation(&id).await, |messages| {
            Response::Conversation { messages }
        }),
        Request::Screenshot { id, url } => reply(daemon.screenshot(&id, &url).await, |png| {
            Response::Image { png }
        }),
        Request::PinProject { id, pinned } => {
            reply(daemon.pin_project(&id, pinned).await, |()| Response::Ok)
        }
        Request::PinSession { id, pinned } => {
            reply(daemon.pin_session(&id, pinned).await, |()| Response::Ok)
        }
        Request::OpenShell { id, cols, rows } => {
            reply(daemon.open_shell(&id, cols, rows), |text| Response::Text {
                text,
            })
        }
        Request::CloseShell { id } => reply(daemon.close_shell(&id), |()| Response::Ok),
        Request::ListFiles { id } => reply(daemon.list_files(&id).await, |files| Response::Files {
            files,
        }),
        Request::ReadFile { id, path } => reply(daemon.read_file(&id, &path).await, |text| {
            Response::Text { text }
        }),
        Request::RemoveSession { id } => reply(daemon.remove_session(&id).await, |()| Response::Ok),
        Request::Hook {
            session_id,
            event,
            message,
            transcript,
        } => reply(
            daemon
                .hook(
                    &session_id,
                    &event,
                    message.as_deref(),
                    transcript.as_deref(),
                )
                .await,
            |()| Response::Ok,
        ),
        Request::GetDiff { id } => reply(daemon.diff(&id).await, |files| Response::Diff { files }),
        Request::SendMessage { id, text } => {
            reply(daemon.user_message(&id, &text).await, |()| Response::Ok)
        }
        Request::OpenPr { id } => reply(daemon.open_pr(&id).await, |session| {
            Response::SessionCreated {
                session: Box::new(session),
            }
        }),
        Request::MergePr { id } => reply(daemon.merge_pr(&id).await, |()| Response::Ok),
        Request::GetJournal { id } => reply(daemon.journal(&id).await, |entries| {
            Response::Journal { entries }
        }),
        Request::CreateGoal {
            project_id,
            text,
            plan,
        } => reply(daemon.create_goal(&project_id, &text, plan).await, |goal| {
            Response::GoalCreated {
                goal: Box::new(goal),
            }
        }),
        Request::PlanGoal { id } => reply(daemon.plan_goal(&id).await, |()| Response::Ok),
        Request::UpdateGoal {
            id,
            tasks,
            max_parallel,
        } => reply(daemon.update_goal(&id, tasks, max_parallel).await, |goal| {
            Response::GoalCreated {
                goal: Box::new(goal),
            }
        }),
        Request::LaunchGoal { id } => reply(daemon.launch_goal(&id).await, |()| Response::Ok),
        Request::RemoveGoal { id } => reply(daemon.remove_goal(&id).await, |()| Response::Ok),
        Request::ListFiches {
            project_id,
            refresh,
        } => reply(
            daemon.read_plan_or_cached(&project_id, refresh).await,
            |plan| Response::Plan {
                plan: Box::new(plan),
            },
        ),
        Request::GetFiche { project_id, id } => {
            reply(daemon.fiche_text(&project_id, &id).await, |text| {
                Response::Text { text }
            })
        }
        Request::StartFiche {
            project_id,
            id,
            cols,
            rows,
        } => reply(
            daemon.user_start_fiche(&project_id, &id, cols, rows).await,
            |session| Response::SessionCreated {
                session: Box::new(session),
            },
        ),
        Request::StartPlanning {
            project_id,
            note,
            cols,
            rows,
        } => reply(
            daemon
                .start_planning(&project_id, note, None, cols, rows)
                .await,
            |session| Response::SessionCreated {
                session: Box::new(session),
            },
        ),
        Request::Pilot { project_id, action } => {
            reply(daemon.pilot(&project_id, action).await, |plan| {
                Response::Plan {
                    plan: Box::new(plan),
                }
            })
        }
        Request::GetBoxConfig { project_id } => reply(daemon.box_config(&project_id), |text| {
            Response::Text { text }
        }),
        Request::Hello { .. } | Request::AttachTerminal { .. } | Request::Subscribe => {
            Response::Error {
                message: "requête traitée par la connexion".into(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_compare_exactly() {
        assert!(same_token("abc", "abc"));
        assert!(!same_token("abc", "abd"));
        assert!(!same_token("abc", "abcd"));
        assert!(!same_token("", "a"));
    }

    #[test]
    fn token_file_is_created_once_and_private() {
        let dir = std::env::temp_dir().join(format!("koudmen-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dossier");
        let a = load_or_create_token(&dir).expect("création");
        assert_eq!(a.len(), 64);
        assert_eq!(load_or_create_token(&dir).expect("relecture"), a);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("token"))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
