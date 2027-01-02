//! La fenêtre Koudmen (`docs/maquette/index.html` et `session.html`) : barre du haut, colonne
//! latérale (vues, projets, sessions actives), Kanban ou session ouverte, barre d'état,
//! palette de commandes et formulaires en surimpression.

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    Focusable, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, ScrollEvent, SharedString, SystemNotification, UTF16Selection, Window, canvas, div,
    font, prelude::*, px, rgb,
};
use koudmen_proto::{
    AgentInfo, ChatMessage, Checks, DiffFile, Event, FREE_PROJECT, Goal, GoalStatus, JournalEntry,
    LineKind, PilotAction, Project, Request, Response, Review, ReviewStatus, ServiceInfo,
    ServiceState, SessionState, SessionSummary, Task,
};

use crate::board::{self, Column};
use crate::client::{self, Client, ConnState, TerminalWriter};
use crate::form::{Edit, Field, Form, FormKind};
use crate::markdown;
use crate::palette::{self, Action};
use crate::plan;
use crate::terminal::{Mods, TerminalModel, is_typed_text, key_to_bytes, paste_bytes};
use crate::theme::*;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// Géométrie fixe : la taille du terminal s'en déduit.
const TOPBAR_H: f32 = 48.;
const SIDEBAR_W: f32 = 220.;
const SESSION_HEAD_H: f32 = 72.;
const ATTENTION_H: f32 = 34.;
const PTY_STRIP_H: f32 = 30.;
const STATUS_H: f32 = 26.;
const TERM_PAD_X: f32 = 16.;
const TERM_PAD_Y: f32 = 12.;
const MSG_BAR_H: f32 = 52.;
/// Panneau Diff / Journal, affiché si la fenêtre est assez large.
const ASIDE_W: f32 = 440.;
const ASIDE_MIN_VIEWPORT: f32 = 1150.;

/// Commande à afficher quand le daemon ne répond pas.
fn daemon_hint(remote: Option<&str>) -> String {
    match remote {
        Some(dest) => format!("Sur {dest} : koudmend service install"),
        None if cfg!(windows) => "Dans un terminal WSL2 : ~/.local/bin/koudmend".into(),
        None => "Dans un terminal : koudmend".into(),
    }
}

fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl {key}")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Board,
    Session,
    Goals,
    Plan,
    Containers,
}

struct AttachedTerminal {
    /// Numéro de l'attachement : seul le flux qui l'a créé l'alimente.
    attach: u64,
    model: TerminalModel,
    writer: TerminalWriter,
    ended: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Summary,
    Diff,
    Files,
    Preview,
    Journal,
}

struct PaletteState {
    query: String,
    selected: usize,
}

/// Ce que le thread d'abonnement transmet à la vue.
enum Msg {
    Conn(ConnState),
    Event(Event),
}

pub struct Koudmen {
    client: Arc<Client>,
    conn: ConnState,
    projects: Vec<Project>,
    sessions: Vec<SessionSummary>,
    view: View,
    project_filter: Option<String>,
    selected: Option<String>,
    terminal: Option<AttachedTerminal>,
    /// Compteur des attachements ; un flux dont le numéro n'est plus le dernier s'arrête.
    attach_seq: u64,
    attach_error: Option<String>,
    form: Option<Form>,
    palette: Option<PaletteState>,
    /// Dernière erreur d'une action, affichée dans la barre d'état.
    notice: Option<String>,
    focus: FocusHandle,
    form_focus: FocusHandle,
    palette_focus: FocusHandle,
    cell_width: Option<Pixels>,
    term_size: (u16, u16),
    diff: Option<Result<Vec<DiffFile>, String>>,
    diff_file: usize,
    journal: Vec<JournalEntry>,
    side: Side,
    show_aside: bool,
    /// Ligne commentée : fichier, numéro, texte.
    comment_target: Option<(String, u32, String)>,
    goals: Vec<Goal>,
    /// Plans du mode projet (fiches lues dans le dépôt), par projet.
    plans: Vec<koudmen_proto::Plan>,
    /// Vue Plan : montrer aussi les fiches faites.
    plan_show_done: bool,
    /// Objectif affiché en détail (sinon, la liste).
    selected_goal: Option<String>,
    /// `koudmen.toml` du projet affiché dans la vue Conteneurs.
    box_config: Option<(String, String)>,
    /// Agents du catalogue du daemon.
    agents: Vec<AgentInfo>,
    /// Coin du texte du terminal à l'écran (mis à jour au rendu), pour la souris.
    term_origin: std::rc::Rc<std::cell::Cell<Point<Pixels>>>,
    /// Sélection à la souris en cours.
    selecting: bool,
    /// Texte en cours de composition (touche morte, méthode de saisie).
    marked: Option<String>,
    /// Onglet du terminal : un shell du worktree (`<session>:<n>`), sinon l'agent.
    term_tab: Option<String>,
    /// Fichiers du worktree, et celui affiché.
    files: Option<Result<Vec<String>, String>>,
    file_view: Option<(String, Result<String, String>)>,
    /// Version plus récente publiée, et mise à jour en cours.
    update: Option<koudmen_update::Release>,
    updating: bool,
    /// Adresse du daemon de cette machine, et machines distantes connues (SSH).
    local_addr: String,
    hosts: Vec<String>,
    /// Arrête le fil d'événements de la machine précédente.
    events_stop: Arc<std::sync::atomic::AtomicBool>,
    /// Mise à jour et redémarrage du daemon demandés, puis leur échec éventuel.
    upgrading: bool,
    upgrade_error: Option<String>,
    /// Onglet « Conversation » (transcript de l'agent) à la place du terminal.
    show_chat: bool,
    conversation: Option<Result<Vec<ChatMessage>, String>>,
    conversation_scroll: gpui::ScrollHandle,
    /// Capture de l'adresse locale choisie dans « Aperçu ».
    preview: Option<(String, Result<Arc<gpui::Image>, String>)>,
}

impl Koudmen {
    pub fn new(addr: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty(addr.clone(), window, cx);
        this.local_addr = addr;
        this.hosts = crate::hosts::list();
        // Dernière machine choisie : la même au lancement suivant.
        if let Some(client) = crate::hosts::current().and_then(|d| Client::ssh(d).ok()) {
            this.client = Arc::new(client);
        }
        this.start_events(cx);
        this.check_update(cx);
        // Clic sur une notification « attend ton action » : on ouvre la session.
        let weak = cx.entity().downgrade();
        cx.on_system_notification_response(move |response, cx| {
            crate::background::show(cx);
            let _ = weak.update(cx, |this, cx| {
                // L'annonce « reste ouvert en arrière-plan » ne désigne aucune session.
                if this.sessions.iter().any(|s| *s.id == *response.tag) {
                    this.open_session(response.tag.to_string(), cx)
                }
            });
        });
        this
    }

    /// État résumé par l'icône système.
    pub fn tray_status(&self) -> crate::tray::Status {
        let connected = matches!(self.conn, ConnState::Connected { .. });
        // Le pilote répond lui-même à ses sessions ; seuls ses questions et jalons t'attendent.
        let piloted = |s: &SessionSummary| self.piloted(s);
        let asked = self
            .plans
            .iter()
            .filter(|p| p.pilot.is_on())
            .map(|p| p.pilot.questions.len() + usize::from(p.pilot.awaiting.is_some()))
            .sum();
        crate::tray::Status::of(connected, &self.sessions, piloted, asked)
    }

    /// Focus à rendre quand la vue passe dans une nouvelle fenêtre.
    pub fn refocus(&self, window: &mut Window, cx: &mut App) {
        let focus = if self.form.is_some() {
            &self.form_focus
        } else if self.palette.is_some() {
            &self.palette_focus
        } else {
            &self.focus
        };
        window.focus(focus, cx);
    }

    /// Vue sans connexion ni état (la connexion se lance à part).
    fn empty(addr: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            client: Arc::new(Client::new(addr)),
            conn: ConnState::Connecting,
            projects: Vec::new(),
            sessions: Vec::new(),
            view: View::Board,
            project_filter: None,
            selected: None,
            terminal: None,
            attach_seq: 0,
            attach_error: None,
            form: None,
            palette: None,
            notice: None,
            focus,
            form_focus: cx.focus_handle(),
            palette_focus: cx.focus_handle(),
            cell_width: None,
            term_size: (100, 30),
            diff: None,
            diff_file: 0,
            journal: Vec::new(),
            side: Side::Diff,
            show_aside: true,
            comment_target: None,
            goals: Vec::new(),
            plans: Vec::new(),
            plan_show_done: false,
            selected_goal: None,
            box_config: None,
            agents: Vec::new(),
            term_origin: Default::default(),
            selecting: false,
            marked: None,
            term_tab: None,
            files: None,
            file_view: None,
            update: None,
            updating: false,
            local_addr: String::new(),
            hosts: Vec::new(),
            events_stop: Default::default(),
            upgrading: false,
            upgrade_error: None,
            show_chat: false,
            conversation: None,
            conversation_scroll: Default::default(),
            preview: None,
        }
    }

    // ---- Connexion au daemon ----

    /// Abonnement aux événements, sur un thread : reconnexion chaque seconde si besoin.
    /// Cherche une version plus récente, au lancement puis toutes les heures : Koudmen reste ouvert
    /// en arrière-plan. Ne gêne pas si GitHub est injoignable.
    fn check_update(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let found = cx
                    .background_executor()
                    .spawn(async { koudmen_update::latest() })
                    .await
                    .ok()
                    .filter(|r| koudmen_update::is_newer(r, env!("CARGO_PKG_VERSION")));
                let alive = this.update(cx, |this, cx| {
                    if found.is_some() {
                        this.update = found;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(3600))
                    .await;
            }
        })
        .detach();
    }

    /// Version du daemon connecté, si elle est antérieure à celle de l'interface : le protocole
    /// ne change pas à chaque version, l'ancien daemon resterait en place sans rien dire.
    fn old_daemon(&self) -> Option<&str> {
        match &self.conn {
            ConnState::Connected { version, .. } => {
                koudmen_update::is_older(version, env!("CARGO_PKG_VERSION")).then_some(version)
            }
            _ => None,
        }
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self.update.clone().filter(|_| !self.updating) else {
            return;
        };
        self.updating = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = release.clone();
            let result = cx
                .background_executor()
                .spawn(async move { crate::update::install(&r) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.updating = false;
                match result {
                    Ok(crate::update::Next::Launch(mut cmd)) => {
                        // La nouvelle version ne doit pas nous prendre pour l'instance en place.
                        crate::instance::release();
                        match cmd.spawn() {
                            Ok(_) => cx.quit(),
                            Err(e) => {
                                crate::instance::relock();
                                this.notice = Some(format!("mise à jour : {e}"));
                            }
                        }
                    }
                    Ok(crate::update::Next::OpenPage) => cx.open_url(&release.url),
                    Err(e) => this.notice = Some(format!("mise à jour : {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Daemon resté à une version antérieure : le met à jour et le redémarre. La boucle
    /// d'abonnement se reconnecte ensuite d'elle-même.
    fn upgrade_daemon(&mut self, cx: &mut Context<Self>) {
        if self.upgrading {
            return;
        }
        self.upgrading = true;
        self.upgrade_error = None;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.upgrade_daemon() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.upgrading = false;
                this.upgrade_error = result.err().map(|e| e.to_string());
                if let Some(e) = &this.upgrade_error
                    && matches!(this.conn, ConnState::Connected { .. })
                {
                    this.notice = Some(format!("koudmend : {e}"));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Change de machine : `None` pour celle-ci, sinon une destination SSH.
    fn switch_host(&mut self, dest: Option<String>, cx: &mut Context<Self>) {
        let client = match &dest {
            None => Client::new(self.local_addr.clone()),
            Some(d) => match Client::ssh(d.clone()) {
                Ok(c) => c,
                Err(e) => {
                    self.notice = Some(e.to_string());
                    return;
                }
            },
        };
        if let Err(e) = crate::hosts::set_current(dest.as_deref()) {
            self.notice = Some(format!("machine non mémorisée : {e}"));
        }
        self.events_stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.events_stop = Default::default();
        // Les fils de l'ancienne machine tiennent encore son client : on ferme son tunnel.
        self.client.close();
        self.client = Arc::new(client);
        self.conn = ConnState::Connecting;
        self.upgrade_error = None;
        self.projects.clear();
        self.sessions.clear();
        self.goals.clear();
        self.agents.clear();
        self.terminal = None;
        self.selected = None;
        self.project_filter = None;
        self.view = View::Board;
        self.start_events(cx);
        cx.notify();
    }

    fn start_events(&self, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::unbounded::<Msg>();
        let client = self.client.clone();
        let stop = self.events_stop.clone();
        let stopped = move || stop.load(std::sync::atomic::Ordering::Relaxed);
        std::thread::spawn(move || {
            let mut tried_bundled = false;
            let mut wsl = client
                .remote()
                .is_none()
                .then(|| crate::wsl::Wsl::new(client.addr()))
                .flatten();
            let mut retry = Duration::from_secs(1);
            loop {
                if stopped() {
                    return;
                }
                match client.subscribe() {
                    Ok((state, events)) => {
                        retry = Duration::from_secs(1);
                        if let Some(wsl) = &mut wsl {
                            wsl.connected();
                        }
                        if tx.send_blocking(Msg::Conn(state)).is_err() {
                            return;
                        }
                        for event in events {
                            if stopped() {
                                return;
                            }
                            let Ok(event) = event else { break };
                            if tx.send_blocking(Msg::Event(event)).is_err() {
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        // Sous macOS et Linux, le daemon livré avec l'application démarre ici.
                        if !tried_bundled && client.remote().is_none() {
                            tried_bundled = true;
                            client::spawn_bundled_daemon(client.addr());
                        }
                        let refused = e.kind() == std::io::ErrorKind::PermissionDenied;
                        // Un daemon d'une autre version répond : rien à lancer, et son message sert
                        // à proposer la mise à jour.
                        let error = e.to_string();
                        let better = wsl
                            .as_mut()
                            .filter(|_| client::protocol_gap(&error).is_none())
                            .and_then(crate::wsl::Wsl::unreachable);
                        let down = Msg::Conn(ConnState::Unreachable {
                            error: better.unwrap_or(error),
                        });
                        if tx.send_blocking(down).is_err() {
                            return;
                        }
                        // Clé refusée : on ne réessaie pas seul (le serveur bannirait l'adresse) ;
                        // choisir à nouveau la machine dans la palette relance la connexion.
                        if refused {
                            return;
                        }
                        if client.remote().is_some() {
                            // Machine distante : chaque essai est une connexion SSH, on espace.
                            retry = (retry * 2).min(Duration::from_secs(30));
                        }
                    }
                }
                std::thread::sleep(retry);
            }
        });
        let stop = self.events_stop.clone();
        cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                // Machine quittée : ses derniers messages ne la concernent plus.
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                if this.update(cx, |this, cx| this.on_msg(msg, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn on_msg(&mut self, msg: Msg, cx: &mut Context<Self>) {
        match msg {
            Msg::Conn(state) => {
                let reconnected = !matches!(self.conn, ConnState::Connected { .. })
                    && matches!(state, ConnState::Connected { .. });
                if matches!(state, ConnState::Unreachable { .. }) {
                    self.terminal = None;
                }
                self.conn = state;
                if reconnected {
                    self.send(Request::ListAgents, cx, |this, result, _| {
                        if let Ok(Response::Agents { agents }) = result {
                            this.agents = agents;
                        }
                    });
                }
                if reconnected
                    && self.view == View::Session
                    && let Some(id) = self.selected.clone()
                {
                    self.attach(id, cx);
                }
            }
            Msg::Event(Event::Snapshot {
                projects,
                sessions,
                goals,
                plans,
            }) => {
                self.projects = projects;
                self.sessions = sessions;
                self.goals = goals;
                self.plans = plans;
                if self
                    .project_filter
                    .as_ref()
                    .is_some_and(|p| !self.projects.iter().any(|x| &x.id == p))
                {
                    self.project_filter = None;
                }
            }
            Msg::Event(Event::Projects { projects }) => self.projects = projects,
            Msg::Event(Event::Session { session }) => self.on_session(*session, cx),
            Msg::Event(Event::Goal { goal }) => {
                match self.goals.iter_mut().find(|g| g.id == goal.id) {
                    Some(g) => *g = *goal,
                    None => self.goals.push(*goal),
                }
            }
            Msg::Event(Event::Plan { plan }) => {
                let before = self
                    .plans
                    .iter()
                    .find(|p| p.project_id == plan.project_id)
                    .map(|p| p.pilot.clone())
                    .unwrap_or_default();
                if let Some((title, body)) = plan::pilot_alert(&before, &plan.pilot) {
                    cx.show_system_notification(SystemNotification {
                        tag: format!("pilote-{}", plan.project_id).into(),
                        title: format!("{} · {title}", self.project_name(&plan.project_id)).into(),
                        body: body.into(),
                        actions: Vec::new(),
                    });
                }
                match self
                    .plans
                    .iter_mut()
                    .find(|p| p.project_id == plan.project_id)
                {
                    Some(p) => *p = *plan,
                    None => self.plans.push(*plan),
                }
            }
            Msg::Event(Event::GoalRemoved { id }) => {
                self.goals.retain(|g| g.id != id);
                if self.selected_goal.as_deref() == Some(id.as_str()) {
                    self.selected_goal = None;
                }
            }
            Msg::Event(Event::SessionRemoved { id }) => {
                self.sessions.retain(|s| s.id != id);
                if self.selected.as_deref() == Some(id.as_str()) {
                    self.selected = None;
                    self.terminal = None;
                    self.view = View::Board;
                }
            }
        }
        cx.notify();
    }

    fn fetch_conversation(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.send(
            Request::GetConversation { id: id.clone() },
            cx,
            move |this, result, _| {
                if this.selected.as_deref() == Some(id.as_str()) {
                    // Le dernier message d'abord ; ensuite on suit, sauf si on lit plus haut.
                    let scroll = &this.conversation_scroll;
                    let below = scroll.max_offset().y + scroll.offset().y;
                    if !matches!(this.conversation, Some(Ok(_))) || below < px(40.) {
                        scroll.scroll_to_bottom();
                    }
                    this.conversation = Some(match result {
                        Ok(Response::Conversation { messages }) => Ok(messages),
                        Ok(other) => Err(format!("réponse inattendue : {other:?}")),
                        Err(e) => Err(e),
                    });
                }
            },
        );
    }

    fn capture(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.preview = Some((url.clone(), Err("Capture en cours…".into())));
        // Sous Windows, le daemon local vit dans WSL2, le plus souvent sans navigateur : Edge ou
        // Chrome capture d'ici, WSL2 relayant `localhost`.
        let browser = if cfg!(windows) && self.client.remote().is_none() {
            koudmen_capture::windows_browser()
        } else {
            None
        };
        if let Some(browser) = browser {
            let target = url.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { koudmen_capture::capture(&browser, &target) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.show_capture(&id, url, result.map_err(|e| e.to_string()));
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
            return;
        }
        let request = Request::Screenshot {
            id: id.clone(),
            url: url.clone(),
        };
        self.send(request, cx, move |this, result, _| {
            let png = match result {
                Ok(Response::Image { png }) => {
                    use base64::Engine;
                    base64::engine::general_purpose::STANDARD
                        .decode(png)
                        .map_err(|e| e.to_string())
                }
                Ok(other) => Err(format!("réponse inattendue : {other:?}")),
                Err(e) => Err(e),
            };
            this.show_capture(&id, url, png);
        });
        cx.notify();
    }

    /// Affiche une capture, sauf si on a changé de session ou d'adresse entre-temps.
    fn show_capture(&mut self, id: &str, url: String, png: Result<Vec<u8>, String>) {
        let expected = self.preview.as_ref().is_some_and(|(u, _)| *u == url);
        if expected && self.selected.as_deref() == Some(id) {
            let image = png.map(|b| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, b)));
            self.preview = Some((url, image));
        }
    }

    fn on_session(&mut self, session: SessionSummary, cx: &mut Context<Self>) {
        // La conversation affichée suit les tours de l'agent.
        if self.show_chat && self.selected.as_deref() == Some(session.id.as_str()) {
            self.fetch_conversation(cx);
        }
        let previous = self
            .sessions
            .iter()
            .position(|s| s.id == session.id)
            .map(|i| std::mem::replace(&mut self.sessions[i], session.clone()));
        if previous.is_none() {
            self.sessions.push(session.clone());
        }
        let was = previous.map(|p| p.state);
        let watching = self.view == View::Session && self.selected.as_deref() == Some(&session.id);
        // Fenêtre fermée (application en arrière-plan) : la session choisie n'est pas sous les yeux.
        let on_screen = watching && !cx.windows().is_empty();
        if session.state == SessionState::WaitingForUser
            && was != Some(SessionState::WaitingForUser)
            && !on_screen
            // Le pilote répond aux fins de tour, et te prévient lui-même quand il t'attend.
            && !self.piloted(&session)
        {
            cx.show_system_notification(SystemNotification {
                tag: session.id.clone().into(),
                title: format!("{} attend ton action", session.title).into(),
                body: session
                    .attention
                    .clone()
                    .unwrap_or_else(|| "L'agent a besoin de toi.".into())
                    .into(),
                actions: Vec::new(),
            });
        }
        if watching && was != Some(session.state) {
            self.fetch_side(session.id.clone(), cx);
        }
        // Reprise de la session affichée : on rattache le terminal.
        let relaunched = was.is_some_and(|w| w.is_terminal()) && !session.state.is_terminal();
        if watching && relaunched {
            self.attach(session.id, cx);
        }
    }

    fn piloted(&self, s: &SessionSummary) -> bool {
        s.fiche.is_some()
            && self
                .plans
                .iter()
                .any(|p| p.project_id == s.project_id && p.pilot.is_on())
    }

    /// Envoie une requête en tâche de fond ; `then` reçoit la réponse sur le fil de l'interface.
    fn send(
        &mut self,
        request: Request,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<Response, String>, &mut Context<Self>) + 'static,
    ) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.request(&request).map_err(|e| e.to_string()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                then(this, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Action sans suite : seule une erreur s'affiche (barre d'état).
    fn send_simple(&mut self, request: Request, cx: &mut Context<Self>) {
        self.send(request, cx, |this, result, _| {
            this.notice = result.err();
        });
    }

    // ---- Navigation ----

    /// Recharge le diff et le journal de la session affichée.
    fn fetch_side(&mut self, id: String, cx: &mut Context<Self>) {
        let req = Request::GetDiff { id: id.clone() };
        let sid = id.clone();
        self.send(req, cx, move |this, result, _| {
            if this.selected.as_deref() == Some(sid.as_str()) {
                this.diff = Some(match result {
                    Ok(Response::Diff { files }) => Ok(files),
                    Ok(other) => Err(format!("réponse inattendue : {other:?}")),
                    Err(e) => Err(e),
                });
                let n = this
                    .diff
                    .as_ref()
                    .and_then(|d| d.as_ref().ok())
                    .map_or(0, Vec::len);
                this.diff_file = this.diff_file.min(n.saturating_sub(1));
            }
        });
        let fid = id.clone();
        self.send(
            Request::ListFiles { id: id.clone() },
            cx,
            move |this, result, _| {
                if this.selected.as_deref() == Some(fid.as_str()) {
                    this.files = Some(match result {
                        Ok(Response::Files { files }) => Ok(files),
                        Ok(other) => Err(format!("réponse inattendue : {other:?}")),
                        Err(e) => Err(e),
                    });
                }
            },
        );
        self.send(
            Request::GetJournal { id: id.clone() },
            cx,
            move |this, result, _| {
                if this.selected.as_deref() == Some(id.as_str())
                    && let Ok(Response::Journal { entries }) = result
                {
                    this.journal = entries;
                }
            },
        );
    }

    fn open_session(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected.as_deref() != Some(id.as_str()) {
            self.diff = None;
            self.diff_file = 0;
            self.journal.clear();
            self.files = None;
            self.file_view = None;
            self.term_tab = None;
            self.show_chat = false;
            self.conversation = None;
            self.preview = None;
        }
        self.fetch_side(id.clone(), cx);
        self.view = View::Session;
        self.notice = None;
        if self.selected.as_deref() != Some(id.as_str()) || self.terminal.is_none() {
            self.attach(id, cx);
        }
        cx.notify();
    }

    fn show_containers(&mut self, cx: &mut Context<Self>) {
        self.view = View::Containers;
        let project = self
            .project_filter
            .clone()
            .or_else(|| self.projects.first().map(|p| p.id.clone()));
        if let Some(project_id) = project {
            let id = project_id.clone();
            self.send(
                Request::GetBoxConfig { project_id },
                cx,
                move |this, result, _| {
                    if let Ok(Response::Text { text }) = result {
                        this.box_config = Some((id, text));
                    }
                },
            );
        }
        cx.notify();
    }

    fn show_board(&mut self, cx: &mut Context<Self>) {
        self.view = View::Board;
        cx.notify();
    }

    /// S'attache au terminal de l'onglet courant de la session `id`.
    fn attach(&mut self, id: String, cx: &mut Context<Self>) {
        let target = self.term_tab.clone().unwrap_or_else(|| id.clone());
        self.attach_to(id, target, cx);
    }

    fn attach_to(&mut self, id: String, target: String, cx: &mut Context<Self>) {
        let (cols, rows) = self.term_size;
        self.selected = Some(id.clone());
        self.terminal = None;
        self.attach_error = None;
        // Revenir au même terminal (Terminal 1 → Agent → Terminal 1) ne doit pas réveiller
        // l'ancien flux : chaque attachement a son numéro.
        self.attach_seq += 1;
        let attach = self.attach_seq;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let attach_id = target.clone();
            let stream = cx
                .background_executor()
                .spawn(async move { client.attach(&attach_id) })
                .await;
            let mut stream = match stream {
                Ok(stream) => stream,
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.attach_seq == attach {
                            this.attach_error = Some(err.to_string());
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let (tx, rx) = async_channel::unbounded::<Vec<u8>>();
            let mut reader = stream.reader;
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 16 * 1024];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 || tx.send_blocking(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
            let _ = stream.writer.resize(cols, rows);
            let attached = this.update(cx, |this, cx| {
                if this.attach_seq != attach {
                    return false;
                }
                this.terminal = Some(AttachedTerminal {
                    attach,
                    model: TerminalModel::new(cols, rows),
                    writer: stream.writer,
                    ended: false,
                });
                cx.notify();
                true
            });
            if !matches!(attached, Ok(true)) {
                return;
            }
            while let Ok(first) = rx.recv().await {
                let mut bytes = first;
                while let Ok(more) = rx.try_recv() {
                    bytes.extend_from_slice(&more);
                }
                let ok = this.update(cx, |this, cx| {
                    let Some(t) = this.terminal.as_mut().filter(|t| t.attach == attach) else {
                        return false;
                    };
                    t.model.feed(&bytes);
                    let replies = t.model.take_replies();
                    if !replies.is_empty() {
                        let _ = t.writer.input(&replies);
                    }
                    cx.notify();
                    true
                });
                if !matches!(ok, Ok(true)) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(t) = this.terminal.as_mut().filter(|t| t.attach == attach) {
                    t.ended = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.focus, cx);
        match action {
            Action::NewSession => self.open_new_session(window, cx),
            Action::AddProject => self.open_add_project(window, cx),
            Action::NewProject => self.open_new_project(window, cx),
            Action::ShowBoard => self.show_board(cx),
            Action::FilterProject(p) => {
                self.project_filter = p;
                self.show_board(cx);
            }
            Action::Open(id) => self.open_session(id, cx),
            Action::Stop(id) => self.send_simple(Request::StopSession { id }, cx),
            Action::Resume(id) => {
                let (cols, rows) = self.term_size;
                let request = Request::ResumeSession {
                    id: id.clone(),
                    cols,
                    rows,
                };
                self.send(request, cx, move |this, result, cx| match result {
                    Ok(_) => this.open_session(id, cx),
                    Err(e) => this.notice = Some(e),
                });
            }
            Action::Remove(id) => self.send_simple(Request::RemoveSession { id }, cx),
            Action::NewGoal => self.open_new_goal(window, cx),
            Action::ShowGoals => {
                self.selected_goal = None;
                self.view = View::Goals;
            }
            Action::OpenGoal(id) => {
                self.selected_goal = Some(id);
                self.view = View::Goals;
            }
            Action::ShowPlan => self.view = View::Plan,
            Action::StartPlanning(project_id) => {
                self.notice = Some("Lancement de la session bureau…".into());
                let (cols, rows) = self.term_size;
                let request = Request::StartPlanning {
                    project_id,
                    note: None,
                    cols,
                    rows,
                };
                self.send(request, cx, |this, result, cx| match result {
                    Ok(Response::SessionCreated { session }) => {
                        this.notice = None;
                        this.on_session(*session.clone(), cx);
                        this.open_session(session.id, cx);
                    }
                    Ok(_) => this.notice = None,
                    Err(e) => this.notice = Some(e),
                });
            }
            Action::StartFiche(project_id, id) => {
                self.notice = Some(format!("Lancement de la fiche {id}…"));
                let (cols, rows) = self.term_size;
                let request = Request::StartFiche {
                    project_id,
                    id,
                    cols,
                    rows,
                };
                self.send(request, cx, |this, result, cx| match result {
                    Ok(Response::SessionCreated { session }) => {
                        this.notice = None;
                        this.on_session(*session.clone(), cx);
                        this.open_session(session.id, cx);
                    }
                    Ok(_) => this.notice = None,
                    Err(e) => this.notice = Some(e),
                });
            }
            Action::RefreshPlan(project_id) => {
                self.notice = Some("Relecture des fiches…".into());
                let request = Request::ListFiches {
                    project_id,
                    refresh: true,
                };
                self.send(request, cx, |this, result, _| {
                    this.notice = result.err();
                });
            }
            Action::Pilot(project_id, action) => {
                self.send_simple(Request::Pilot { project_id, action }, cx)
            }
            Action::CorrectPlan(project_id) => {
                self.project_filter = Some(project_id);
                self.view = View::Plan;
                self.form = Some(Form::new(
                    FormKind::Correct,
                    vec![Field::new(
                        "Ce qui ne va pas",
                        "ex. l'export oublie les devis archivés ; le bureau en fait des fiches",
                        true,
                    )],
                    0,
                    0,
                ));
                window.focus(&self.form_focus, cx);
            }
            Action::AnswerFiche(project_id, fiche) => {
                self.project_filter = Some(project_id);
                self.view = View::Plan;
                let mut form = Form::new(
                    FormKind::Answer,
                    vec![
                        Field::new("Fiche", "", true).with_value(fiche),
                        Field::new(
                            "Ta décision",
                            "le bureau la reporte dans la fiche et le plan",
                            true,
                        ),
                    ],
                    0,
                    0,
                );
                form.focused = 1;
                self.form = Some(form);
                window.focus(&self.form_focus, cx);
            }
            Action::OpenPr(id) => {
                self.notice = Some("Ouverture de la PR…".into());
                self.send(Request::OpenPr { id }, cx, |this, result, _| {
                    this.notice = result.err();
                });
            }
            Action::SwitchAgent(id) => self.open_switch_agent(id, window, cx),
            Action::Host(dest) => self.switch_host(dest, cx),
            Action::AddHost => {
                self.form = Some(Form::new(
                    FormKind::AddHost,
                    vec![Field::new(
                        "Destination SSH",
                        "moi@serveur, moi@serveur:2222 ou un alias de ~/.ssh/config (clé SSH, koudmend lancé dessus)",
                        true,
                    )],
                    0,
                    0,
                ));
                window.focus(&self.form_focus, cx);
            }
            Action::PinSession(id, pinned) => {
                self.send_simple(Request::PinSession { id, pinned }, cx)
            }
            Action::PinProject(id, pinned) => {
                self.send_simple(Request::PinProject { id, pinned }, cx)
            }
            Action::Review(id) => {
                self.notice = Some("Relecture lancée…".into());
                self.send(Request::ReviewSession { id }, cx, |this, result, _| {
                    this.notice = result.err();
                });
            }
            Action::MergePr(id) => {
                self.notice = Some("Merge en cours…".into());
                self.send(Request::MergePr { id }, cx, |this, result, _| {
                    this.notice = result.err();
                });
            }
        }
        cx.notify();
    }

    // ---- Formulaires ----

    fn open_new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.is_empty() {
            return self.open_add_project(window, cx);
        }
        let choice = self
            .project_filter
            .as_ref()
            .and_then(|p| self.projects.iter().position(|x| &x.id == p))
            .unwrap_or(0);
        let base = self.projects[choice].base_branch.clone();
        self.form = Some(Form::new(
            FormKind::NewSession,
            vec![
                Field::new("Titre", "ex. Endpoint GET /devis/export", true),
                Field::new(
                    "Consigne pour l'agent",
                    "facultative : envoyée au démarrage",
                    false,
                ),
                Field::new(
                    "Branche de base",
                    format!("{base} (celle du projet)"),
                    false,
                ),
                Field::new(
                    "Agent",
                    format!(
                        "{} (celui du projet) · {}",
                        self.projects[choice].agent,
                        self.installed_agents()
                    ),
                    false,
                ),
                Field::new(
                    "Modèle",
                    self.models_hint(&self.projects[choice].agent),
                    false,
                ),
                Field::new(
                    "Effort",
                    self.efforts_hint(&self.projects[choice].agent),
                    false,
                ),
            ],
            choice,
            // Le dernier choix : hors projet.
            self.projects.len() + 1,
        ));
        window.focus(&self.form_focus, cx);
        cx.notify();
    }

    fn open_new_goal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.is_empty() {
            return self.open_add_project(window, cx);
        }
        let choice = self
            .project_filter
            .as_ref()
            .and_then(|p| self.projects.iter().position(|x| &x.id == p))
            .unwrap_or(0);
        self.form = Some(Form::new(
            FormKind::Goal,
            vec![Field::new(
                "Décris ce que tu veux obtenir",
                "ex. Export CSV des devis filtrable par centre, avec tests",
                true,
            )],
            choice,
            self.projects.len(),
        ));
        window.focus(&self.form_focus, cx);
        cx.notify();
    }

    fn open_new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = Some(Form::new(
            FormKind::Task,
            vec![
                Field::new("Titre", "ex. Endpoint GET /devis/export", true),
                Field::new(
                    "Consigne pour l'agent",
                    "ce qu'il doit faire, et quand c'est fini",
                    true,
                ),
                Field::new(
                    "Après les tâches",
                    "numéros séparés par des virgules (facultatif)",
                    false,
                ),
                Field::new(
                    "Agent",
                    format!("celui du projet · {}", self.installed_agents()),
                    false,
                ),
                Field::new("Modèle", "celui de l'agent", false),
                Field::new("Effort", "celui de l'agent", false),
            ],
            0,
            0,
        ));
        window.focus(&self.form_focus, cx);
        cx.notify();
    }

    fn selected_goal(&self) -> Option<&Goal> {
        let id = self.selected_goal.as_ref()?;
        self.goals.iter().find(|g| &g.id == id)
    }

    /// Envoie les nouvelles tâches et le parallélisme de l'objectif affiché.
    fn update_goal(&mut self, tasks: Vec<Task>, max_parallel: usize, cx: &mut Context<Self>) {
        let Some(id) = self.selected_goal.clone() else {
            return;
        };
        let request = Request::UpdateGoal {
            id,
            tasks,
            max_parallel,
        };
        self.send(request, cx, |this, result, _| {
            this.notice = result.err();
        });
    }

    fn remove_task(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(goal) = self.selected_goal().cloned() else {
            return;
        };
        let tasks = goal
            .tasks
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, t)| Task {
                // Les numéros après la tâche retirée se décalent.
                depends_on: t
                    .depends_on
                    .iter()
                    .filter(|&&d| d != index)
                    .map(|&d| if d > index { d - 1 } else { d })
                    .collect(),
                ..t.clone()
            })
            .collect();
        self.update_goal(tasks, goal.max_parallel, cx);
    }

    /// Agents installés, pour l'aide des champs « Agent ».
    fn installed_agents(&self) -> String {
        let ids: Vec<&str> = self
            .agents
            .iter()
            .filter(|a| a.installed)
            .map(|a| a.id.as_str())
            .collect();
        if ids.is_empty() {
            "claude, codex, gemini, aider… ou une commande".into()
        } else {
            format!("installés : {}", ids.join(", "))
        }
    }

    fn models_hint(&self, agent: &str) -> String {
        match self.agents.iter().find(|a| a.id == agent) {
            Some(a) if !a.models.is_empty() => format!("par défaut · {}", a.models.join(", ")),
            _ => "par défaut".into(),
        }
    }

    fn efforts_hint(&self, agent: &str) -> String {
        match self.agents.iter().find(|a| a.id == agent) {
            Some(a) if !a.efforts.is_empty() => format!("par défaut · {}", a.efforts.join(", ")),
            _ => "par défaut".into(),
        }
    }

    fn agent_name(&self, id: &str) -> String {
        self.agents
            .iter()
            .find(|a| a.id == id)
            .map_or_else(|| agent_label(id), |a| a.name.clone())
    }

    fn open_switch_agent(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.sessions.iter().find(|s| s.id == id) else {
            return;
        };
        self.selected = Some(id);
        let agent = s.agent.clone();
        self.form = Some(Form::new(
            FormKind::SwitchAgent,
            vec![
                Field::new("Agent", self.installed_agents(), true).with_value(agent.clone()),
                Field::new("Modèle", self.models_hint(&agent), false)
                    .with_value(s.model.clone().unwrap_or_default()),
                Field::new("Effort", self.efforts_hint(&agent), false)
                    .with_value(s.effort.clone().unwrap_or_default()),
            ],
            0,
            0,
        ));
        window.focus(&self.form_focus, cx);
        cx.notify();
    }

    fn open_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = if cfg!(windows) {
            "chemin dans WSL2, ex. /home/moi/code/projet"
        } else {
            "ex. ~/code/projet"
        };
        self.form = Some(Form::new(
            FormKind::AddProject,
            vec![Field::new("Dossier du dépôt Git", placeholder, true)],
            0,
            0,
        ));
        window.focus(&self.form_focus, cx);
        cx.notify();
    }

    fn open_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = if cfg!(windows) {
            "chemin dans WSL2, ex. /home/moi/idees/courses"
        } else {
            "ex. ~/idees/courses : besoins, maquettes, docs"
        };
        self.form = Some(Form::new(
            FormKind::NewProject,
            vec![
                Field::new(
                    "Nom du projet",
                    "ex. courses (lettres, chiffres, - _ .)",
                    true,
                ),
                Field::new("Dossier de besoins et maquettes", source, true),
                Field::new(
                    "Dossier où créer le dépôt",
                    "vide : à côté du dossier de besoins",
                    false,
                ),
                Field::new(
                    "Créer le dépôt privé sur GitHub",
                    "« oui » pour le créer par gh ; vide sinon",
                    false,
                ),
            ],
            0,
            0,
        ));
        window.focus(&self.form_focus, cx);
        cx.notify();
    }

    fn open_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.comment_target = None;
        self.form = Some(Form::new(
            FormKind::Message,
            vec![Field::new(
                "Message",
                "tapé dans le terminal du worker, puis Entrée",
                true,
            )],
            0,
            0,
        ));
        window.focus(&self.form_focus, cx);
        cx.notify();
    }

    fn open_comment(
        &mut self,
        target: (String, u32, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.comment_target = Some(target);
        self.form = Some(Form::new(
            FormKind::Comment,
            vec![Field::new(
                "Commentaire",
                "ex. vérifier l'accès au centre avant l'export",
                true,
            )],
            0,
            0,
        ));
        window.focus(&self.form_focus, cx);
        cx.notify();
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn submit_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current_goal = self.selected_goal().cloned();
        let plan_project = self.plan_project();
        let Some(form) = self.form.as_mut().filter(|f| !f.busy) else {
            return;
        };
        if let Some(label) = form.missing() {
            form.error = Some(format!("« {label} » est obligatoire."));
            cx.notify();
            return;
        }
        if form.kind == FormKind::AddHost {
            let dest = form.value(0).trim().to_owned();
            if !crate::hosts::valid(&dest) {
                form.error = Some("Destination SSH invalide (ex. moi@serveur).".into());
                cx.notify();
                return;
            }
            if let Err(e) = crate::hosts::add(&dest) {
                form.error = Some(e.to_string());
                cx.notify();
                return;
            }
            self.hosts = crate::hosts::list();
            // Le clavier revient à la fenêtre (palette, raccourcis).
            self.close_form(window, cx);
            self.switch_host(Some(dest), cx);
            return;
        }
        form.busy = true;
        let request = match form.kind {
            FormKind::AddProject => Request::AddProject {
                path: expand_home(form.value(0)),
            },
            FormKind::NewProject => {
                let parent = form.value(2).trim();
                Request::NewProject {
                    name: form.value(0).trim().to_owned(),
                    source: expand_home(form.value(1).trim()),
                    parent: (!parent.is_empty()).then(|| expand_home(parent)),
                    github: matches!(
                        form.value(3).trim().to_lowercase().as_str(),
                        "oui" | "o" | "yes" | "y"
                    ),
                    plan: true,
                }
            }
            FormKind::Goal => Request::CreateGoal {
                project_id: self.projects[form.choice.min(self.projects.len() - 1)]
                    .id
                    .clone(),
                text: form.value(0).to_owned(),
                plan: true,
            },
            FormKind::Task => {
                let Some(goal) = current_goal else {
                    form.busy = false;
                    return;
                };
                let depends_on = form
                    .value(2)
                    .split([',', ' ', ';'])
                    .filter_map(|n| n.trim().parse::<usize>().ok())
                    .filter(|n| *n >= 1)
                    .map(|n| n - 1)
                    .collect();
                let mut tasks = goal.tasks.clone();
                let optional = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
                tasks.push(Task {
                    title: form.value(0).to_owned(),
                    prompt: form.value(1).to_owned(),
                    depends_on,
                    session_id: None,
                    agent: optional(form.value(3)),
                    model: optional(form.value(4)),
                    effort: optional(form.value(5)),
                });
                Request::UpdateGoal {
                    id: goal.id,
                    tasks,
                    max_parallel: goal.max_parallel,
                }
            }
            FormKind::Message | FormKind::Comment => {
                let Some(id) = self.selected.clone() else {
                    form.busy = false;
                    return;
                };
                let text = match (&form.kind, &self.comment_target) {
                    (FormKind::Comment, Some((path, line, code))) => format!(
                        "Commentaire de revue sur `{path}`, ligne {line} :\n> {}\n{}",
                        code.trim(),
                        form.value(0)
                    ),
                    _ => form.value(0).to_owned(),
                };
                Request::SendMessage { id, text }
            }
            FormKind::NewSession => {
                let (cols, rows) = self.term_size;
                let optional = |s: &str| Some(s.to_owned()).filter(|s| !s.is_empty());
                Request::CreateSession {
                    project_id: self
                        .projects
                        .get(form.choice)
                        .map_or_else(|| FREE_PROJECT.to_owned(), |p| p.id.clone()),
                    title: form.value(0).to_owned(),
                    prompt: optional(form.value(1)),
                    base_branch: optional(form.value(2)),
                    agent: optional(form.value(3)),
                    model: optional(form.value(4)),
                    effort: optional(form.value(5)),
                    cols,
                    rows,
                }
            }
            FormKind::Correct | FormKind::Answer => {
                let Some(project_id) = plan_project else {
                    form.busy = false;
                    return;
                };
                let action = if form.kind == FormKind::Correct {
                    PilotAction::Correct {
                        text: form.value(0).to_owned(),
                    }
                } else {
                    PilotAction::Answer {
                        fiche: form.value(0).to_owned(),
                        text: form.value(1).to_owned(),
                    }
                };
                Request::Pilot { project_id, action }
            }
            // Traité plus haut, sans requête au daemon.
            FormKind::AddHost => return,
            FormKind::SwitchAgent => {
                let Some(id) = self.selected.clone() else {
                    form.busy = false;
                    return;
                };
                let (cols, rows) = self.term_size;
                let optional = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
                Request::SwitchAgent {
                    id,
                    agent: form.value(0).trim().to_owned(),
                    model: optional(form.value(1)),
                    effort: optional(form.value(2)),
                    cols,
                    rows,
                }
            }
        };
        let new_project = form.kind == FormKind::NewProject;
        self.send(request, cx, move |this, result, cx| match result {
            Ok(Response::ProjectAdded { project }) => {
                this.form = None;
                this.project_filter = Some(project.id);
                // Nouveau projet : sa session bureau démarre, la vue Plan l'ouvre.
                this.view = if new_project { View::Plan } else { View::Board };
            }
            Ok(Response::SessionCreated { session }) => {
                this.form = None;
                this.open_session(session.id, cx);
            }
            Ok(Response::GoalCreated { goal }) => {
                this.form = None;
                this.selected_goal = Some(goal.id);
                this.view = View::Goals;
            }
            Ok(Response::Plan { .. }) => this.form = None,
            Ok(Response::Ok) => {
                this.form = None;
                if let Some(id) = this.selected.clone() {
                    this.fetch_side(id, cx);
                }
            }
            Ok(other) => {
                if let Some(f) = this.form.as_mut() {
                    f.busy = false;
                    f.error = Some(format!("réponse inattendue : {other:?}"));
                }
            }
            Err(e) => {
                if let Some(f) = this.form.as_mut() {
                    f.busy = false;
                    f.error = Some(e);
                }
            }
        });
        cx.notify();
    }

    fn on_form_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let m = &ks.modifiers;
        if cfg!(windows)
            && is_typed_text(
                ks.key_char.as_deref(),
                mods_of(m),
                event.prefer_character_input,
            )
        {
            return;
        }
        let cmd = if cfg!(target_os = "macos") {
            m.platform
        } else {
            m.control
        };
        let edit = match ks.key.as_str() {
            "escape" => return self.close_form(window, cx),
            "enter" => return self.submit_form(window, cx),
            "tab" if m.shift => Edit::Prev,
            "tab" | "down" => Edit::Next,
            "up" => Edit::Prev,
            "left" if cmd => Edit::Cycle(-1),
            "right" if cmd => Edit::Cycle(1),
            "backspace" if m.alt || m.control => Edit::DeleteWord,
            "backspace" => Edit::Backspace,
            "v" if cmd => match cx.read_from_clipboard().and_then(|i| i.text()) {
                Some(text) => Edit::Insert(text.trim().to_owned()),
                None => return,
            },
            "space" if !cmd => Edit::Insert(" ".into()),
            _ if cmd || m.control => return,
            _ => match &ks.key_char {
                Some(c) => Edit::Insert(c.clone()),
                None => return,
            },
        };
        if let Some(form) = self.form.as_mut() {
            form.edit(edit);
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ---- Palette ----

    fn open_palette(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = Some(PaletteState {
            query: query.to_owned(),
            selected: 0,
        });
        window.focus(&self.palette_focus, cx);
        cx.notify();
    }

    fn palette_items(&self) -> Vec<palette::Item> {
        let query = self.palette.as_ref().map_or("", |p| p.query.as_str());
        palette::filter(
            &palette::items(
                &self.projects,
                &self.sessions,
                &self.goals,
                &self.plans,
                &self.hosts,
            ),
            query,
        )
    }

    fn on_palette_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if cfg!(windows)
            && is_typed_text(
                ks.key_char.as_deref(),
                mods_of(&ks.modifiers),
                event.prefer_character_input,
            )
        {
            return;
        }
        let items = self.palette_items();
        let Some(p) = self.palette.as_mut() else {
            return;
        };
        match ks.key.as_str() {
            "escape" => {
                self.palette = None;
                window.focus(&self.focus, cx);
            }
            "enter" => {
                if let Some(item) = items.get(p.selected).cloned() {
                    self.run(item.action, window, cx);
                }
            }
            "down" => p.selected = (p.selected + 1).min(items.len().saturating_sub(1)),
            "up" => p.selected = p.selected.saturating_sub(1),
            "backspace" => {
                p.query.pop();
                p.selected = 0;
            }
            "space" => p.query.push(' '),
            _ if ks.modifiers.control || ks.modifiers.platform => return,
            _ => {
                if let Some(c) = &ks.key_char {
                    p.query.push_str(c);
                    p.selected = 0;
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ---- Terminal ----

    fn open_shell(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let (cols, rows) = self.term_size;
        let request = Request::OpenShell {
            id: id.clone(),
            cols,
            rows,
        };
        self.send(request, cx, move |this, result, cx| match result {
            Ok(Response::Text { text }) if this.selected.as_deref() == Some(id.as_str()) => {
                this.term_tab = Some(text);
                this.attach(id, cx);
            }
            Ok(_) => {}
            Err(e) => this.notice = Some(e),
        });
    }

    fn close_shell(&mut self, shell: String, cx: &mut Context<Self>) {
        if self.term_tab.as_deref() == Some(shell.as_str())
            && let Some(id) = self.selected.clone()
        {
            self.term_tab = None;
            self.attach(id, cx);
        }
        self.send_simple(Request::CloseShell { id: shell }, cx);
    }

    /// Cellule du terminal sous la souris.
    fn cell_at(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let origin = self.term_origin.get();
        let cell_w = self.cell_width?;
        let x = (position.x - origin.x - px(TERM_PAD_X)) / cell_w;
        let y = (position.y - origin.y - px(TERM_PAD_Y)) / px(LINE_H);
        Some((x.max(0.) as usize, y.max(0.) as usize))
    }

    fn on_term_mouse_down(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let Some((col, row)) = self.cell_at(e.position) else {
            return;
        };
        if let Some(t) = self.terminal.as_mut() {
            t.model.select_start(col, row);
            self.selecting = true;
            cx.notify();
        }
    }

    fn on_term_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || e.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        if let (Some((col, row)), Some(t)) = (self.cell_at(e.position), self.terminal.as_mut()) {
            t.model.select_to(col, row);
            cx.notify();
        }
    }

    fn send_input(&mut self, bytes: &[u8]) {
        if let Some(t) = self.terminal.as_mut().filter(|t| !t.ended) {
            t.model.scroll_to_bottom();
            t.model.clear_selection();
            if let Err(err) = t.writer.input(bytes) {
                eprintln!("koudmen : saisie : {err}");
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let m = &ks.modifiers;
        let mac = cfg!(target_os = "macos");
        // Raccourcis globaux : Cmd sous macOS ; ailleurs Ctrl+K et Ctrl+Maj+N/V (Ctrl+N et
        // Ctrl+V gardent leur sens dans le terminal).
        let palette = if mac {
            m.platform && ks.key == "k"
        } else {
            m.control && ks.key == "k"
        };
        let new_session = if mac {
            m.platform && ks.key == "n"
        } else {
            m.control && m.shift && ks.key == "n"
        };
        let paste = if mac {
            m.platform && ks.key == "v"
        } else {
            m.control && m.shift && ks.key == "v"
        };
        let copy = if mac {
            m.platform && ks.key == "c"
        } else {
            m.control && m.shift && ks.key == "c"
        };
        if palette {
            self.open_palette("", window, cx);
        } else if new_session {
            self.open_new_session(window, cx);
        } else if self.view != View::Session {
            return;
        } else if copy {
            if let Some(text) = self.terminal.as_ref().and_then(|t| t.model.selected_text()) {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        } else if paste {
            let text = cx.read_from_clipboard().and_then(|item| item.text());
            if let (Some(text), Some(t)) = (text, self.terminal.as_ref()) {
                let bytes = paste_bytes(&text, t.model.mode());
                self.send_input(&bytes);
            }
        } else if cfg!(windows)
            && is_typed_text(
                ks.key_char.as_deref(),
                mods_of(m),
                event.prefer_character_input,
            )
        {
            // Le caractère (touche morte comprise) revient par `replace_text_in_range`.
            return;
        } else {
            let app_cursor = self.terminal.as_ref().is_some_and(|t| {
                t.model
                    .mode()
                    .contains(alacritty_terminal::term::TermMode::APP_CURSOR)
            });
            let Some(bytes) = key_to_bytes(&ks.key, ks.key_char.as_deref(), mods_of(m), app_cursor)
            else {
                return;
            };
            self.send_input(&bytes);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn selected_session(&self) -> Option<&SessionSummary> {
        let id = self.selected.as_ref()?;
        self.sessions.iter().find(|s| &s.id == id)
    }

    fn shows_attention(s: &SessionSummary) -> bool {
        s.attention.is_some()
            && matches!(
                s.state,
                SessionState::WaitingForUser | SessionState::Stopped | SessionState::Failed
            )
    }

    /// Ajuste la taille du terminal à la zone disponible et prévient le daemon.
    fn fit_terminal(&mut self, window: &mut Window) {
        let cell_w = *self.cell_width.get_or_insert_with(|| {
            let text_system = window.text_system();
            let font_id = text_system.resolve_font(&font(MONO));
            text_system
                .advance(font_id, px(FONT_SIZE), 'm')
                .map(|s| s.width)
                .unwrap_or(px(FONT_SIZE * 0.6))
        });
        let attention = if self.selected_session().is_some_and(Self::shows_attention) {
            ATTENTION_H
        } else {
            0.
        };
        let viewport = window.viewport_size();
        self.show_aside = viewport.width >= px(ASIDE_MIN_VIEWPORT);
        let aside = if self.show_aside { ASIDE_W + 1. } else { 0. };
        let width = viewport.width - px(SIDEBAR_W + 1. + aside + 2. * TERM_PAD_X);
        let height = viewport.height
            - px(TOPBAR_H
                + SESSION_HEAD_H
                + attention
                + PTY_STRIP_H
                + MSG_BAR_H
                + STATUS_H
                + 2. * TERM_PAD_Y);
        let cols = (width / cell_w).floor().max(2.) as u16;
        let rows = (height / px(LINE_H)).floor().max(1.) as u16;
        self.term_size = (cols, rows);
        if let Some(t) = self.terminal.as_mut()
            && t.model.resize(cols, rows)
            && !t.ended
        {
            let _ = t.writer.resize(cols, rows);
        }
    }

    // ---- Rendu ----

    fn project_name(&self, id: &str) -> String {
        if id == FREE_PROJECT {
            return "Hors projet".into();
        }
        self.projects
            .iter()
            .find(|p| p.id == id)
            .map_or_else(|| id.to_owned(), |p| p.name.clone())
    }

    fn live_count(&self) -> usize {
        self.sessions
            .iter()
            .filter(|s| !s.state.is_terminal())
            .count()
    }

    fn render_topbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let project = self
            .project_filter
            .as_ref()
            .map_or_else(|| "Tous les projets".to_owned(), |p| self.project_name(p));
        let max = match &self.conn {
            ConnState::Connected { max_sessions, .. } => max_sessions.to_string(),
            _ => "–".into(),
        };
        div()
            .h(px(TOPBAR_H))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .bg(rgb(CHROME))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(gpui::img(symbol()).size(px(16.)).flex_none())
                    .child("Koudmen"),
            )
            .child(
                button("project-picker", format!("{project} ▾"), false).on_click(
                    cx.listener(|this, _, window, cx| this.open_palette("Projet ", window, cx)),
                ),
            )
            .child(
                div()
                    .id("search")
                    .flex_1()
                    .max_w(px(480.))
                    .h(px(32.))
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(CONTROL_BORDER))
                    .bg(rgb(CONTROL))
                    .text_color(rgb(MUTED))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(SELECTED)))
                    .on_click(cx.listener(|this, _, window, cx| this.open_palette("", window, cx)))
                    .child("Rechercher ou lancer une action…")
                    .child(pill(shortcut("K")).font_family(MONO)),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        pill(format!(
                            "Machine : {}",
                            self.client.remote().unwrap_or("celle-ci")
                        ))
                        .id("host-pill")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_palette("Machine", window, cx)
                        })),
                    )
                    .child(pill("Abonnement · interactif"))
                    .child(pill(format!("{} / {max} sessions", self.live_count())))
                    .child(button("new-session", "Nouvelle session", false).on_click(
                        cx.listener(|this, _, window, cx| this.open_new_session(window, cx)),
                    ))
                    .child(button("new-goal", "+ Nouvel objectif", true).on_click(
                        cx.listener(|this, _, window, cx| this.open_new_goal(window, cx)),
                    )),
            )
    }

    fn nav_item(
        id: impl Into<SharedString>,
        selected: bool,
        dot: Option<u32>,
        label: impl Into<SharedString>,
    ) -> gpui::Stateful<gpui::Div> {
        let id: SharedString = id.into();
        div()
            .id(id)
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(rgb(if selected { TEXT } else { MUTED }))
            .when(selected, |d| d.bg(rgb(SELECTED)))
            .hover(|d| d.bg(rgb(CONTROL)).text_color(rgb(TEXT)))
            .when_some(dot, |d, c| {
                d.child(div().flex_none().size_2().rounded_full().bg(rgb(c)))
            })
            .child(div().min_w_0().truncate().child(label.into()))
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div()
            .id("sidebar")
            .w(px(SIDEBAR_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p_3()
            .overflow_y_scroll()
            .bg(rgb(CHROME))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                Self::nav_item("nav-board", self.view == View::Board, None, "▦  Kanban")
                    .on_click(cx.listener(|this, _, _, cx| this.show_board(cx))),
            )
            .child(
                Self::nav_item(
                    "nav-session",
                    self.view == View::Session,
                    None,
                    "▤  Sessions",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let id = this.selected.clone().or_else(|| {
                        this.sessions
                            .iter()
                            .find(|s| !s.state.is_terminal())
                            .map(|s| s.id.clone())
                    });
                    if let Some(id) = id {
                        this.open_session(id, cx);
                    }
                })),
            )
            .child(
                Self::nav_item("nav-goals", self.view == View::Goals, None, "◇  Objectifs")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Action::ShowGoals, window, cx)),
                    ),
            )
            .child(
                Self::nav_item("nav-plan", self.view == View::Plan, None, "◈  Plan").on_click(
                    cx.listener(|this, _, window, cx| this.run(Action::ShowPlan, window, cx)),
                ),
            )
            .child(
                Self::nav_item(
                    "nav-containers",
                    self.view == View::Containers,
                    None,
                    "◫  Conteneurs",
                )
                .on_click(cx.listener(|this, _, _, cx| this.show_containers(cx))),
            )
            .child(section("PROJETS"))
            .child(
                Self::nav_item(
                    "project-all",
                    self.project_filter.is_none(),
                    None,
                    "Tous les projets",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.project_filter = None;
                    this.show_board(cx);
                })),
            );
        let mut projects: Vec<&Project> = self.projects.iter().collect();
        projects.sort_by_key(|p| !p.pinned);
        for p in projects {
            let in_project = || self.sessions.iter().filter(|s| s.project_id == p.id);
            let dot = if in_project().any(|s| s.state == SessionState::WaitingForUser) {
                ACCENT
            } else if in_project().any(|s| !s.state.is_terminal()) {
                BLUE
            } else {
                MUTED
            };
            let id = p.id.clone();
            nav = nav.child(
                Self::nav_item(
                    format!("project-{}", p.id),
                    self.project_filter.as_deref() == Some(p.id.as_str()),
                    Some(dot),
                    if p.pinned {
                        format!("★ {}", p.name)
                    } else {
                        p.name.clone()
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.project_filter = Some(id.clone());
                    this.show_board(cx);
                })),
            );
        }
        nav = nav.child(
            Self::nav_item("project-add", false, None, "+ Ajouter un projet")
                .text_color(rgb(ACCENT))
                .on_click(cx.listener(|this, _, window, cx| this.open_add_project(window, cx))),
        );
        // Sessions actives, et épinglées (en tête, même terminées).
        let mut live: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| !s.state.is_terminal() || s.pinned)
            .filter(|s| {
                self.project_filter
                    .as_ref()
                    .is_none_or(|p| &s.project_id == p)
            })
            .collect();
        live.sort_by_key(|s| !s.pinned);
        if !live.is_empty() {
            nav = nav.child(section("SESSIONS ACTIVES"));
            for s in live {
                let id = s.id.clone();
                let selected =
                    self.view == View::Session && self.selected.as_deref() == Some(s.id.as_str());
                nav = nav.child(
                    Self::nav_item(
                        format!("session-{}", s.id),
                        selected,
                        Some(state_color(s.state)),
                        if s.pinned {
                            format!("★ {}", s.id)
                        } else {
                            s.id.clone()
                        },
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_session(id.clone(), cx);
                        window.focus(&this.focus, cx);
                    })),
                );
            }
        }
        nav
    }

    fn render_card(&self, s: &SessionSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = s.state == SessionState::WaitingForUser;
        let column = Column::of(s.state);
        let status = s
            .attention
            .clone()
            .filter(|_| !waiting)
            .unwrap_or_else(|| state_label(s.state).to_owned());
        let when = match (
            elapsed(s.started_at).filter(|_| !s.state.is_terminal()),
            s.usage
                .as_ref()
                .map(|u| format_tokens(tokens(u)).replace(" tokens", "")),
        ) {
            (Some(t), Some(u)) => Some(format!("{t} · {u}")),
            (t, u) => t.or(u),
        };
        let id = s.id.clone();
        let mut pills = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .child(pill(agent_label(&s.agent)));
        if self.project_filter.is_none() {
            pills = pills.child(pill(self.project_name(&s.project_id)));
        }
        if let Some(pr) = &s.pr {
            pills = pills.child(pr_pill(pr));
        }
        if !s.services.is_empty() {
            let names: Vec<&str> = s.services.iter().map(|x| x.name.as_str()).collect();
            pills = pills.child(pill(format!("box · {}", names.join(" + "))));
        }
        let action =
            |label: &'static str, primary: bool, action: Action, cx: &mut Context<Self>| {
                button(
                    SharedString::from(format!("{label}-{}", s.id)),
                    label,
                    primary,
                )
                .flex_1()
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(action.clone(), window, cx);
                }))
            };
        let mut actions = div().flex().gap_2();
        if s.state == SessionState::ReadyToMerge {
            actions = actions.child(action(
                "Merger et nettoyer",
                true,
                Action::MergePr(s.id.clone()),
                cx,
            ));
        } else if waiting {
            actions = actions
                .child(action("Ouvrir", true, Action::Open(s.id.clone()), cx))
                .child(action("Arrêter", false, Action::Stop(s.id.clone()), cx));
        } else if s.state.is_terminal() {
            if s.state.can_resume() {
                actions =
                    actions.child(action("Reprendre", true, Action::Resume(s.id.clone()), cx));
            }
            actions = actions.child(action("Retirer", false, Action::Remove(s.id.clone()), cx));
        }
        div()
            .id(SharedString::from(format!("card-{}", s.id)))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(if waiting { ACCENT } else { BORDER }))
            .bg(rgb(if waiting { WAITING_BG } else { PANEL }))
            .cursor_pointer()
            .hover(|d| d.border_color(rgb(if waiting { ACCENT } else { CONTROL_BORDER })))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_session(id.clone(), cx);
                window.focus(&this.focus, cx);
            }))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(s.title.clone()),
            )
            .child(
                div()
                    .font_family(MONO)
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(match &s.pr {
                        Some(pr) => format!("{} · PR #{}", s.branch, pr.number),
                        None => s.branch.clone(),
                    }),
            )
            .child(pills)
            .when(waiting, |d| {
                d.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(ACCENT_SOFT))
                        .child(
                            s.attention
                                .clone()
                                .unwrap_or_else(|| "L'agent a besoin de toi.".into()),
                        ),
                )
            })
            .when(!waiting, |d| {
                d.child(
                    div()
                        .flex()
                        .justify_between()
                        .gap_2()
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child(
                            div()
                                .overflow_hidden()
                                .text_color(rgb(if column == Column::Finished {
                                    MUTED
                                } else {
                                    state_color(s.state)
                                }))
                                .child(format!("● {status}")),
                        )
                        .children(when),
                )
            })
            .when(
                waiting || s.state.is_terminal() || s.state == SessionState::ReadyToMerge,
                |d| d.child(actions),
            )
    }

    fn render_board(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .project_filter
            .as_ref()
            .map_or_else(|| "Tous les projets".to_owned(), |p| self.project_name(p));
        let mine: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| {
                self.project_filter
                    .as_ref()
                    .is_none_or(|p| &s.project_id == p)
            })
            .collect();
        let waiting = mine
            .iter()
            .filter(|s| s.state == SessionState::WaitingForUser)
            .count();
        let live = mine.iter().filter(|s| !s.state.is_terminal()).count();
        let mut grid = div().flex().gap_3().min_w(px(6. * 170. + 5. * 12.));
        for (col, cards) in board::columns(&self.sessions, self.project_filter.as_deref()) {
            let count_color = match col {
                Column::Running => BLUE,
                Column::Waiting => ACCENT,
                Column::NeedsFix => RED,
                Column::Ready => GREEN,
                Column::Review | Column::Finished => PILL_TEXT,
            };
            let mut column = div()
                .flex_1()
                .min_w(px(170.))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(PILL_TEXT))
                        .child(col.title())
                        .child(
                            div()
                                .text_color(rgb(count_color))
                                .child(cards.len().to_string()),
                        ),
                );
            for s in cards {
                column = column.child(self.render_card(s, cx));
            }
            grid = grid.child(column);
        }
        let empty = mine.is_empty();
        let goal = self.goals.iter().rev().find(|g| {
            g.status == GoalStatus::Running
                && self
                    .project_filter
                    .as_ref()
                    .is_none_or(|p| &g.project_id == p)
        });
        let heading = match goal {
            Some(g) => {
                let merged = merged_tasks(g, &self.sessions);
                let n = g.tasks.len().max(1);
                let id = g.id.clone();
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .id("current-goal")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.run(Action::OpenGoal(id.clone()), window, cx)
                            }))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(MUTED))
                                    .child("Objectif en cours"),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(g.text.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "{merged} PR mergée{} sur {}",
                                if merged > 1 { "s" } else { "" },
                                g.tasks.len()
                            ))
                            .child(
                                div()
                                    .w(px(160.))
                                    .h(px(6.))
                                    .rounded(px(3.))
                                    .bg(rgb(BORDER))
                                    .child(
                                        div()
                                            .h(px(6.))
                                            .rounded(px(3.))
                                            .bg(rgb(ACCENT))
                                            .w(px(160. * merged as f32 / n as f32)),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            None => div()
                .flex()
                .items_end()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(MUTED))
                                .child("Projet"),
                        )
                        .child(
                            div()
                                .mt_1()
                                .text_size(px(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        ),
                )
                .child(div().text_color(rgb(MUTED)).child(format!(
                    "{live} en cours · {waiting} attend{} ton action",
                    if waiting > 1 { "ent" } else { "" }
                )))
                .into_any_element(),
        };
        div()
            .id("board")
            .flex_1()
            .flex()
            .flex_col()
            .gap_4()
            .px_6()
            .py_5()
            .overflow_scroll()
            .child(heading)
            .when(empty, |d| {
                let hint = if self.projects.is_empty() {
                    "Ajoute un projet (un dépôt Git), puis lance une session. Chaque session a son worktree et sa branche koudmen/…"
                } else {
                    "Aucune session ici. « + Nouvelle session » ou ⌘N / Ctrl+Maj+N pour en lancer une."
                };
                d.child(div().text_color(rgb(MUTED)).child(hint))
            })
            .child(grid)
    }

    /// Projet de la vue Plan : le projet filtré, sinon le premier qui a un plan.
    fn plan_project(&self) -> Option<String> {
        self.project_filter
            .clone()
            .or_else(|| self.plans.first().map(|p| p.project_id.clone()))
            .or_else(|| self.projects.first().map(|p| p.id.clone()))
    }

    fn render_plan(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .id("plan")
            .flex_1()
            .flex()
            .flex_col()
            .gap_4()
            .px_6()
            .py_5()
            .overflow_scroll();
        let Some(project_id) = self.plan_project() else {
            return page.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Ajoute un projet (un dépôt Git) pour voir son plan."),
            );
        };
        let plan = self.plans.iter().find(|p| p.project_id == project_id);
        let planning = plan
            .and_then(|p| p.planning_session.as_ref())
            .and_then(|id| self.sessions.iter().find(|s| &s.id == id))
            .filter(|s| !s.state.is_terminal());
        let subtitle = match plan {
            Some(p) if !p.fiches.is_empty() => {
                format!("{} · lues dans {}", plan::summary(p), p.source)
            }
            Some(p) => format!("Aucune fiche dans {} ({})", p.dir, p.source),
            None => "Aucune fiche : lance la session bureau pour écrire le plan.".to_owned(),
        };
        let bureau = match planning {
            Some(s) => {
                let id = s.id.clone();
                button("plan-bureau", "Ouvrir le bureau", true).on_click(cx.listener(
                    move |this, _, window, cx| this.run(Action::Open(id.clone()), window, cx),
                ))
            }
            None => {
                let pid = project_id.clone();
                button(
                    "plan-bureau",
                    "Session bureau",
                    plan.is_none_or(|p| p.fiches.is_empty()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Action::StartPlanning(pid.clone()), window, cx)
                }))
            }
        };
        let pid = project_id.clone();
        let refresh = button("plan-refresh", "Relire", false).on_click(cx.listener(
            move |this, _, window, cx| this.run(Action::RefreshPlan(pid.clone()), window, cx),
        ));
        let toggle = button(
            "plan-done",
            if self.plan_show_done {
                "Cacher les faites"
            } else {
                "Montrer les faites"
            },
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.plan_show_done = !this.plan_show_done;
            cx.notify();
        }));
        let heading = div()
            .flex()
            .items_end()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child("Plan"),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.project_name(&project_id)),
                    )
                    .child(div().mt_1().text_color(rgb(MUTED)).child(subtitle)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(toggle)
                    .child(refresh)
                    .child(bureau),
            );
        let mut page = page.child(heading);
        let Some(plan) = plan else {
            return page;
        };
        for line in plan.error.iter().chain(plan.warnings.iter()).take(5) {
            page = page.child(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(ACCENT_SOFT))
                    .child(line.clone()),
            );
        }
        if !plan.fiches.is_empty() {
            page = page.child(self.render_pilot(plan, cx));
        }
        let mut grid = div().flex().gap_3();
        // Jalons entièrement faits : une seule colonne compacte en fin de vue, pour que ceux qui
        // ont du travail tiennent dans la fenêtre.
        let (cols, finished): (Vec<_>, Vec<_>) = plan::columns(plan, self.plan_show_done)
            .into_iter()
            .partition(|c| self.plan_show_done || !c.fiches.is_empty());
        for col in cols {
            let mut column = div()
                .w(px(260.))
                .flex_none()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(PILL_TEXT))
                        .child(col.title.clone())
                        .child(div().text_color(rgb(MUTED)).child(format!(
                            "{}/{}",
                            col.total - col.fiches.len(),
                            col.total
                        ))),
                );
            for f in &col.fiches {
                column = column.child(self.render_fiche(&project_id, f, cx));
            }
            if col.hidden_done > 0 {
                column = column.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(
                    format!(
                        "✓ {} faite{}",
                        col.hidden_done,
                        if col.hidden_done > 1 { "s" } else { "" }
                    ),
                ));
            }
            grid = grid.child(column);
        }
        if !finished.is_empty() {
            let mut column = div()
                .w(px(200.))
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .mb_1()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(PILL_TEXT))
                        .child("Jalons terminés"),
                );
            for col in &finished {
                column = column.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child(format!("✓ {} · {} faites", col.title, col.hidden_done)),
                );
            }
            grid = grid.child(column);
        }
        page.child(grid)
    }

    /// Bandeau du pilote : état, compteurs, ordres, puis ce qui t'attend.
    fn render_pilot(&self, plan: &koudmen_proto::Plan, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &plan.pilot;
        let color = plan::pilot_color(p.status);
        let order = |id: String, label: String, primary: bool, action: Action| {
            button(SharedString::from(id), label, primary).on_click(
                cx.listener(move |this, _, window, cx| this.run(action.clone(), window, cx)),
            )
        };
        let pid = plan.project_id.clone();
        let pilot = |a: PilotAction| Action::Pilot(pid.clone(), a);
        let mut actions = div().flex().flex_none().gap_2();
        if let Some(url) = p.dashboard.clone() {
            actions = actions.child(
                button("pilot-dashboard", "Sur GitHub", false)
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
            );
        }
        if let Some(m) = &p.awaiting {
            let id = Some(m.clone());
            actions = actions
                .child(order(
                    "pilot-correct".into(),
                    "Corriger…".into(),
                    false,
                    Action::CorrectPlan(pid.clone()),
                ))
                .child(order(
                    "pilot-validate".into(),
                    format!("Valider {m}"),
                    true,
                    pilot(PilotAction::Validate { id }),
                ));
        }
        if p.is_on() {
            actions = actions.child(if p.status == koudmen_proto::PilotStatus::Paused {
                order(
                    "pilot-on".into(),
                    "Reprendre".into(),
                    true,
                    pilot(PilotAction::On),
                )
            } else {
                order(
                    "pilot-pause".into(),
                    "Pause".into(),
                    false,
                    pilot(PilotAction::Pause),
                )
            });
            actions = actions.child(order(
                "pilot-off".into(),
                "Arrêter".into(),
                false,
                pilot(PilotAction::Off),
            ));
        } else {
            actions = actions.child(order(
                "pilot-on".into(),
                "Piloter".into(),
                true,
                pilot(PilotAction::On),
            ));
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(if color == ACCENT { ACCENT } else { BORDER }))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        pill(format!("● {}", plan::pilot_label(p.status)))
                            .text_color(rgb(color))
                            .border_color(rgb(if color == MUTED {
                                CONTROL_BORDER
                            } else {
                                color
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(MUTED))
                            .child(plan::pilot_summary(p, now())),
                    )
                    .child(actions),
            );
        // Ce que le jalon livre : ses PR, pour les relire avant de valider.
        if let Some(m) = &p.awaiting {
            let name = |f: &koudmen_proto::Fiche| f.milestone.clone();
            for f in plan.fiches.iter().filter(|f| name(f).as_ref() == Some(m)) {
                let session = f
                    .session_id
                    .as_ref()
                    .and_then(|id| self.sessions.iter().find(|s| &s.id == id));
                let Some((s, pr)) = session.and_then(|s| Some((s, s.pr.as_ref()?))) else {
                    continue;
                };
                let url = pr.url.clone();
                let used = s.usage.as_ref().map_or(String::new(), |u| {
                    format!(" · {} tokens", format_tokens(tokens(u)))
                });
                panel = panel.child(
                    div()
                        .id(SharedString::from(format!("pilot-pr-{}", f.id)))
                        .flex()
                        .gap_2()
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                        .child(
                            div()
                                .text_color(rgb(ACCENT_SOFT))
                                .child(format!("PR #{}", pr.number)),
                        )
                        .child(format!("{} {}", f.id, f.title))
                        .child(div().text_color(rgb(MUTED)).child(format!(
                            "{}{used}",
                            if pr.merged { "mergée" } else { "prête" }
                        ))),
                );
            }
        }
        for (i, q) in p.questions.iter().enumerate() {
            // Un trait par ligne : on voit à quelle fiche va chaque bouton.
            let mut row = div()
                .flex()
                .items_center()
                .gap_3()
                .pt_2()
                .border_t_1()
                .border_color(rgb(BORDER))
                .child(
                    div()
                        .flex_none()
                        .font_family(MONO)
                        .text_size(px(11.5))
                        .text_color(rgb(ACCENT_SOFT))
                        .child(q.fiche.clone()),
                )
                .child(markdown::render(&q.text).flex_1().min_w_0());
            if let Some(id) = q
                .session_id
                .clone()
                .filter(|id| self.sessions.iter().any(|s| &s.id == id))
            {
                row = row.child(order(
                    format!("pilot-open-{i}"),
                    if q.can_validate {
                        "Relire"
                    } else {
                        "Répondre"
                    }
                    .into(),
                    false,
                    Action::Open(id),
                ));
            }
            if q.decision {
                row = row.child(order(
                    format!("pilot-answer-{i}"),
                    "Répondre…".into(),
                    false,
                    Action::AnswerFiche(pid.clone(), q.fiche.clone()),
                ));
            }
            // La validation du jalon, en haut, couvre déjà ses fiches.
            let covered = p.awaiting.is_some()
                && plan
                    .fiche(&q.fiche)
                    .is_some_and(|f| f.milestone == p.awaiting);
            if q.can_validate && !covered {
                let id = Some(q.fiche.clone());
                row = row.child(order(
                    format!("pilot-validate-{i}"),
                    "Valider".into(),
                    true,
                    pilot(PilotAction::Validate { id }),
                ));
            }
            panel = panel.child(row);
        }
        panel
    }

    fn render_fiche(
        &self,
        project_id: &str,
        f: &koudmen_proto::Fiche,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let color = plan::state_color(f.state);
        let ready = f.state == koudmen_proto::FicheState::Ready;
        let mut pills = div().flex().flex_wrap().gap(px(6.)).child(
            pill(format!("● {}", plan::state_label(f.state)))
                .text_color(rgb(color))
                .border_color(rgb(if color == MUTED {
                    CONTROL_BORDER
                } else {
                    color
                })),
        );
        match &f.publication {
            Some(v) if v.is_empty() => pills = pills.child(pill("⬆ publication")),
            Some(v) => pills = pills.child(pill(format!("⬆ version {v}"))),
            None => {}
        }
        if let Some(why) = f.gate().filter(|_| f.sensitive || f.publication.is_none()) {
            pills = pills.child(pill(format!("⏸ {why}")));
        }
        if let Some(m) = &f.model {
            pills = pills.child(pill(m.clone()));
        }
        let mut actions = div().flex().gap_2();
        if ready {
            let (pid, id) = (project_id.to_owned(), f.id.clone());
            actions = actions.child(
                button(
                    SharedString::from(format!("start-{}", f.id)),
                    "Lancer",
                    true,
                )
                .flex_1()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Action::StartFiche(pid.clone(), id.clone()), window, cx)
                })),
            );
        }
        if let Some(sid) = f.session_id.clone()
            && self.sessions.iter().any(|s| s.id == sid)
        {
            actions = actions.child(
                button(
                    SharedString::from(format!("open-{}", f.id)),
                    "Session",
                    false,
                )
                .flex_1()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Action::Open(sid.clone()), window, cx)
                })),
            );
        }
        let waiting = f.state == koudmen_proto::FicheState::Waiting && !f.missing.is_empty();
        div()
            .id(SharedString::from(format!("fiche-{}", f.id)))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(if ready { GREEN } else { BORDER }))
            .bg(rgb(PANEL))
            .child(
                div()
                    .font_family(MONO)
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(f.id.clone()),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(3)
                    .child(f.title.clone()),
            )
            .child(pills)
            .when(waiting, |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child(format!("Attend : {}", f.missing.join(", "))),
                )
            })
            .child(actions)
    }

    fn render_containers(&self) -> impl IntoElement {
        let (supported, host) = match &self.conn {
            ConnState::Connected {
                containers, host, ..
            } => (*containers, host.clone()),
            _ => (false, "daemon injoignable".to_owned()),
        };
        // Le daemon peut tourner sur une autre machine que l'interface : c'est son hôte qui compte.
        let mac = host.starts_with("macOS");
        // Un conteneur partagé apparaît dans plusieurs sessions : une ligne par conteneur.
        let mut services: Vec<(&ServiceInfo, String)> = Vec::new();
        for s in &self.sessions {
            for svc in &s.services {
                if !services.iter().any(|(r, _)| r.container == svc.container) {
                    let owner = if svc.shared {
                        "projet".to_owned()
                    } else {
                        s.id.clone()
                    };
                    services.push((svc, owner));
                }
            }
        }
        // Bacs à sable des agents : un conteneur par session qui en a un.
        let sandboxes: Vec<ServiceInfo> = self
            .sessions
            .iter()
            .filter_map(|s| {
                Some(ServiceInfo {
                    name: "agent".into(),
                    container: format!("agent-{}", s.id),
                    image: s.sandbox.clone()?,
                    port: None,
                    shared: false,
                    state: if s.state.is_terminal() || s.state == SessionState::Preparing {
                        ServiceState::Stopped
                    } else {
                        ServiceState::Running
                    },
                    error: None,
                })
            })
            .collect();
        let mut rows: Vec<(&ServiceInfo, String)> = sandboxes
            .iter()
            .map(|b| (b, b.container.trim_start_matches("agent-").to_owned()))
            .chain(services)
            .collect();
        rows.sort_by(|a, b| a.1.cmp(&b.1));
        let running = rows
            .iter()
            .filter(|(r, _)| r.state == ServiceState::Running)
            .count();
        let tile = |label: &'static str, value: String, detail: &'static str| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(label))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(value))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child(detail),
                )
        };
        let cell = |w: f32, text: String, mono: bool| {
            div()
                .w(px(w))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .when(mono, |d| d.font_family(MONO).text_size(px(12.)))
                .child(text)
        };
        let header = div()
            .flex()
            .px_3()
            .py_2()
            .gap_2()
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .child(cell(210., "Nom".into(), false))
            .child(cell(70., "Rôle".into(), false))
            .child(cell(150., "Image".into(), false))
            .child(cell(130., "Session".into(), false))
            .child(cell(80., "Port hôte".into(), false))
            .child(cell(150., "État".into(), false));
        let mut table = div()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(header);
        if rows.is_empty() {
            table = table.child(
                div()
                    .p_3()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .text_color(rgb(MUTED))
                    .child("Aucun service. Déclare-les dans koudmen.toml à la racine du dépôt : chaque session aura les siens."),
            );
        }
        for (svc, owner) in rows {
            let (label, color) = service_state(svc);
            table = table.child(
                div()
                    .flex()
                    .items_center()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .child(cell(210., svc.container.clone(), true))
                    .child(cell(
                        70.,
                        if svc.name == "agent" && svc.container.starts_with("agent-") {
                            "Bac à sable".into()
                        } else {
                            "Service".into()
                        },
                        false,
                    ))
                    .child(cell(150., svc.image.clone(), true))
                    .child(cell(130., owner, false))
                    .child(cell(
                        80.,
                        svc.port.map_or("—".into(), |p| p.to_string()),
                        true,
                    ))
                    .child(cell(150., format!("● {label}"), false).text_color(rgb(color))),
            );
        }
        let config = self.box_config.as_ref().map(|(project, text)| {
            let text = if text.trim().is_empty() {
                "# pas de koudmen.toml dans ce dépôt\n\n[services.postgres]\nimage = \"postgres:16\"\nport = 5432  # → DATABASE_URL".to_owned()
            } else {
                text.clone()
            };
            let mut lines = div()
                .flex()
                .flex_col()
                .font_family(MONO)
                .text_size(px(12.))
                .line_height(px(19.));
            for l in text.lines() {
                let color = if l.trim_start().starts_with('[') {
                    ACCENT_SOFT
                } else if l.trim_start().starts_with('#') {
                    MUTED
                } else {
                    TERM_TEXT
                };
                lines = lines.child(div().whitespace_nowrap().text_color(rgb(color)).child(l.to_owned()));
            }
            div()
                .w(px(300.))
                .flex_none()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(div().font_family(MONO).child("koudmen.toml"))
                        .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(self.project_name(project))),
                )
                .child(lines)
        });
        div()
            .id("containers")
            .flex_1()
            .flex()
            .flex_col()
            .gap_4()
            .px_6()
            .py_5()
            .overflow_y_scroll()
            .child(
                div()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Conteneurs"),
                    )
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child("koudmen-box · sans Docker, sans démon root"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(tile(
                        "Runtime",
                        match (supported, mac) {
                            (false, _) => "indisponible ici".into(),
                            (true, true) => "moteur d'Apple".into(),
                            (true, false) => "libcontainer · rootless".into(),
                        },
                        match (supported, mac) {
                            (false, true) => "puce Apple et macOS 26 ou plus requis",
                            (false, false) => "Linux, WSL2 et macOS seulement",
                            (true, true) => "une petite machine virtuelle par service",
                            (true, false) => "cgroups v2 · utilisateur non root",
                        },
                    ))
                    .child(tile(
                        "Hôte",
                        host,
                        if mac {
                            "bac à sable de l'agent : pas encore"
                        } else {
                            "uid subordonnés (newuidmap)"
                        },
                    ))
                    .child(tile(
                        "Réseau",
                        if mac {
                            "isolé · un port publié par service".into()
                        } else {
                            "hôte · un port libre par service".into()
                        },
                        if mac {
                            "publié sur 127.0.0.1 seulement"
                        } else {
                            "isolation réseau à venir"
                        },
                    ))
                    .child(tile(
                        "En marche",
                        format!("{running} conteneur{}", if running > 1 { "s" } else { "" }),
                        "services de dev",
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .items_start()
                    .child(div().flex_1().min_w(px(0.)).child(table))
                    .children(config),
            )
    }

    fn render_goals(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        match self.selected_goal().cloned() {
            Some(goal) => self.render_goal(&goal, cx).into_any_element(),
            None => self.render_goal_list(cx).into_any_element(),
        }
    }

    fn render_goal_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mine: Vec<&Goal> = self
            .goals
            .iter()
            .rev()
            .filter(|g| {
                self.project_filter
                    .as_ref()
                    .is_none_or(|p| &g.project_id == p)
            })
            .collect();
        let mut list = div().flex().flex_col().gap_2();
        if mine.is_empty() {
            list = list.child(div().text_color(rgb(MUTED)).child(
                "Aucun objectif. Décris ce que tu veux obtenir : l'orchestrateur le découpe en tâches, puis lance un worker par tâche.",
            ));
        }
        for g in mine {
            let id = g.id.clone();
            let merged = merged_tasks(g, &self.sessions);
            list = list.child(
                div()
                    .id(SharedString::from(format!("goal-{}", g.id)))
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(PANEL))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(CONTROL_BORDER)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(Action::OpenGoal(id.clone()), window, cx)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(g.text.clone()),
                    )
                    .child(pill(self.project_name(&g.project_id)))
                    .child(pill(format!("{merged} / {} mergées", g.tasks.len())))
                    .child(goal_pill(g.status)),
            );
        }
        div()
            .id("goals")
            .flex_1()
            .flex()
            .flex_col()
            .gap_4()
            .px_6()
            .py_5()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Objectifs"),
                    )
                    .child(button("goals-new", "+ Nouvel objectif", true).on_click(
                        cx.listener(|this, _, window, cx| this.open_new_goal(window, cx)),
                    )),
            )
            .child(list)
    }

    fn render_goal(&self, goal: &Goal, cx: &mut Context<Self>) -> impl IntoElement {
        let editable = matches!(goal.status, GoalStatus::Draft | GoalStatus::Failed);
        let parallel = goal
            .tasks
            .iter()
            .filter(|t| t.depends_on.is_empty())
            .count();
        let mut tasks = div().flex().flex_col().gap_2();
        for (i, t) in goal.tasks.iter().enumerate() {
            let session = t
                .session_id
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|s| &s.id == id));
            let order = if t.depends_on.is_empty() {
                if parallel > 1 {
                    "en parallèle".to_owned()
                } else {
                    "en premier".to_owned()
                }
            } else {
                let list: Vec<String> = t.depends_on.iter().map(|d| (d + 1).to_string()).collect();
                format!("après la tâche {}", list.join(", "))
            };
            let mut pills = div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .child(pill(agent_label(&self.project_agent(&goal.project_id))))
                .child(pill(order));
            if let Some(s) = session {
                pills = pills
                    .child(pill(s.branch.clone()).font_family(MONO))
                    .child(state_pill(s.state));
            }
            let open = session.map(|s| s.id.clone());
            tasks = tasks.child(
                div()
                    .id(SharedString::from(format!("task-{i}")))
                    .flex()
                    .gap_3()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(PANEL))
                    .when_some(open, |d, id| {
                        d.cursor_pointer()
                            .hover(|d| d.border_color(rgb(CONTROL_BORDER)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_session(id.clone(), cx);
                                window.focus(&this.focus, cx);
                            }))
                    })
                    .child(
                        div()
                            .w(px(22.))
                            .flex_none()
                            .font_family(MONO)
                            .text_color(rgb(ACCENT))
                            .child((i + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(rgb(MUTED))
                                    .child(t.prompt.clone()),
                            )
                            .child(pills),
                    )
                    .when(editable, |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("task-remove-{i}")))
                                .px_2()
                                .text_color(rgb(MUTED))
                                .cursor_pointer()
                                .hover(|d| d.text_color(rgb(RED)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.remove_task(i, cx);
                                }))
                                .child("×"),
                        )
                    }),
            );
        }
        let status = match goal.status {
            GoalStatus::Planning => Some((
                MUTED,
                "L'orchestrateur découpe l'objectif… (claude -p, lecture seule)".to_owned(),
            )),
            GoalStatus::Failed => Some((
                RED,
                goal.error
                    .clone()
                    .unwrap_or_else(|| "Découpage impossible.".into()),
            )),
            GoalStatus::Running => goal.error.clone().map(|e| (RED, e)),
            GoalStatus::Done => Some((
                GREEN,
                "Objectif atteint : toutes les PR sont mergées.".into(),
            )),
            GoalStatus::Draft => None,
        };
        let n = goal.tasks.len();
        let id = goal.id.clone();
        let mut footer =
            div()
                .flex()
                .gap_2()
                .mt_2()
                .child(button("goal-back", "Retour", false).on_click(
                    cx.listener(|this, _, window, cx| this.run(Action::ShowGoals, window, cx)),
                ));
        if goal.status != GoalStatus::Running {
            let id = id.clone();
            footer = footer.child(button("goal-remove", "Retirer l'objectif", false).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.send_simple(Request::RemoveGoal { id: id.clone() }, cx)
                }),
            ));
        }
        if editable {
            footer = footer.child(
                button("task-add", "+ Ajouter une tâche", false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_new_task(window, cx))),
            );
        }
        if goal.status == GoalStatus::Draft && n > 0 {
            let id = id.clone();
            footer = footer.child(
                div().ml_auto().child(
                    button(
                        "goal-launch",
                        format!("Lancer {n} worker{}", if n > 1 { "s" } else { "" }),
                        true,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_simple(Request::LaunchGoal { id: id.clone() }, cx)
                    })),
                ),
            );
        }
        let main = div()
            .id("goal")
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_3()
            .px_6()
            .py_5()
            .overflow_y_scroll()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "Objectif · {}",
                        self.project_name(&goal.project_id)
                    )),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(goal.text.clone()),
            )
            .when_some(status, |d, (color, text)| {
                d.child(div().text_color(rgb(color)).child(text))
            })
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Découpage proposé par l'orchestrateur"),
                    )
                    .child(pill(format!(
                        "{n} tâche{} · {parallel} en parallèle",
                        if n > 1 { "s" } else { "" }
                    )))
                    .when(editable, |d| {
                        let id = id.clone();
                        d.child(div().ml_auto().child(
                            button("goal-replan", "Redécouper", false).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.send_simple(Request::PlanGoal { id: id.clone() }, cx)
                                },
                            )),
                        ))
                    }),
            )
            .child(tasks)
            .child(footer);
        div()
            .flex_1()
            .flex()
            .overflow_hidden()
            .child(main)
            .child(self.render_goal_options(goal, cx))
    }

    fn render_goal_options(&self, goal: &Goal, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |label: &'static str, value: gpui::AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .py(px(6.))
                .child(div().text_color(rgb(TEXT)).child(label))
                .child(value)
        };
        let editable = matches!(goal.status, GoalStatus::Draft | GoalStatus::Failed);
        let max = match &self.conn {
            ConnState::Connected { max_sessions, .. } => *max_sessions,
            _ => 4,
        };
        let step = |id: &'static str, label: &'static str, delta: i32, cx: &mut Context<Self>| {
            let (tasks, current) = (goal.tasks.clone(), goal.max_parallel as i32);
            button(id, label, false).on_click(cx.listener(move |this, _, _, cx| {
                let next = (current + delta).clamp(1, max as i32) as usize;
                this.update_goal(tasks.clone(), next, cx);
            }))
        };
        let mut parallel = div().flex().items_center().gap_2();
        if editable {
            parallel = parallel.child(step("parallel-less", "−", -1, cx));
        }
        parallel = parallel.child(pill(format!("{} max", goal.max_parallel)).font_family(MONO));
        if editable {
            parallel = parallel.child(step("parallel-more", "+", 1, cx));
        }
        div()
            .w(px(300.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_4()
            .bg(rgb(CHROME))
            .border_l_1()
            .border_color(rgb(BORDER))
            .child(div().mb_2().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("Options d'exécution"))
            .child(row("Mode", pill("Interactif").into_any_element()))
            .child(row("Décompte", pill("Abonnement Claude").into_any_element()))
            .child(row("Découpage", pill("Crédit Agent SDK").into_any_element()))
            .child(row("Sessions en parallèle", parallel.into_any_element()))
            .child(
                div()
                    .mt_3()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child("Les demandes de permission des agents arrivent dans « Attend ton action ». Aucune n'est acceptée automatiquement. Une tâche dépendante démarre quand la PR de la précédente est mergée."),
            )
    }

    fn project_agent(&self, project_id: &str) -> String {
        self.projects
            .iter()
            .find(|p| p.id == project_id)
            .map_or_else(|| "claude".into(), |p| p.agent.clone())
    }

    fn render_session_head(&self, s: &SessionSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let mut pills = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(state_pill(s.state))
            .when(!s.branch.is_empty(), |d| {
                d.child(pill(s.branch.clone()).font_family(MONO))
            })
            .child(pill(match &s.model {
                Some(m) => format!("{} · {m}", self.agent_name(&s.agent)),
                None => self.agent_name(&s.agent),
            }))
            .child(pill(self.project_name(&s.project_id)));
        let time = elapsed(s.started_at).filter(|_| !s.state.is_terminal());
        let used = s.usage.as_ref().map(|u| format_tokens(tokens(u)));
        match (time, used) {
            (Some(t), Some(u)) => pills = pills.child(pill(format!("{t} · {u}"))),
            (Some(x), None) | (None, Some(x)) => pills = pills.child(pill(x)),
            (None, None) => {}
        }
        if let Some(pr) = &s.pr {
            pills = pills.child(pr_pill(pr));
        }
        if let Some(review) = &s.review {
            pills = pills.child(review_pill(review));
        }
        if let Some(image) = &s.sandbox {
            pills = pills.child(pill(format!("bac à sable · {image}")).text_color(rgb(BLUE)));
        }
        for svc in &s.services {
            pills = pills.child(service_pill(svc));
        }
        let id = s.id.clone();
        let mut actions = div().ml_auto().flex().gap_2();
        if s.state != SessionState::Done {
            let id = id.clone();
            actions = actions.child(button("switch-agent", "Changer d'agent", false).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.run(Action::SwitchAgent(id.clone()), window, cx)
                }),
            ));
        }
        if let Some(pr) = &s.pr {
            let url = pr.url.clone();
            actions = actions.child(
                button("open-pr-url", format!("PR #{} ↗", pr.number), false)
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
            );
        } else if !s.state.is_terminal() && s.project_id != FREE_PROJECT {
            let id = id.clone();
            actions = actions.child(
                button("open-pr", "Ouvrir la PR", true).on_click(cx.listener(
                    move |this, _, window, cx| this.run(Action::OpenPr(id.clone()), window, cx),
                )),
            );
        }
        if s.state == SessionState::ReadyToMerge {
            let id = id.clone();
            actions = actions.child(button("merge", "Merger et nettoyer", true).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.run(Action::MergePr(id.clone()), window, cx)
                }),
            ));
        }
        if !s.state.is_terminal() {
            let id = id.clone();
            actions = actions.child(
                button("stop", "Arrêter", false)
                    .text_color(rgb(RED))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(Action::Stop(id.clone()), window, cx)
                    })),
            );
        }
        if s.state.can_resume() {
            let id = id.clone();
            actions = actions.child(button("resume", "Reprendre", true).on_click(cx.listener(
                move |this, _, window, cx| this.run(Action::Resume(id.clone()), window, cx),
            )));
        }
        if s.state.is_terminal() {
            actions = actions.child(button("remove", "Retirer", false).on_click(cx.listener(
                move |this, _, window, cx| this.run(Action::Remove(id.clone()), window, cx),
            )));
        }
        div()
            .h(px(SESSION_HEAD_H))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_5()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .overflow_hidden()
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_nowrap()
                            .child(s.title.clone()),
                    )
                    .child(pills),
            )
            .child(actions)
    }

    fn render_attention(s: &SessionSummary) -> impl IntoElement {
        let waiting = s.state == SessionState::WaitingForUser;
        div()
            .h(px(ATTENTION_H))
            .flex_none()
            .flex()
            .items_center()
            .px_5()
            .gap_2()
            .border_b_1()
            .border_color(rgb(if waiting { 0x5A4417 } else { BORDER }))
            .bg(rgb(if waiting { WAITING_BG } else { PANEL }))
            .text_size(px(12.5))
            .text_color(rgb(if waiting { ACCENT_SOFT } else { MUTED }))
            .child(if waiting { "●" } else { "○" })
            .child(s.attention.clone().unwrap_or_default())
    }

    fn render_terminal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Onglets : l'agent, les terminaux ouverts dans le worktree, et « + Terminal ».
        let strip = self.selected_session().map(|s| {
            let tab = |key: String, label: String, target: Option<String>| {
                let selected = self.term_tab == target && !self.show_chat;
                div()
                    .id(SharedString::from(key))
                    .h_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_2()
                    .border_color(rgb(if selected { ACCENT } else { TERM_BG }))
                    .text_color(rgb(if selected { TEXT } else { MUTED }))
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_chat = false;
                        if this.term_tab != target
                            && let Some(id) = this.selected.clone()
                        {
                            this.term_tab = target.clone();
                            this.attach(id, cx);
                        }
                        cx.notify();
                    }))
            };
            let mut strip = div()
                .h(px(PTY_STRIP_H))
                .flex_none()
                .flex()
                .items_center()
                .px_2()
                .border_b_1()
                .border_color(rgb(TERM_RULE))
                .text_size(px(12.))
                .whitespace_nowrap()
                .overflow_hidden()
                .child(tab("tab-agent".into(), "Agent".into(), None))
                .child(
                    div()
                        .id("tab-chat")
                        .h_full()
                        .px_3()
                        .flex()
                        .items_center()
                        .border_b_2()
                        .border_color(rgb(if self.show_chat { ACCENT } else { TERM_BG }))
                        .text_color(rgb(if self.show_chat { TEXT } else { MUTED }))
                        .cursor_pointer()
                        .child("Conversation")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_chat = true;
                            this.fetch_conversation(cx);
                            cx.notify();
                        })),
                );
            for shell in &s.shells {
                let n = shell.rsplit(':').next().unwrap_or("").to_owned();
                let close = {
                    let shell = shell.clone();
                    div()
                        .id(SharedString::from(format!("close-{shell}")))
                        .text_color(rgb(MUTED))
                        .hover(|d| d.text_color(rgb(RED)))
                        .child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_shell(shell.clone(), cx);
                        }))
                };
                strip = strip.child(
                    tab(
                        format!("tab-{shell}"),
                        format!("Terminal {n}"),
                        Some(shell.clone()),
                    )
                    .child(close),
                );
            }
            if s.state != SessionState::Done {
                strip = strip.child(
                    div()
                        .id("new-shell")
                        .px_3()
                        .text_color(rgb(MUTED))
                        .cursor_pointer()
                        .hover(|d| d.text_color(rgb(TEXT)))
                        .child("+ Terminal")
                        .on_click(cx.listener(|this, _, _, cx| this.open_shell(cx))),
                );
            }
            strip.child(
                div()
                    .ml_auto()
                    .pr_2()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child(s.worktree.display().to_string()),
            )
        });
        let body = div()
            .flex_1()
            .relative()
            .px(px(TERM_PAD_X))
            .py(px(TERM_PAD_Y))
            .overflow_hidden()
            .font_family(MONO)
            .text_size(px(FONT_SIZE))
            .line_height(px(LINE_H))
            .text_color(rgb(TERM_TEXT));
        let body = match (self.terminal.as_ref(), &self.attach_error) {
            _ if self.show_chat => body.child(self.render_conversation()),
            (Some(t), _) => {
                // Repère pour la souris, et saisie de texte composé (touches mortes, IME).
                let (origin, focus, entity) =
                    (self.term_origin.clone(), self.focus.clone(), cx.entity());
                let input = canvas(
                    move |bounds, _, _| origin.set(bounds.origin),
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full();
                let body = body
                    .child(input)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_term_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_term_mouse_move))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.selecting = false),
                    );
                let mut body = body.on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                    let dy = e.delta.pixel_delta(px(LINE_H)).y;
                    let lines = (dy / px(LINE_H)).round() as i32;
                    if let Some(t) = this.terminal.as_mut()
                        && lines != 0
                    {
                        t.model.scroll(lines);
                        cx.notify();
                    }
                }));
                for line in t.model.lines() {
                    body = body.child(terminal_line(&line));
                }
                if t.ended {
                    body = body.child(div().mt_2().text_color(rgb(MUTED)).child(
                        if self.term_tab.is_some() {
                            "— le terminal est fermé —"
                        } else {
                            "— l'agent s'est terminé —"
                        },
                    ));
                }
                body
            }
            (None, Some(_)) => body.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Pas de terminal : l'agent ne tourne plus. « Reprendre » le relance dans son worktree."),
            ),
            (None, None) => body.child(div().text_color(rgb(MUTED)).child("Connexion au terminal…")),
        };
        let live = self.terminal.as_ref().is_some_and(|t| !t.ended);
        let message_bar = div()
            .h(px(MSG_BAR_H))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .border_t_1()
            .border_color(rgb(TERM_RULE))
            .child(
                div()
                    .id("message-box")
                    .flex_1()
                    .h(px(36.))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(CONTROL_BORDER))
                    .bg(rgb(PANEL))
                    .text_color(rgb(MUTED))
                    .when(live, |d| {
                        d.cursor_pointer().on_click(
                            cx.listener(|this, _, window, cx| this.open_message(window, cx)),
                        )
                    })
                    .child(if live {
                        "Envoyer un message au worker…"
                    } else {
                        "L'agent ne tourne pas."
                    }),
            )
            .child(
                button("send-message", "Envoyer", false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_message(window, cx))),
            );
        div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(TERM_BG))
            .children(strip)
            .child(body)
            .child(message_bar)
    }

    fn render_aside(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.diff.as_ref().and_then(|d| d.as_ref().ok());
        let n = files.map_or(0, Vec::len);
        let tab = |id: &'static str, label: String, side: Side, cx: &mut Context<Self>| {
            let selected = self.side == side;
            div()
                .id(id)
                .h(px(36.))
                .px_3()
                .flex()
                .items_center()
                .border_b_2()
                .border_color(rgb(if selected { ACCENT } else { CHROME }))
                .text_size(px(12.5))
                .text_color(rgb(if selected { TEXT } else { MUTED }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.side = side;
                    cx.notify();
                }))
                .child(label)
        };
        let refresh = {
            let id = self.selected.clone();
            div()
                .id("side-refresh")
                .ml_auto()
                .px_2()
                .text_color(rgb(MUTED))
                .cursor_pointer()
                .hover(|d| d.text_color(rgb(TEXT)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(id) = id.clone() {
                        this.fetch_side(id, cx);
                    }
                }))
                .child("↻")
        };
        let tabs = div()
            .flex()
            .items_center()
            .px_3()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(tab("tab-summary", "Résumé".into(), Side::Summary, cx))
            .child(tab("tab-diff", format!("Diff · {n}"), Side::Diff, cx))
            .child(tab("tab-files", "Fichiers".into(), Side::Files, cx))
            .child(tab("tab-preview", "Aperçu".into(), Side::Preview, cx))
            .child(tab("tab-journal", "Journal".into(), Side::Journal, cx))
            .child(refresh);
        let body = match self.side {
            Side::Summary => self.render_summary().into_any_element(),
            Side::Diff => self.render_diff(cx).into_any_element(),
            Side::Files => self.render_files(cx).into_any_element(),
            Side::Preview => self.render_preview(cx).into_any_element(),
            Side::Journal => self.render_journal().into_any_element(),
        };
        div()
            .w(px(ASIDE_W))
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(CHROME))
            .border_l_1()
            .border_color(rgb(BORDER))
            .child(tabs)
            .child(body)
    }

    fn render_diff(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let files = match &self.diff {
            None => {
                return div()
                    .p_4()
                    .text_color(rgb(MUTED))
                    .child("Chargement du diff…");
            }
            Some(Err(e)) => return div().p_4().text_color(rgb(RED)).child(e.clone()),
            Some(Ok(files)) if files.is_empty() => {
                return div()
                    .p_4()
                    .text_color(rgb(MUTED))
                    .child("Aucun changement par rapport à la branche de base.");
            }
            Some(Ok(files)) => files,
        };
        // Liste bornée et défilante : longue, elle débordait sur le contenu du diff.
        let mut list = div()
            .id("diff-files")
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p_2()
            .max_h(px(180.))
            .overflow_y_scroll()
            .border_b_1()
            .border_color(rgb(BORDER))
            .font_family(MONO)
            .text_size(px(12.));
        for (i, f) in files.iter().enumerate() {
            let selected = i == self.diff_file;
            list = list.child(
                div()
                    .id(SharedString::from(format!("diff-file-{i}")))
                    .flex()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py(px(4.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(rgb(SELECTED)))
                    .hover(|d| d.bg(rgb(CONTROL)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.diff_file = i;
                        cx.notify();
                    }))
                    .flex_none()
                    .child(div().min_w_0().truncate().child(f.path.clone()))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .flex_none()
                            .when(f.added > 0, |d| {
                                d.child(div().text_color(rgb(GREEN)).child(format!("+{}", f.added)))
                            })
                            .when(f.removed > 0, |d| {
                                d.child(div().text_color(rgb(RED)).child(format!("−{}", f.removed)))
                            }),
                    ),
            );
        }
        let mut lines = div()
            .id("diff-lines")
            .flex_1()
            .flex()
            .flex_col()
            .py_2()
            .overflow_y_scroll()
            .font_family(MONO)
            .text_size(px(12.))
            .line_height(px(20.));
        if let Some(file) = files.get(self.diff_file) {
            if file.binary {
                lines = lines.child(
                    div()
                        .px_4()
                        .text_color(rgb(MUTED))
                        .child("Fichier binaire."),
                );
            } else if file.hunks.is_empty() {
                lines = lines.child(
                    div()
                        .px_4()
                        .text_color(rgb(MUTED))
                        .child("Fichier trop long pour être affiché."),
                );
            }
            for (h, hunk) in file.hunks.iter().enumerate() {
                lines = lines.child(
                    div()
                        .px_4()
                        .text_color(rgb(MUTED))
                        .child(hunk.header.clone()),
                );
                for (l, line) in hunk.lines.iter().enumerate() {
                    let (bg, fg, sign) = match line.kind {
                        LineKind::Added => (Some(0x13241A), 0xB7E4C0, '+'),
                        LineKind::Removed => (Some(0x2A1517), 0xF2B8B8, '−'),
                        LineKind::Context => (None, TERM_TEXT, ' '),
                    };
                    let number = line.new.or(line.old).unwrap_or(0);
                    let target = (file.path.clone(), number, line.text.clone());
                    lines = lines.child(
                        div()
                            .id(SharedString::from(format!("line-{h}-{l}")))
                            .flex()
                            .px_2()
                            .whitespace_nowrap()
                            .text_color(rgb(fg))
                            .when_some(bg, |d, bg| d.bg(rgb(bg)))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(SELECTED)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_comment(target.clone(), window, cx)
                            }))
                            .child(div().w(px(34.)).flex_none().text_color(rgb(MUTED)).child(
                                if number > 0 {
                                    number.to_string()
                                } else {
                                    String::new()
                                },
                            ))
                            .child(format!("{sign} {}", line.text)),
                    );
                }
            }
            lines = lines.child(
                div()
                    .mx_4()
                    .mt_3()
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .font_family(MONO)
                    .child("Clique une ligne pour la commenter : le commentaire part au worker."),
            );
        }
        div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(list)
            .child(lines)
    }

    /// Résumé de la session : consigne, agent, PR, relecteur, coûts, services.
    fn render_summary(&self) -> impl IntoElement {
        let mut list = div()
            .id("summary")
            .flex_1()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .overflow_y_scroll()
            .text_size(px(12.5));
        let Some(s) = self.selected_session() else {
            return list;
        };
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(label))
                .child(div().text_color(rgb(TEXT)).child(value))
        };
        list = list.child(row(
            "Consigne",
            s.prompt.clone().unwrap_or_else(|| "aucune".into()),
        ));
        let mut agent = self.agent_name(&s.agent);
        for v in [&s.model, &s.effort].into_iter().flatten() {
            agent.push_str(&format!(" · {v}"));
        }
        list = list.child(row("Agent", agent));
        let mut state = state_label(s.state).to_owned();
        if let Some(a) = &s.attention {
            state.push_str(&format!(" — {a}"));
        }
        list = list.child(row("État", state));
        if !s.branch.is_empty() {
            list = list.child(row("Branche", format!("{} ← {}", s.branch, s.base_branch)));
        }
        if let Some(pr) = &s.pr {
            let mut text = format!("#{} · {}", pr.number, pr.url);
            if !pr.failed.is_empty() {
                text.push_str(&format!(" · en échec : {}", pr.failed.join(", ")));
            }
            list = list.child(row("PR", text));
        }
        if let Some(r) = &s.review {
            let status = match r.status {
                ReviewStatus::Running => "en cours",
                ReviewStatus::Approved => "approuvée",
                ReviewStatus::ChangesRequested => "corrections demandées",
                ReviewStatus::Failed => "en échec",
            };
            let text = if r.text.is_empty() {
                status.to_owned()
            } else {
                format!("{status}\n{}", r.text)
            };
            list = list.child(row("Relecteur", text));
        }
        if let Some(u) = &s.usage {
            list = list.child(row(
                "Tokens",
                format!(
                    "{} (entrée {}, sortie {}, cache {})",
                    format_tokens(tokens(u)),
                    format_tokens(u.input),
                    format_tokens(u.output),
                    format_tokens(u.cache_read + u.cache_write)
                ),
            ));
        }
        if let Some(t) = elapsed(s.started_at) {
            list = list.child(row("Démarrée", format!("il y a {t}")));
        }
        if !s.services.is_empty() {
            let services: Vec<String> = s
                .services
                .iter()
                .map(|v| match v.port {
                    Some(port) => format!("{} ({}) :{port}", v.name, v.image),
                    None => format!("{} ({})", v.name, v.image),
                })
                .collect();
            list = list.child(row("Services", services.join(", ")));
        }
        list
    }

    /// Conversation de l'agent (transcript) : tes messages, ses réponses, ses outils.
    fn render_conversation(&self) -> impl IntoElement {
        let mut list = div()
            .id("conversation")
            .track_scroll(&self.conversation_scroll)
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .whitespace_normal()
            .text_size(px(13.));
        match &self.conversation {
            None => list = list.child(div().text_color(rgb(MUTED)).child("Chargement…")),
            Some(Err(e)) => list = list.child(div().text_color(rgb(MUTED)).child(e.clone())),
            Some(Ok(messages)) => {
                for m in messages {
                    let (label, color) = match m.role.as_str() {
                        "user" => ("Toi", ACCENT),
                        "tool" => ("Outil", MUTED),
                        _ => ("Agent", BLUE),
                    };
                    list = list.child(
                        div()
                            .flex()
                            .flex_none()
                            .gap_3()
                            .child(
                                div()
                                    .w(px(48.))
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(rgb(color))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(rgb(if m.role == "tool" { MUTED } else { TEXT }))
                                    // Ton message reste tel que tu l'as tapé, l'outil tel quel.
                                    .child(match m.role.as_str() {
                                        "user" | "tool" => m.text.clone().into_any_element(),
                                        _ => markdown::render(&m.text).into_any_element(),
                                    }),
                            ),
                    );
                }
            }
        }
        list
    }

    /// Adresses locales vues dans les terminaux de la session : ouverture et capture.
    fn render_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("preview")
            .flex_1()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .overflow_y_scroll()
            .text_size(px(12.5));
        let previews = self
            .selected_session()
            .map(|s| s.previews.clone())
            .unwrap_or_default();
        if previews.is_empty() {
            return list.child(div().text_color(rgb(MUTED)).child(
                "Aucune adresse locale pour l'instant. Quand l'agent (ou un terminal) lance un \
                 serveur de dev, son adresse apparaît ici.",
            ));
        }
        for (i, url) in previews.into_iter().enumerate() {
            let (open, shot) = (url.clone(), url.clone());
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().font_family(MONO).child(url.clone()))
                    .child(
                        button(("open-preview", i), "Ouvrir ↗", false)
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&open))),
                    )
                    .child(button(("shot-preview", i), "Capture", false).on_click(
                        cx.listener(move |this, _, _, cx| this.capture(shot.clone(), cx)),
                    )),
            );
        }
        if let Some((url, image)) = &self.preview {
            list = list.child(div().mt_2().text_color(rgb(MUTED)).child(url.clone()));
            list = match image {
                // Hauteur fixée : avec une largeur relative, GPUI garderait celle de l'image (800 px).
                Ok(image) => list.child(
                    gpui::img(image.clone())
                        .w_full()
                        .flex_none()
                        .h(px((ASIDE_W - 24.) * 800. / 1280.))
                        .rounded(px(6.)),
                ),
                Err(e) => list.child(div().text_color(rgb(MUTED)).child(e.clone())),
            };
        }
        list
    }

    /// Fichiers du worktree, et le contenu de celui choisi (lecture seule).
    fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("files")
            .flex_1()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .font_family(MONO)
            .text_size(px(12.));
        if let Some((path, content)) = &self.file_view {
            let back = div()
                .id("files-back")
                .flex()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(rgb(BORDER))
                .cursor_pointer()
                .text_color(rgb(MUTED))
                .hover(|d| d.text_color(rgb(TEXT)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.file_view = None;
                    cx.notify();
                }))
                .child("←")
                .child(div().text_color(rgb(TEXT)).child(path.clone()));
            list = list.child(back);
            match content {
                Err(e) => list = list.child(div().p_3().text_color(rgb(RED)).child(e.clone())),
                Ok(text) => {
                    for (i, line) in text.lines().take(3000).enumerate() {
                        list = list.child(
                            div()
                                .flex()
                                .gap_2()
                                .px_3()
                                .whitespace_nowrap()
                                .child(
                                    div()
                                        .w(px(36.))
                                        .flex_none()
                                        .text_color(rgb(MUTED))
                                        .child((i + 1).to_string()),
                                )
                                .child(div().text_color(rgb(TEXT)).child(line.to_owned())),
                        );
                    }
                }
            }
            return list;
        }
        match &self.files {
            None => list.child(div().p_3().text_color(rgb(MUTED)).child("Chargement…")),
            Some(Err(e)) => list.child(div().p_3().text_color(rgb(RED)).child(e.clone())),
            Some(Ok(files)) if files.is_empty() => {
                list.child(div().p_3().text_color(rgb(MUTED)).child("Aucun fichier."))
            }
            Some(Ok(files)) => {
                for (i, f) in files.iter().enumerate() {
                    let path = f.clone();
                    list = list.child(
                        div()
                            .id(("file", i))
                            .px_3()
                            .py(px(3.))
                            .whitespace_nowrap()
                            .text_color(rgb(TEXT))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(SELECTED)))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.open_file(path.clone(), cx)),
                            )
                            .child(f.clone()),
                    );
                }
                list
            }
        }
    }

    fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        self.file_view = Some((path.clone(), Ok("Chargement…".into())));
        let request = Request::ReadFile {
            id,
            path: path.clone(),
        };
        self.send(request, cx, move |this, result, _| {
            if this.file_view.as_ref().is_some_and(|(p, _)| *p == path) {
                let content = match result {
                    Ok(Response::Text { text }) => Ok(text),
                    Ok(other) => Err(format!("réponse inattendue : {other:?}")),
                    Err(e) => Err(e),
                };
                this.file_view = Some((path, content));
            }
        });
        cx.notify();
    }

    fn render_journal(&self) -> impl IntoElement {
        let mut list = div()
            .id("journal")
            .flex_1()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .overflow_y_scroll()
            .text_size(px(12.));
        if self.journal.is_empty() {
            list = list.child(div().text_color(rgb(MUTED)).child("Rien pour l'instant."));
        }
        for e in self.journal.iter().rev() {
            let color = match e.kind.as_str() {
                "pr" => GREEN,
                "message" => ACCENT_SOFT,
                "hook" => BLUE,
                _ => MUTED,
            };
            list =
                list.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .w(px(64.))
                                .flex_none()
                                .font_family(MONO)
                                .text_size(px(11.))
                                .text_color(rgb(MUTED))
                                .child(elapsed(e.at).map_or_else(
                                    || "à l'instant".into(),
                                    |t| format!("il y a {t}"),
                                )),
                        )
                        .child(
                            div()
                                .w(px(56.))
                                .flex_none()
                                .text_color(rgb(color))
                                .child(e.kind.clone()),
                        )
                        .child(div().text_color(rgb(TEXT)).child(e.text.clone())),
                );
        }
        list
    }

    /// Daemon joint, mais d'une autre version que l'interface (souvent juste après une mise à jour).
    fn render_outdated(&self, daemon_older: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let place = match self.client.remote() {
            Some(dest) => format!(" sur {dest}"),
            None if cfg!(windows) => " dans WSL2".to_owned(),
            None => String::new(),
        };
        let (title, text) = if daemon_older {
            (
                format!("koudmend{place} doit redémarrer"),
                "Il tourne encore dans une version antérieure à celle de Koudmen. Les sessions en \
                 cours passeront « Interrompues » et se reprennent d'un clic.",
            )
        } else {
            (
                format!("koudmend{place} est plus récent que Koudmen"),
                "Mets Koudmen à jour pour t'y connecter.",
            )
        };
        let column = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .max_w(px(560.))
                    .text_color(rgb(MUTED))
                    .text_center()
                    .child(text),
            );
        if !daemon_older {
            return column;
        }
        let label = if self.upgrading {
            "Redémarrage…"
        } else {
            "Mettre à jour et redémarrer koudmend"
        };
        column
            .child(
                div().mt_2().child(
                    button("upgrade-daemon", label, true)
                        .on_click(cx.listener(|this, _, _, cx| this.upgrade_daemon(cx))),
                ),
            )
            .when_some(self.upgrade_error.clone(), |d, e| {
                d.child(div().text_color(rgb(RED)).child(e))
            })
    }

    fn render_unreachable(&self, error: &str) -> impl IntoElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Daemon koudmend injoignable"),
            )
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .text_center()
                    .child(match self.client.remote() {
                        Some(dest) => format!("ssh {dest} : {error}"),
                        None => format!("{} : {error}", self.client.addr()),
                    }),
            )
            .child(
                div()
                    .mt_2()
                    .px_3()
                    .py_2()
                    .rounded(px(6.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(CONTROL_BORDER))
                    .font_family(MONO)
                    .text_size(px(12.5))
                    .child(daemon_hint(self.client.remote())),
            )
            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(
                if self.client.remote().is_some() {
                    "Koudmen réessaie de plus en plus espacé (jamais après une clé refusée). \
                         Palette › « Machine : … » pour réessayer tout de suite ou revenir."
                } else {
                    "Koudmen réessaie chaque seconde."
                },
            ))
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (dot, label) = match &self.conn {
            ConnState::Connecting => (MUTED, "● connexion à koudmend…".to_owned()),
            ConnState::Connected { version, .. } => {
                (GREEN, format!("● koudmend {version} connecté"))
            }
            ConnState::Unreachable { error } if client::protocol_gap(error).is_some() => {
                (RED, "● koudmend : autre version".to_owned())
            }
            ConnState::Unreachable { .. } => (RED, "● koudmend injoignable".to_owned()),
        };
        let waiting = self
            .sessions
            .iter()
            .filter(|s| s.state == SessionState::WaitingForUser)
            .count();
        let total_tokens: u64 = self
            .sessions
            .iter()
            .filter_map(|s| s.usage.as_ref())
            .map(tokens)
            .sum();
        div()
            .h(px(STATUS_H))
            .flex_none()
            .flex()
            .items_center()
            .gap_5()
            .px_4()
            .bg(rgb(CHROME))
            .border_t_1()
            .border_color(rgb(BORDER))
            .font_family(MONO)
            .text_size(px(11.5))
            .text_color(rgb(MUTED))
            .child(div().text_color(rgb(dot)).child(label))
            .child(match self.client.remote() {
                Some(dest) => format!("ssh {dest}"),
                None => self.client.addr().to_owned(),
            })
            .child(format!(
                "{} projet{} · {} session{}",
                self.projects.len(),
                if self.projects.len() > 1 { "s" } else { "" },
                self.sessions.len(),
                if self.sessions.len() > 1 { "s" } else { "" }
            ))
            .when(total_tokens > 0, |d| {
                d.child(format!("{} au total", format_tokens(total_tokens)))
            })
            .when(waiting > 0, |d| {
                d.child(div().text_color(rgb(ACCENT)).child(format!(
                    "{waiting} attend{} ton action",
                    if waiting > 1 { "ent" } else { "" }
                )))
            })
            .when_some(self.notice.clone(), |d, n| {
                // « … » final : une action en cours, pas une erreur.
                let color = if n.ends_with('…') { MUTED } else { RED };
                d.child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(rgb(color))
                        .child(n),
                )
            })
            .when_some(self.update.as_ref(), |d, r| {
                d.child(
                    div()
                        .id("update")
                        .ml_auto()
                        .text_color(rgb(ACCENT))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.install_update(cx)))
                        .child(if self.updating {
                            format!("Mise à jour vers {}…", r.version)
                        } else {
                            format!("↑ Koudmen {} disponible : mettre à jour", r.version)
                        }),
                )
            })
            // La mise à jour de l'interface d'abord : elle apporte le daemon à lancer.
            .when_some(
                self.old_daemon().filter(|_| self.update.is_none()),
                |d, version| {
                    let running = self
                        .sessions
                        .iter()
                        .filter(|s| s.state == SessionState::Running)
                        .count();
                    d.child(
                        div()
                            .id("old-daemon")
                            .ml_auto()
                            .text_color(rgb(ACCENT))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.upgrade_daemon(cx)))
                            .child(if self.upgrading {
                                "Redémarrage de koudmend…".to_owned()
                            } else if running > 0 {
                                format!(
                                    "↻ koudmend {version} est ancien : redémarrer (interrompt \
                                     {running} agent{})",
                                    if running > 1 { "s" } else { "" }
                                )
                            } else {
                                format!("↻ koudmend {version} est ancien : redémarrer")
                            }),
                    )
                },
            )
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match form.kind {
            FormKind::NewSession => "Nouvelle session",
            FormKind::AddProject => "Ajouter un projet",
            FormKind::NewProject => "Nouveau projet depuis un dossier",
            FormKind::Message => "Message au worker",
            FormKind::Comment => "Commentaire de revue",
            FormKind::Goal => "Nouvel objectif",
            FormKind::Task => "Ajouter une tâche",
            FormKind::SwitchAgent => "Changer d'agent",
            FormKind::Correct => "Demander des corrections",
            FormKind::Answer => "Répondre au bureau",
            FormKind::AddHost => "Ajouter une machine",
        };
        let mut fields = div().flex().flex_col().gap_3();
        let project_label = match self.projects.get(form.choice) {
            Some(p) => Some(format!("{} · {}", p.name, p.path.display())),
            None if form.kind == FormKind::NewSession => {
                Some("Hors projet · un dossier vide, sans Git ni PR".to_owned())
            }
            None => None,
        };
        if matches!(form.kind, FormKind::NewSession | FormKind::Goal)
            && let Some(label) = project_label
        {
            let cycle =
                |id: &'static str, label: &'static str, step: i32, cx: &mut Context<Self>| {
                    button(id, label, false).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.form.as_mut() {
                            f.edit(Edit::Cycle(step));
                            cx.notify();
                        }
                    }))
                };
            fields = fields.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "Projet ({} ← → pour changer)",
                                if cfg!(target_os = "macos") {
                                    "⌘"
                                } else {
                                    "Ctrl"
                                }
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(cycle("project-prev", "◀", -1, cx))
                            .child(div().flex_1().child(label))
                            .child(cycle("project-next", "▶", 1, cx)),
                    ),
            );
        }
        if form.kind == FormKind::Comment
            && let Some((path, line, code)) = &self.comment_target
        {
            fields = fields.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(format!("{path}, ligne {line}")),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(6.))
                            .bg(rgb(TERM_BG))
                            .font_family(MONO)
                            .text_size(px(12.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(code.clone()),
                    ),
            );
        }
        for (i, field) in form.fields.iter().enumerate() {
            let focused = form.focused == i;
            let empty = field.value.is_empty();
            fields = fields.child(
                div()
                    .id(SharedString::from(format!("field-{i}")))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.form.as_mut() {
                            f.focused = i;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(field.label),
                    )
                    .child(
                        div()
                            .h(px(36.))
                            .px_3()
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .bg(rgb(PANEL))
                            .border_1()
                            .border_color(rgb(if focused { ACCENT } else { CONTROL_BORDER }))
                            .font_family(MONO)
                            .text_size(px(12.5))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(rgb(if empty { MUTED } else { TEXT }))
                            .child(match (empty, focused) {
                                (true, true) => format!("▏{}", field.placeholder),
                                (true, false) => field.placeholder.clone(),
                                (false, true) => format!("{}▏", field.value),
                                (false, false) => field.value.clone(),
                            }),
                    ),
            );
        }
        let hint = if form.busy {
            match form.kind {
                FormKind::NewSession => "Création du worktree et lancement de l'agent…",
                FormKind::AddProject => "Vérification du dépôt…",
                FormKind::NewProject => "Création du dépôt et lancement du bureau…",
                FormKind::Message | FormKind::Comment => "Envoi…",
                FormKind::Goal => "Création…",
                FormKind::Task => "Enregistrement…",
                FormKind::SwitchAgent => "Relance de l'agent dans le même worktree…",
                FormKind::Correct => "Lancement de la session bureau…",
                FormKind::Answer => "Envoi…",
                FormKind::AddHost => "Connexion…",
            }
        } else {
            "Entrée : valider · Tab : champ suivant · Échap : annuler"
        };
        div()
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0000_0099))
            .child(
                div()
                    .track_focus(&self.form_focus)
                    .on_key_down(cx.listener(Self::on_form_key))
                    .when(cfg!(windows), |d| {
                        d.child(text_input(self.form_focus.clone(), cx.entity()))
                    })
                    .w(px(560.))
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .rounded(px(8.))
                    .bg(rgb(CHROME))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(fields)
                    .when_some(form.error.clone(), |d, e| {
                        d.child(div().text_size(px(12.5)).text_color(rgb(RED)).child(e))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(hint))
                            .child(
                                div()
                                    .ml_auto()
                                    .flex()
                                    .gap_2()
                                    .child(button("form-cancel", "Annuler", false).on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.close_form(window, cx)
                                        }),
                                    ))
                                    .child(button("form-submit", "Valider", true).on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.submit_form(window, cx)
                                        }),
                                    )),
                            ),
                    ),
            )
    }

    fn render_palette(&self, p: &PaletteState, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.palette_items();
        let mut list = div().flex().flex_col().gap_px().p_1();
        if items.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .text_color(rgb(MUTED))
                    .child("Aucune action ne correspond."),
            );
        }
        for (i, item) in items.into_iter().enumerate() {
            let selected = i == p.selected;
            let action = item.action.clone();
            list =
                list.child(
                    div()
                        .id(SharedString::from(format!("palette-{i}")))
                        .h(px(34.))
                        .px_3()
                        .flex()
                        .items_center()
                        .justify_between()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(selected, |d| d.bg(rgb(SELECTED)))
                        .hover(|d| d.bg(rgb(CONTROL)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(action.clone(), window, cx)
                        }))
                        .child(div().text_color(rgb(TEXT)).child(item.label))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(item.hint),
                        ),
                );
        }
        div()
            .absolute()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(80.))
            .bg(gpui::rgba(0x0000_0066))
            .child(
                div()
                    .track_focus(&self.palette_focus)
                    .on_key_down(cx.listener(Self::on_palette_key))
                    .when(cfg!(windows), |d| {
                        d.child(text_input(self.palette_focus.clone(), cx.entity()))
                    })
                    .w(px(560.))
                    .flex()
                    .flex_col()
                    .rounded(px(8.))
                    .bg(rgb(CHROME))
                    .border_1()
                    .border_color(rgb(CONTROL_BORDER))
                    .child(
                        div()
                            .h(px(44.))
                            .px_3()
                            .flex()
                            .items_center()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .text_color(rgb(if p.query.is_empty() { MUTED } else { TEXT }))
                            .child(if p.query.is_empty() {
                                "▏Rechercher ou lancer une action…".to_owned()
                            } else {
                                format!("{}▏", p.query)
                            }),
                    )
                    .child(list),
            )
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "snapshots.rs"]
mod snapshots;

impl Focusable for Koudmen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Koudmen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit_terminal(window);
        let mut main = div().flex_1().flex().flex_col().overflow_hidden();
        main = match (&self.conn, self.view, self.selected_session().cloned()) {
            (ConnState::Unreachable { error }, _, _) => {
                main.child(match client::protocol_gap(error) {
                    Some(gap) => self.render_outdated(gap.is_lt(), cx).into_any_element(),
                    None => self.render_unreachable(error).into_any_element(),
                })
            }
            (_, View::Session, Some(s)) => {
                main = main.child(self.render_session_head(&s, cx).into_any_element());
                if Self::shows_attention(&s) {
                    main = main.child(Self::render_attention(&s).into_any_element());
                }
                let mut row = div()
                    .flex_1()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_terminal(cx));
                if self.show_aside {
                    row = row.child(self.render_aside(cx));
                }
                main.child(row.into_any_element())
            }
            (_, View::Goals, _) => main.child(self.render_goals(cx).into_any_element()),
            (_, View::Plan, _) => main.child(self.render_plan(cx).into_any_element()),
            (_, View::Containers, _) => main.child(self.render_containers().into_any_element()),
            _ => main.child(self.render_board(cx).into_any_element()),
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_size(px(UI_SIZE))
            .text_color(rgb(TEXT))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(self.render_topbar(cx))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_sidebar(cx))
                    .child(main),
            )
            .child(self.render_status(cx))
            .when_some(self.form.as_ref(), |d, form| {
                d.child(self.render_form(form, cx))
            })
            .when_some(self.palette.as_ref(), |d, p| {
                d.child(self.render_palette(p, cx))
            })
    }
}

/// Symbole de Koudmen, version pour fond sombre dessinée pour 16 px.
fn symbol() -> Arc<gpui::Image> {
    static SYMBOL: std::sync::LazyLock<Arc<gpui::Image>> = std::sync::LazyLock::new(|| {
        let svg =
            include_bytes!("../../../assets/symbole/koudmen-symbole-16-couleur-fond-sombre.svg");
        Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Svg,
            svg.to_vec(),
        ))
    });
    SYMBOL.clone()
}

/// `~` n'est pas développé par le daemon : on le fait ici (hors Windows, où le chemin est celui
/// de WSL2).
fn expand_home(raw: &str) -> PathBuf {
    match (raw.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) if !cfg!(windows) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(raw),
    }
}

/// Pastille de PR : CI et revue en un coup d'œil.
fn pr_pill(pr: &koudmen_proto::PullRequest) -> gpui::Div {
    let (label, color, border) = if pr.conflicts {
        ("Conflit".to_owned(), RED, 0x5C2B2E)
    } else {
        match pr.checks {
            Checks::Failing => ("CI en échec".to_owned(), RED, 0x5C2B2E),
            Checks::Pending => ("CI en cours".to_owned(), BLUE, 0x2A4366),
            Checks::Passing if pr.approved => ("CI verte · approuvée".to_owned(), GREEN, 0x24502E),
            Checks::Passing => ("CI verte".to_owned(), GREEN, 0x24502E),
            Checks::None => (format!("PR #{}", pr.number), PILL_TEXT, CONTROL_BORDER),
        }
    };
    pill(label).text_color(rgb(color)).border_color(rgb(border))
}

fn review_pill(review: &Review) -> gpui::Div {
    let (label, color, border) = match review.status {
        ReviewStatus::Running => ("Relecture en cours", BLUE, 0x2A4366),
        ReviewStatus::Approved => ("Relecteur : OK", GREEN, 0x24502E),
        ReviewStatus::ChangesRequested => ("Relecteur : corrections", RED, 0x5C2B2E),
        ReviewStatus::Failed => ("Relecteur en échec", MUTED, CONTROL_BORDER),
    };
    pill(label).text_color(rgb(color)).border_color(rgb(border))
}

/// Tâches de l'objectif dont la PR est mergée (session Terminée).
fn merged_tasks(goal: &Goal, sessions: &[SessionSummary]) -> usize {
    goal.tasks
        .iter()
        .filter_map(|t| t.session_id.as_ref())
        .filter(|id| {
            sessions
                .iter()
                .any(|s| &s.id == *id && s.state == SessionState::Done)
        })
        .count()
}

fn goal_pill(status: GoalStatus) -> gpui::Div {
    let (label, color) = match status {
        GoalStatus::Planning => ("Découpage…", MUTED),
        GoalStatus::Draft => ("À relire", ACCENT),
        GoalStatus::Running => ("En cours", BLUE),
        GoalStatus::Done => ("Atteint", GREEN),
        GoalStatus::Failed => ("Échec du découpage", RED),
    };
    pill(label).text_color(rgb(color))
}

fn service_state(svc: &ServiceInfo) -> (String, u32) {
    match svc.state {
        ServiceState::Starting => ("démarrage".into(), BLUE),
        ServiceState::Running => ("actif".into(), GREEN),
        ServiceState::Stopped => ("arrêté".into(), MUTED),
        ServiceState::Failed => (
            svc.error
                .clone()
                .map_or("en échec".into(), |e| format!("échec : {e}")),
            RED,
        ),
    }
}

/// Pastille d'un service dans l'en-tête de session : « box · postgres :54321 ».
fn service_pill(svc: &ServiceInfo) -> gpui::Div {
    let (_, color) = service_state(svc);
    let port = svc.port.map(|p| format!(" :{p}")).unwrap_or_default();
    pill(format!("box · {}{port}", svc.name)).text_color(rgb(color))
}

/// Saisie de texte composé dans le terminal : une touche morte (^ puis e) ou une méthode de
/// saisie passe par ici ; les autres touches passent par `on_key`.
impl EntityInputHandler for Koudmen {
    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.as_ref().map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if text.is_empty() {
            return;
        }
        // Palette, puis formulaire (au premier plan), puis terminal.
        if let Some(p) = self.palette.as_mut() {
            p.query.push_str(text);
            p.selected = 0;
        } else if let Some(form) = self.form.as_mut() {
            form.edit(Edit::Insert(text.to_owned()));
        } else if self.view == View::Session {
            self.send_input(text.as_bytes());
        } else {
            return;
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.marked = Some(text.to_owned()).filter(|t| !t.is_empty());
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.palette.is_some()
            || self.form.is_some()
            || (self.view == View::Session && self.terminal.as_ref().is_some_and(|t| !t.ended))
    }
}

/// Modificateurs GPUI → ceux du terminal.
fn mods_of(m: &gpui::Modifiers) -> Mods {
    Mods {
        ctrl: m.control,
        alt: m.alt,
        shift: m.shift,
        platform: m.platform,
    }
}

/// Zone invisible qui reçoit le texte composé (touches mortes) quand `focus` a le focus.
fn text_input(focus: FocusHandle, entity: gpui::Entity<Koudmen>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
