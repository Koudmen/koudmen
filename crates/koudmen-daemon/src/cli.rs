//! `koudmend <commande>` : piloter Koudmen depuis un terminal ou depuis un agent.
//!
//! Parle au daemon par le même protocole que l'interface (jeton du dossier de données). Sortie
//! lisible par défaut, JSON avec `--json`.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use koudmen_proto::{
    DEFAULT_ADDR, Event, FREE_PROJECT, FicheState, Goal, GoalStatus, PROTOCOL_VERSION, PilotAction,
    PilotStatus, Plan, Project, Request, Response, SessionState, SessionSummary,
};

/// Premiers mots qui font de `koudmend` un client.
pub const COMMANDS: &[&str] = &[
    "status", "agents", "project", "session", "send", "pr", "task", "fiche", "pilot", "update",
    "restart", "service", "help",
];

pub const USAGE: &str = "\
koudmend status [--json]                     projets et sessions
koudmend agents [--json]                     agents connus, installés ou non
koudmend project add <dossier>               ajoute un dépôt Git
koudmend project new <nom> --depuis <dossier> [--dans D] [--github]
                                             nouveau projet : besoins et maquettes copiés
                                             dans un dépôt neuf, puis session bureau
koudmend session new <projet> <titre> [--prompt P] [--agent A] [--model M] [--effort E]
                     [--base B] [--wait]     crée une session (projet « . » : celui du dossier
                                             courant ; « libre » : hors projet)
koudmend session show|stop|resume|remove <id>
koudmend session wait <id> [--timeout S]     attend que l'agent ait besoin de toi ou finisse
koudmend send <id> <texte>                   tape un message dans le terminal de l'agent
koudmend pr open|merge <id>
koudmend task start <projet> <objectif> [--parallel N] [--wait]
                                             découpe l'objectif, lance ses tâches
koudmend fiche list [--refresh]              fiches du projet et leur état (mode projet)
koudmend fiche show <id>                     texte d'une fiche
koudmend fiche start <id> [--wait]           lance une session sur une fiche prête
koudmend fiche plan [--note N] [--wait]      lance la session bureau (plan et fiches)
                                             Options : --projet P (sinon « . »)
koudmend pilot on|pause|off [projet]         enchaîne les fiches prêtes, sans clic
koudmend pilot status [projet] [--wait]      où il en est ; --wait : jusqu'à ce qu'il t'attende
koudmend pilot valider [<jalon|fiche|plan>]  valide ce qui attend (la PR est mergée)
koudmend pilot corriger <texte>              demande de nouvelles fiches au bureau
koudmend pilot repondre <fiche> <texte>      répond à la question d'une fiche
                                             Option : --projet P (sinon « . »)
koudmend update [--check]                    installe la dernière version du daemon (Linux, WSL2)
koudmend restart                             redémarre le daemon (après une mise à jour) : les
                                             sessions en cours se reprennent ensuite
koudmend service install|uninstall           démarre koudmend avec ta session (systemd --user)
Options communes : --addr ADDR (sinon KOUDMEN_ADDR, puis 127.0.0.1:47321), --json.";

const TIMEOUT: Duration = Duration::from_secs(30);

struct Conn {
    r: BufReader<TcpStream>,
}

impl Conn {
    fn open(addr: &str) -> Result<Self, String> {
        let token = koudmen_proto::read_token()
            .ok_or("jeton introuvable : le daemon a-t-il déjà tourné sur cette machine ?")?;
        let stream = TcpStream::connect(addr)
            .map_err(|e| format!("koudmend injoignable sur {addr} : {e}"))?;
        stream.set_read_timeout(Some(TIMEOUT)).map_err(err)?;
        let mut c = Self {
            r: BufReader::new(stream),
        };
        match c.call(&Request::Hello {
            protocol: PROTOCOL_VERSION,
            token,
        })? {
            Response::Welcome { .. } => Ok(c),
            other => Err(format!("salut refusé : {}", describe(&other))),
        }
    }

    fn send(&mut self, req: &Request) -> Result<(), String> {
        let mut line = serde_json::to_vec(req).map_err(err)?;
        line.push(b'\n');
        self.r.get_mut().write_all(&line).map_err(err)
    }

    fn line<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, String> {
        let mut line = String::new();
        if self.r.read_line(&mut line).map_err(err)? == 0 {
            return Err("connexion fermée par le daemon".into());
        }
        serde_json::from_str(&line).map_err(err)
    }

    fn call(&mut self, req: &Request) -> Result<Response, String> {
        self.send(req)?;
        match self.line()? {
            Response::Error { message } => Err(message),
            r => Ok(r),
        }
    }

    /// Connexion d'événements : l'état complet, puis chaque changement.
    fn subscribe(mut self) -> Result<Events, String> {
        self.r.get_ref().set_read_timeout(None).map_err(err)?;
        self.call(&Request::Subscribe)?;
        Ok(Events { c: self })
    }
}

struct Events {
    c: Conn,
}

impl Events {
    fn next(&mut self) -> Result<Event, String> {
        self.c.line()
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn describe(r: &Response) -> String {
    serde_json::to_string(r).unwrap_or_default()
}

/// Options et arguments positionnels.
struct Args {
    words: Vec<String>,
    opts: Vec<(String, String)>,
    flags: Vec<String>,
}

const FLAGS: &[&str] = &["--json", "--wait", "--check", "--refresh", "--github"];

fn parse(args: Vec<String>) -> Result<Args, String> {
    let (mut words, mut opts, mut flags) = (Vec::new(), Vec::new(), Vec::new());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if FLAGS.contains(&a.as_str()) {
            flags.push(a);
        } else if let Some(name) = a.strip_prefix("--") {
            let value = it
                .next()
                .ok_or_else(|| format!("--{name} attend une valeur"))?;
            opts.push((name.to_owned(), value));
        } else {
            words.push(a);
        }
    }
    Ok(Args { words, opts, flags })
}

impl Args {
    fn opt(&self, name: &str) -> Option<String> {
        self.opts
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }

    fn word(&self, i: usize, what: &str) -> Result<&str, String> {
        self.words
            .get(i)
            .map(String::as_str)
            .ok_or_else(|| format!("{what} manquant\n\n{USAGE}"))
    }
}

pub fn run(args: Vec<String>) -> ExitCode {
    // Sortie coupée (`koudmend fiche list | head`) : on s'arrête sans bruit, comme les outils
    // Unix, au lieu de paniquer dans `println!`.
    #[cfg(unix)]
    // SAFETY : rétablit le traitement par défaut de SIGPIPE au début du client, avant tout
    // thread ; aucun gestionnaire n'est installé.
    unsafe {
        use nix::sys::signal::{SigHandler, Signal, signal};
        let _ = signal(Signal::SIGPIPE, SigHandler::SigDfl);
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match run_inner(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("koudmend : {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_inner(args: Vec<String>) -> Result<(), String> {
    let a = parse(args)?;
    let addr = a
        .opt("addr")
        .or_else(|| std::env::var("KOUDMEN_ADDR").ok())
        .unwrap_or_else(|| DEFAULT_ADDR.to_owned());
    let json = a.flag("--json");
    let cmd: Vec<&str> = a.words.iter().take(2).map(String::as_str).collect();
    match cmd.as_slice() {
        ["help", ..] | [] => {
            println!("{USAGE}");
            Ok(())
        }
        ["status", ..] => {
            let mut c = Conn::open(&addr)?;
            let projects = projects(&mut c)?;
            let sessions = sessions(&mut c)?;
            if json {
                print_json(&serde_json::json!({ "projects": projects, "sessions": sessions }));
            } else {
                for p in &projects {
                    println!("projet  {}  {}", p.id, p.path.display());
                }
                for s in &sessions {
                    print_session(s);
                }
            }
            Ok(())
        }
        ["agents", ..] => {
            let Response::Agents { agents } = Conn::open(&addr)?.call(&Request::ListAgents)? else {
                return Err("réponse inattendue".into());
            };
            if json {
                print_json(&agents);
            } else {
                for a in agents {
                    let mark = if a.installed { "installé" } else { "absent" };
                    println!("{:<10} {:<16} {mark}", a.id, a.name);
                }
            }
            Ok(())
        }
        ["project", "add"] => {
            let path = absolute(Path::new(a.word(2, "dossier")?))?;
            match Conn::open(&addr)?.call(&Request::AddProject { path })? {
                Response::ProjectAdded { project } if json => print_json(&project),
                Response::ProjectAdded { project } => println!("{}", project.id),
                other => return Err(format!("réponse inattendue : {}", describe(&other))),
            }
            Ok(())
        }
        ["project", "new"] => {
            let name = a.word(2, "nom")?.to_owned();
            let source =
                absolute(Path::new(&a.opt("depuis").ok_or_else(|| {
                    format!("--depuis <dossier> manquant\n\n{USAGE}")
                })?))?;
            let parent = a.opt("dans").map(|d| absolute(Path::new(&d))).transpose()?;
            let req = Request::NewProject {
                name,
                source,
                parent,
                github: a.flag("--github"),
                plan: true,
            };
            match Conn::open(&addr)?.call(&req)? {
                Response::ProjectAdded { project } if json => print_json(&project),
                Response::ProjectAdded { project } => {
                    println!("{}  {}", project.id, project.path.display());
                    println!("session bureau lancée (koudmend status)");
                }
                other => return Err(format!("réponse inattendue : {}", describe(&other))),
            }
            Ok(())
        }
        ["session", "new"] => {
            let mut c = Conn::open(&addr)?;
            let project_id = resolve_project(&mut c, a.word(2, "projet")?)?;
            let title = a.word(3, "titre")?.to_owned();
            let req = Request::CreateSession {
                project_id,
                title,
                prompt: a.opt("prompt"),
                base_branch: a.opt("base"),
                agent: a.opt("agent"),
                model: a.opt("model"),
                effort: a.opt("effort"),
                cols: 120,
                rows: 40,
            };
            let Response::SessionCreated { session } = c.call(&req)? else {
                return Err("réponse inattendue".into());
            };
            if a.flag("--wait") {
                let s = wait_session(&addr, &session.id, None)?;
                return output_session(&s, json);
            }
            output_session(&session, json)
        }
        ["session", "show"] => {
            let mut c = Conn::open(&addr)?;
            let id = a.word(2, "session")?;
            let s = sessions(&mut c)?
                .into_iter()
                .find(|s| s.id == id)
                .ok_or_else(|| format!("session inconnue : {id}"))?;
            output_session(&s, json)
        }
        ["session", "wait"] => {
            let timeout = a
                .opt("timeout")
                .map(|t| {
                    t.parse::<u64>()
                        .map_err(|_| "--timeout attend des secondes")
                })
                .transpose()?
                .map(Duration::from_secs);
            let s = wait_session(&addr, a.word(2, "session")?, timeout)?;
            output_session(&s, json)
        }
        ["session", verb @ ("stop" | "resume" | "remove")] => {
            let id = a.word(2, "session")?.to_owned();
            let req = match *verb {
                "stop" => Request::StopSession { id },
                "resume" => Request::ResumeSession {
                    id,
                    cols: 120,
                    rows: 40,
                },
                _ => Request::RemoveSession { id },
            };
            Conn::open(&addr)?.call(&req)?;
            Ok(())
        }
        ["send", ..] => {
            let id = a.word(1, "session")?.to_owned();
            let text = a.words[2..].join(" ");
            if text.trim().is_empty() {
                return Err(format!("texte manquant\n\n{USAGE}"));
            }
            Conn::open(&addr)?.call(&Request::SendMessage { id, text })?;
            Ok(())
        }
        ["pr", verb @ ("open" | "merge")] => {
            let id = a.word(2, "session")?.to_owned();
            let req = if *verb == "open" {
                Request::OpenPr { id }
            } else {
                Request::MergePr { id }
            };
            match Conn::open(&addr)?.call(&req)? {
                Response::SessionCreated { session } => output_session(&session, json),
                _ => Ok(()),
            }
        }
        ["task", "start"] => {
            let mut c = Conn::open(&addr)?;
            let project_id = resolve_project(&mut c, a.word(2, "projet")?)?;
            let text = a.words[3..].join(" ");
            if text.trim().is_empty() {
                return Err(format!("objectif manquant\n\n{USAGE}"));
            }
            let Response::GoalCreated { goal } = c.call(&Request::CreateGoal {
                project_id,
                text,
                plan: true,
            })?
            else {
                return Err("réponse inattendue".into());
            };
            run_goal(&addr, &goal.id, a.opt("parallel"), a.flag("--wait"), json)
        }
        ["fiche", verb @ ("list" | "show" | "start" | "plan")] => {
            let mut c = Conn::open(&addr)?;
            let project = a.opt("projet").unwrap_or_else(|| ".".into());
            let project_id = resolve_project(&mut c, &project)?;
            let session = match *verb {
                "list" => {
                    let req = Request::ListFiches {
                        project_id,
                        refresh: a.flag("--refresh"),
                    };
                    let Response::Plan { plan } = c.call(&req)? else {
                        return Err("réponse inattendue".into());
                    };
                    if json {
                        print_json(&plan);
                    } else {
                        print_plan(&plan);
                    }
                    return Ok(());
                }
                "show" => {
                    let id = a.word(2, "fiche")?.to_owned();
                    let Response::Text { text } = c.call(&Request::GetFiche { project_id, id })?
                    else {
                        return Err("réponse inattendue".into());
                    };
                    println!("{text}");
                    return Ok(());
                }
                "start" => c.call(&Request::StartFiche {
                    project_id,
                    id: a.word(2, "fiche")?.to_owned(),
                    cols: 120,
                    rows: 40,
                })?,
                _ => c.call(&Request::StartPlanning {
                    project_id,
                    note: a.opt("note"),
                    cols: 120,
                    rows: 40,
                })?,
            };
            let Response::SessionCreated { session } = session else {
                return Err("réponse inattendue".into());
            };
            if a.flag("--wait") {
                let s = wait_session(&addr, &session.id, None)?;
                return output_session(&s, json);
            }
            output_session(&session, json)
        }
        [
            "pilot",
            verb @ ("on" | "off" | "pause" | "status" | "valider" | "corriger" | "repondre"),
        ] => {
            let named = a.words.get(2).cloned();
            let text = a.words[2..].join(" ");
            // Le projet se nomme après la commande, sauf quand elle prend un autre argument.
            let project = a.opt("projet").unwrap_or_else(|| match *verb {
                "valider" | "corriger" | "repondre" => ".".into(),
                _ => named.clone().unwrap_or_else(|| ".".into()),
            });
            let mut c = Conn::open(&addr)?;
            let project_id = resolve_project(&mut c, &project)?;
            if *verb == "status" && a.flag("--wait") {
                let plan = wait_pilot(&addr, &project_id)?;
                return output_pilot(&plan, json);
            }
            let req = match *verb {
                "status" => Request::ListFiches {
                    project_id,
                    refresh: false,
                },
                verb => Request::Pilot {
                    project_id,
                    action: match verb {
                        "on" => PilotAction::On,
                        "off" => PilotAction::Off,
                        "pause" => PilotAction::Pause,
                        "valider" => PilotAction::Validate { id: named },
                        "repondre" => PilotAction::Answer {
                            fiche: named.ok_or("précise la fiche et ta réponse")?,
                            text: a.words[3..].join(" "),
                        },
                        _ => PilotAction::Correct { text },
                    },
                },
            };
            let Response::Plan { plan } = c.call(&req)? else {
                return Err("réponse inattendue".into());
            };
            output_pilot(&plan, json)
        }
        ["update", ..] => update(a.flag("--check")),
        ["restart"] => restart(&addr),
        ["service", verb @ ("install" | "uninstall")] => service(*verb == "install"),
        _ => Err(format!("commande inconnue\n\n{USAGE}")),
    }
}

fn print_json<T: serde::Serialize>(v: &T) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

fn print_session(s: &SessionSummary) {
    let state = serde_json::to_value(s.state)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let attention = s.attention.as_deref().unwrap_or("");
    println!("{:<24} {:<17} {}  {attention}", s.id, state, s.title);
}

/// Libellé court de l'état d'une fiche.
fn fiche_state(s: FicheState) -> &'static str {
    match s {
        FicheState::Draft => "brouillon",
        FicheState::Waiting => "attend",
        FicheState::Ready => "prête",
        FicheState::Running => "en cours",
        FicheState::Blocked => "bloquée",
        FicheState::ToValidate => "à valider",
        FicheState::Done => "faite",
        FicheState::Abandoned => "abandonnée",
    }
}

fn print_plan(plan: &Plan) {
    if let Some(e) = &plan.error {
        println!("erreur : {e}");
    }
    for w in &plan.warnings {
        println!("attention : {w}");
    }
    let mut milestone: Option<&str> = None;
    for f in plan
        .fiches
        .iter()
        .filter(|f| f.state != FicheState::Abandoned)
    {
        if f.milestone.as_deref() != milestone {
            milestone = f.milestone.as_deref();
            println!("== {}", milestone.unwrap_or("sans jalon"));
        }
        // Une fiche terminée ne demande plus rien.
        let stop = f
            .gate()
            .filter(|_| f.state != FicheState::Done)
            .map(|g| format!("  ⏸ {g}"))
            .unwrap_or_default();
        let session = f
            .session_id
            .as_deref()
            .map(|s| format!("  [{s}]"))
            .unwrap_or_default();
        let missing = if f.state == FicheState::Waiting && !f.missing.is_empty() {
            format!("  ← {}", f.missing.join(", "))
        } else {
            String::new()
        };
        println!(
            "{:<16} {:<10} {}{stop}{session}{missing}",
            f.id,
            fiche_state(f.state),
            f.title
        );
    }
    if let Some(s) = &plan.planning_session {
        println!("session bureau : {s}");
    }
    let count = |st| plan.fiches.iter().filter(|f| f.state == st).count();
    let abandoned = match count(FicheState::Abandoned) {
        0 => String::new(),
        n => format!(" ; {n} abandonnée(s), non listée(s)"),
    };
    println!(
        "{} fiches ({} prêtes, {} en cours, {} faites{abandoned}) lues dans {}",
        plan.fiches.len(),
        count(FicheState::Ready),
        count(FicheState::Running),
        count(FicheState::Done),
        plan.source
    );
}

/// Libellé de l'état du pilote.
fn pilot_state(s: PilotStatus) -> &'static str {
    match s {
        PilotStatus::Off => "arrêté",
        PilotStatus::Running => "en marche",
        PilotStatus::Paused => "en pause",
        PilotStatus::Validation => "attend ta validation",
        PilotStatus::Question => "attend ta réponse",
        PilotStatus::Capped => "plafond du jour atteint",
        PilotStatus::Quota => "attend la fin de la limite d'usage",
        PilotStatus::Idle => "plus de fiche prête",
    }
}

fn output_pilot(plan: &Plan, json: bool) -> Result<(), String> {
    let p = &plan.pilot;
    if json {
        print_json(p);
        return Ok(());
    }
    let detail = p
        .detail
        .as_ref()
        .map(|d| format!(" ({d})"))
        .unwrap_or_default();
    println!("pilote {}{detail}", pilot_state(p.status));
    if let Some(m) = &p.awaiting {
        println!("jalon {m} à valider : koudmend pilot valider");
    } else if let Some(m) = &p.milestone {
        println!("jalon {m}");
    }
    if p.is_on() {
        let max = |m: Option<u64>| m.map(|m| format!("/{m}")).unwrap_or_default();
        println!(
            "aujourd'hui : {}{} fiches, {}{} tokens",
            p.fiches_today,
            max(p.fiches_max.map(u64::from)),
            p.tokens_today,
            max(p.tokens_max)
        );
    }
    if let Some(url) = &p.dashboard {
        println!("tableau de bord : {url}");
    }
    for q in &p.questions {
        let session = q
            .session_id
            .as_ref()
            .map(|s| format!("  [{s}]"))
            .unwrap_or_default();
        println!("- {} : {}{session}", q.fiche, q.text);
        if q.can_validate {
            println!("  koudmend pilot valider {}", q.fiche);
        } else if q.decision {
            println!("  koudmend pilot repondre {} \"…\"", q.fiche);
        }
    }
    Ok(())
}

/// Attend que le pilote n'avance plus sans toi.
fn wait_pilot(addr: &str, project_id: &str) -> Result<Plan, String> {
    let mut events = Conn::open(addr)?.subscribe()?;
    loop {
        let plan = match events.next()? {
            Event::Snapshot { plans, .. } => plans.into_iter().find(|p| p.project_id == project_id),
            Event::Plan { plan } if plan.project_id == project_id => Some(*plan),
            _ => None,
        };
        if let Some(plan) =
            plan.filter(|p| !matches!(p.pilot.status, PilotStatus::Running | PilotStatus::Quota))
        {
            return Ok(plan);
        }
    }
}

fn output_session(s: &SessionSummary, json: bool) -> Result<(), String> {
    if json {
        print_json(s);
    } else {
        print_session(s);
    }
    Ok(())
}

fn projects(c: &mut Conn) -> Result<Vec<Project>, String> {
    match c.call(&Request::ListProjects)? {
        Response::Projects { projects } => Ok(projects),
        other => Err(format!("réponse inattendue : {}", describe(&other))),
    }
}

fn sessions(c: &mut Conn) -> Result<Vec<SessionSummary>, String> {
    match c.call(&Request::ListSessions)? {
        Response::Sessions { sessions } => Ok(sessions),
        other => Err(format!("réponse inattendue : {}", describe(&other))),
    }
}

fn absolute(p: &Path) -> Result<PathBuf, String> {
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map_err(err)?.join(p)
    };
    Ok(p.canonicalize().unwrap_or(p))
}

/// Projet désigné par son identifiant, « libre » (hors projet), ou « . » : celui du dossier
/// courant (dépôt du projet, ou worktree d'une de ses sessions).
fn resolve_project(c: &mut Conn, arg: &str) -> Result<String, String> {
    match arg {
        "libre" => return Ok(FREE_PROJECT.into()),
        "." => {}
        id => return Ok(id.to_owned()),
    }
    let cwd = absolute(Path::new("."))?;
    if let Some(p) = projects(c)?.into_iter().find(|p| cwd.starts_with(&p.path)) {
        return Ok(p.id);
    }
    sessions(c)?
        .into_iter()
        .find(|s| cwd.starts_with(&s.worktree) && s.project_id != FREE_PROJECT)
        .map(|s| s.project_id)
        .ok_or_else(|| format!("aucun projet ne contient {}", cwd.display()))
}

/// L'agent a besoin de toi, a ouvert sa PR, ou s'est arrêté.
fn settled(state: SessionState) -> bool {
    !matches!(
        state,
        SessionState::Created | SessionState::Preparing | SessionState::Running
    )
}

fn wait_session(addr: &str, id: &str, timeout: Option<Duration>) -> Result<SessionSummary, String> {
    let deadline = timeout.map(|t| Instant::now() + t);
    let mut events = Conn::open(addr)?.subscribe()?;
    loop {
        // Le délai compte aussi quand rien ne bouge : la lecture s'arrête à l'échéance.
        if let Some(d) = deadline {
            let left = d.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("délai dépassé".into());
            }
            events
                .c
                .r
                .get_ref()
                .set_read_timeout(Some(left))
                .map_err(err)?;
        }
        let event = match events.next() {
            Ok(event) => event,
            Err(_) if deadline.is_some_and(|d| Instant::now() >= d) => {
                return Err("délai dépassé".into());
            }
            Err(e) => return Err(e),
        };
        let session = match event {
            Event::Snapshot { sessions, .. } => sessions.into_iter().find(|s| s.id == id),
            Event::Session { session } if session.id == id => Some(*session),
            Event::SessionRemoved { id: gone } if gone == id => {
                return Err("session retirée".into());
            }
            _ => None,
        };
        if let Some(s) = session.filter(|s| settled(s.state)) {
            return Ok(s);
        }
    }
}

/// Attend le découpage, lance l'objectif, et avec `--wait` suit ses tâches jusqu'au bout.
fn run_goal(
    addr: &str,
    id: &str,
    parallel: Option<String>,
    wait: bool,
    json: bool,
) -> Result<(), String> {
    let mut events = Conn::open(addr)?.subscribe()?;
    let mut launched = false;
    let mut last = String::new();
    loop {
        let goal: Option<Goal> = match events.next()? {
            Event::Snapshot { goals, .. } => goals.into_iter().find(|g| g.id == id),
            Event::Goal { goal } if goal.id == id => Some(*goal),
            Event::GoalRemoved { id: gone } if gone == id => {
                return Err("objectif retiré".into());
            }
            _ => None,
        };
        let Some(goal) = goal else { continue };
        let line = format!("{:?} · {} tâche(s)", goal.status, goal.tasks.len());
        if line != last && !json {
            eprintln!("{line}");
            last = line;
        }
        match goal.status {
            GoalStatus::Planning => {}
            GoalStatus::Failed => {
                return Err(goal.error.unwrap_or_else(|| "découpage impossible".into()));
            }
            GoalStatus::Draft if !launched => {
                let mut c = Conn::open(addr)?;
                if let Some(n) = parallel.as_deref() {
                    let max_parallel = n.parse().map_err(|_| "--parallel attend un entier")?;
                    c.call(&Request::UpdateGoal {
                        id: id.to_owned(),
                        tasks: goal.tasks.clone(),
                        max_parallel,
                    })?;
                }
                c.call(&Request::LaunchGoal { id: id.to_owned() })?;
                launched = true;
                if !wait {
                    return finish_goal(&goal, json);
                }
            }
            GoalStatus::Done => return finish_goal(&goal, json),
            _ => {}
        }
    }
}

fn finish_goal(goal: &Goal, json: bool) -> Result<(), String> {
    if json {
        print_json(goal);
    } else {
        println!("{}", goal.id);
        for (i, t) in goal.tasks.iter().enumerate() {
            println!("  {}. {}", i + 1, t.title);
        }
    }
    Ok(())
}

/// `systemctl --user`. Une connexion SSH sans PAM n'a pas `XDG_RUNTIME_DIR` : sans lui, systemctl
/// ne trouve pas le systemd de l'utilisateur, et le service passerait pour arrêté.
fn user_systemctl() -> std::process::Command {
    let mut cmd = std::process::Command::new("systemctl");
    cmd.arg("--user");
    #[cfg(target_os = "linux")]
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        use std::os::unix::fs::MetadataExt;
        // `/proc/self` appartient à l'utilisateur du processus.
        if let Ok(me) = std::fs::metadata("/proc/self") {
            let dir = format!("/run/user/{}", me.uid());
            if Path::new(&dir).is_dir() {
                cmd.env("XDG_RUNTIME_DIR", dir);
            }
        }
    }
    cmd
}

/// Le service systemd utilisateur de koudmend tourne-t-il ?
fn service_active() -> bool {
    cfg!(target_os = "linux")
        && user_systemctl()
            .args(["is-active", "--quiet", "koudmend.service"])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

/// Nom du service launchd de koudmend sur Mac.
#[cfg(unix)]
const LAUNCHD_LABEL: &str = "io.github.koudmen.koudmend";

/// Service launchd de koudmend sur Mac, s'il tourne : sa cible pour `launchctl`, et son pid.
#[cfg(unix)]
fn launchd_service() -> Option<(String, i32)> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let target = format!("gui/{}/{LAUNCHD_LABEL}", nix::unistd::getuid());
    let out = std::process::Command::new("launchctl")
        .args(["print", &target])
        .output()
        .ok()?;
    let pid = launchd_pid(&String::from_utf8_lossy(&out.stdout))?;
    Some((target, pid))
}

/// Pid d'après `launchctl print` : la ligne « pid = 123 », absente d'un service arrêté.
#[cfg(unix)]
fn launchd_pid(print: &str) -> Option<i32> {
    print
        .lines()
        .find_map(|l| l.trim().strip_prefix("pid = ")?.parse().ok())
}

/// Service systemd utilisateur : koudmend démarre avec la session (et, avec `loginctl
/// enable-linger`, au démarrage de la machine, pour un serveur joint par SSH).
fn service(install: bool) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Err("service systemd : Linux et WSL2 seulement".into());
    }
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME absent")?);
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("systemd/user");
    let unit = dir.join("koudmend.service");
    let systemctl = |args: &[&str]| -> Result<(), String> {
        let ok = user_systemctl()
            .args(args)
            .status()
            .map_err(|e| format!("systemctl : {e}"))?
            .success();
        if ok {
            Ok(())
        } else {
            Err(format!("systemctl --user {} a échoué", args.join(" ")))
        }
    };
    if !install {
        let _ = systemctl(&["disable", "--now", "koudmend.service"]);
        let _ = std::fs::remove_file(&unit);
        systemctl(&["daemon-reload"])?;
        println!("service retiré");
        return Ok(());
    }
    let active = service_active;
    // Un daemon lancé à la main tient déjà le port : le service échouerait en boucle.
    if !active()
        && std::net::TcpStream::connect_timeout(
            &koudmen_proto::DEFAULT_ADDR.parse().map_err(err)?,
            Duration::from_millis(500),
        )
        .is_ok()
    {
        return Err(format!(
            "un koudmend tourne déjà sur {} en dehors du service : arrête-le (pkill -x koudmend), \
             puis relance koudmend service install",
            koudmen_proto::DEFAULT_ADDR
        ));
    }
    let exe = std::env::current_exe().map_err(err)?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    std::fs::write(
        &unit,
        format!(
            "[Unit]\nDescription=Koudmen (daemon koudmend)\n\n[Service]\nExecStart={}\n\
             Restart=on-failure\n\n[Install]\nWantedBy=default.target\n",
            exe.display()
        ),
    )
    .map_err(err)?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", "koudmend.service"])?;
    // `enable --now` réussit même si le daemon s'arrête aussitôt : on attend qu'il réponde.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::net::TcpStream::connect_timeout(
        &koudmen_proto::DEFAULT_ADDR.parse().map_err(err)?,
        Duration::from_millis(500),
    )
    .is_err()
    {
        if std::time::Instant::now() > deadline || !active() {
            return Err(
                "le service ne démarre pas : voir journalctl --user -u koudmend".to_owned(),
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    println!(
        "koudmend démarre maintenant avec ta session ({}). Sur un serveur, pour qu'il tourne \
         sans session ouverte : loginctl enable-linger $USER",
        unit.display()
    );
    Ok(())
}

/// Adresse d'un `koudmend` daemon d'après ses arguments (sans le programme) ; `None` pour un
/// client, un hook ou un conteneur.
#[cfg(unix)]
fn daemon_addr(args: &[String]) -> Option<&str> {
    if args.first().is_some_and(|a| !a.starts_with("--")) {
        return None;
    }
    // Après `--` vient la commande de l'agent.
    let own = args.split(|a| a == "--").next().unwrap_or_default();
    let addr = own.iter().position(|a| a == "--addr");
    Some(match addr.and_then(|i| own.get(i + 1)) {
        Some(a) => a,
        None => DEFAULT_ADDR,
    })
}

/// Daemon lancé hors du service qui écoute sur `addr` : pid et arguments.
#[cfg(unix)]
fn running_daemon(addr: &str) -> Result<Option<(i32, Vec<String>)>, String> {
    // ponytail: `ps` (Linux et macOS) perd les guillemets ; seule une commande d'agent de
    // remplacement (`-- sh -c "…"`, pour les tests) en souffrirait.
    let out = std::process::Command::new("ps")
        .args(["-x", "-ww", "-o", "pid=,args="])
        .output()
        .map_err(|e| format!("ps : {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).lines().find_map(|l| {
        let mut words = l.split_whitespace().map(str::to_owned);
        let pid = words.next()?.parse().ok()?;
        let program = words.next()?;
        let args: Vec<String> = words.collect();
        let is_daemon = Path::new(&program).file_name()? == "koudmend";
        (is_daemon && daemon_addr(&args) == Some(addr)).then_some((pid, args))
    }))
}

#[cfg(unix)]
fn listening(addr: &str) -> Result<bool, String> {
    let addr = addr.parse().map_err(err)?;
    Ok(TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok())
}

/// Attend que `addr` réponde (ou ne réponde plus).
#[cfg(unix)]
fn wait_listening(addr: &str, up: bool) -> Result<bool, String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while listening(addr)? != up {
        if Instant::now() > deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(true)
}

/// Redémarre le daemon avec ce binaire : après une mise à jour, l'ancien tourne encore. Ne passe
/// pas par le protocole, que l'ancien daemon peut ne plus partager.
#[cfg(unix)]
fn restart(addr: &str) -> Result<(), String> {
    use nix::sys::signal::{Signal, kill};
    use std::os::unix::process::CommandExt;
    if addr == DEFAULT_ADDR && service_active() {
        let ok = user_systemctl()
            .args(["restart", "koudmend.service"])
            .status()
            .map_err(|e| format!("systemctl : {e}"))?
            .success();
        if !ok {
            return Err("systemctl --user restart koudmend a échoué".into());
        }
    } else if let Some((target, old)) = launchd_service()
        && running_daemon(addr)?.is_some_and(|(pid, _)| pid == old)
    {
        // Par launchd : relancé à la main, il perdrait son service (redémarrage, anti-veille).
        let ok = std::process::Command::new("launchctl")
            .args(["kickstart", "-k", &target])
            .status()
            .map_err(|e| format!("launchctl : {e}"))?
            .success();
        if !ok {
            return Err(format!("launchctl kickstart -k {target} a échoué"));
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while running_daemon(addr)?.is_none_or(|(pid, _)| pid == old) {
            if Instant::now() > deadline {
                return Err(format!("l'ancien koudmend (pid {old}) ne s'arrête pas"));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    } else {
        let mut args = vec!["--addr".to_owned(), addr.to_owned()];
        if let Some((pid, old)) = running_daemon(addr)? {
            args = old;
            let old = nix::unistd::Pid::from_raw(pid);
            kill(old, Signal::SIGTERM).map_err(err)?;
            // Jusqu'à la 1.10, un daemon lancé par l'application pouvait ignorer SIGTERM. Ses
            // sessions sont en base : elles reprennent comme après une coupure.
            if !wait_listening(addr, false)?
                && (kill(old, Signal::SIGKILL).is_err() || !wait_listening(addr, false)?)
            {
                return Err(format!("l'ancien koudmend (pid {pid}) ne s'arrête pas"));
            }
        } else if listening(addr)? {
            return Err(format!("{addr} est pris par un autre programme"));
        }
        std::process::Command::new(std::env::current_exe().map_err(err)?)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            // Son propre groupe : fermer ce terminal ne l'arrête pas.
            .process_group(0)
            .spawn()
            .map_err(err)?;
    }
    if !wait_listening(addr, true)? {
        return Err("le nouveau koudmend ne répond pas".into());
    }
    println!("koudmend {} redémarré.", env!("CARGO_PKG_VERSION"));
    Ok(())
}

#[cfg(not(unix))]
fn restart(_addr: &str) -> Result<(), String> {
    Err("koudmend tourne dans WSL2 : lance cette commande là-bas".into())
}

/// Remplace ce binaire par celui de la dernière release (archive Linux, empreinte vérifiée).
fn update(check: bool) -> Result<(), String> {
    let current = env!("CARGO_PKG_VERSION");
    let release = koudmen_update::latest().map_err(err)?;
    if !koudmen_update::is_newer(&release, current) {
        println!("koudmend {current} est à jour.");
        return Ok(());
    }
    println!(
        "koudmend {} disponible ({current} installé).",
        release.version
    );
    if check {
        return Ok(());
    }
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err("ici, koudmend est livré avec l'application : mets-la à jour.".into());
    }
    let dir = std::env::temp_dir().join(format!("koudmend-update-{}", std::process::id()));
    let archive =
        koudmen_update::download(&release, koudmen_update::DAEMON_ASSET, &dir).map_err(err)?;
    let ok = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&dir)
        .status()
        .map_err(err)?
        .success();
    let fresh = dir.join("koudmend");
    if !ok || !fresh.exists() {
        return Err("archive du daemon illisible".into());
    }
    let exe = std::env::current_exe().map_err(err)?;
    // Copie à côté puis renommage : le daemon en cours garde l'ancien fichier jusqu'au redémarrage.
    let staged = exe.with_extension("nouveau");
    std::fs::copy(&fresh, &staged).map_err(err)?;
    #[cfg(unix)]
    std::fs::set_permissions(&staged, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .map_err(err)?;
    std::fs::rename(&staged, &exe).map_err(err)?;
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "koudmend {} installé dans {}. Redémarre-le (koudmend restart) : les sessions en cours \
         passeront « Interrompues » et se reprennent.",
        release.version,
        exe.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn pid_read_from_launchctl_print() {
        let running = "gui/501/x = {\n\tstate = running\n\truns = 5\n\tpid = 47271\n}";
        assert_eq!(launchd_pid(running), Some(47271));
        assert_eq!(launchd_pid("gui/501/x = {\n\tstate = not running\n}"), None);
    }

    #[cfg(unix)]
    #[test]
    fn daemon_recognized_by_its_arguments() {
        let addr = |s: &str| {
            let args: Vec<String> = s.split_whitespace().map(str::to_owned).collect();
            daemon_addr(&args).map(str::to_owned)
        };
        assert_eq!(addr("").as_deref(), Some(DEFAULT_ADDR));
        assert_eq!(addr("--max-sessions 2").as_deref(), Some(DEFAULT_ADDR));
        assert_eq!(addr("--addr 127.0.0.1:5").as_deref(), Some("127.0.0.1:5"));
        assert_eq!(addr("-- agent --addr x").as_deref(), Some(DEFAULT_ADDR));
        assert_eq!(addr("box-run a b c"), None);
        assert_eq!(addr("hook --addr 127.0.0.1:5 s"), None);
        assert_eq!(addr("status"), None);
    }

    #[test]
    fn options_flags_and_words() {
        let a = parse(
            [
                "session", "new", ".", "Export", "--prompt", "fais-le", "--wait", "--json",
            ]
            .map(str::to_owned)
            .to_vec(),
        )
        .expect("arguments");
        assert_eq!(a.words, ["session", "new", ".", "Export"]);
        assert_eq!(a.opt("prompt").as_deref(), Some("fais-le"));
        assert!(a.flag("--wait") && a.flag("--json"));
        assert!(parse(vec!["--prompt".into()]).is_err());
    }

    #[test]
    fn settled_states() {
        assert!(!settled(SessionState::Running));
        assert!(settled(SessionState::WaitingForUser));
        assert!(settled(SessionState::PrOpen));
        assert!(settled(SessionState::Failed));
    }
}
