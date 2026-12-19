//! La fenêtre Koudmen (`docs/maquette/index.html` et `session.html`) : barre du haut, colonne
//! latérale (vues, projets, sessions actives), Kanban ou session ouverte, barre d'état,
//! palette de commandes et formulaires en surimpression.

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Context, FocusHandle, Focusable, FontWeight, KeyDownEvent, Pixels, ScrollEvent,
    SharedString, SystemNotification, Window, div, font, prelude::*, px, rgb,
};
use koudmen_proto::{Event, Project, Request, Response, SessionState, SessionSummary};

use crate::board::{self, Column};
use crate::client::{self, Client, ConnState, TerminalWriter};
use crate::form::{Edit, Field, Form, FormKind};
use crate::palette::{self, Action};
use crate::terminal::{Mods, TerminalModel, key_to_bytes, paste_bytes};
use crate::theme::*;

// Géométrie fixe : la taille du terminal s'en déduit.
const TOPBAR_H: f32 = 48.;
const SIDEBAR_W: f32 = 220.;
const SESSION_HEAD_H: f32 = 72.;
const ATTENTION_H: f32 = 34.;
const PTY_STRIP_H: f32 = 30.;
const STATUS_H: f32 = 26.;
const TERM_PAD_X: f32 = 16.;
const TERM_PAD_Y: f32 = 12.;

/// Commande à afficher quand le daemon ne répond pas.
fn daemon_hint() -> &'static str {
    if cfg!(windows) {
        "Dans WSL2 : wsl -- ~/.local/bin/koudmend"
    } else {
        "Dans un terminal : koudmend"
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
}

struct AttachedTerminal {
    id: String,
    model: TerminalModel,
    writer: TerminalWriter,
    ended: bool,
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
}

impl Koudmen {
    pub fn new(addr: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let this = Self {
            client: Arc::new(Client::new(addr)),
            conn: ConnState::Connecting,
            projects: Vec::new(),
            sessions: Vec::new(),
            view: View::Board,
            project_filter: None,
            selected: None,
            terminal: None,
            attach_error: None,
            form: None,
            palette: None,
            notice: None,
            focus,
            form_focus: cx.focus_handle(),
            palette_focus: cx.focus_handle(),
            cell_width: None,
            term_size: (100, 30),
        };
        this.start_events(cx);
        // Clic sur une notification « attend ton action » : on ouvre la session.
        let weak = cx.entity().downgrade();
        cx.on_system_notification_response(move |response, cx| {
            cx.activate(true);
            let _ = weak.update(cx, |this, cx| {
                this.open_session(response.tag.to_string(), cx)
            });
        });
        this
    }

    // ---- Connexion au daemon ----

    /// Abonnement aux événements, sur un thread : reconnexion chaque seconde si besoin.
    fn start_events(&self, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::unbounded::<Msg>();
        let client = self.client.clone();
        std::thread::spawn(move || {
            let mut tried_bundled = false;
            loop {
                match client.subscribe() {
                    Ok((state, events)) => {
                        if tx.send_blocking(Msg::Conn(state)).is_err() {
                            return;
                        }
                        for event in events {
                            let Ok(event) = event else { break };
                            if tx.send_blocking(Msg::Event(event)).is_err() {
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        // Sous macOS et Linux, le daemon livré avec l'application démarre ici.
                        if !tried_bundled {
                            tried_bundled = true;
                            client::spawn_bundled_daemon(client.addr());
                        }
                        let down = Msg::Conn(ConnState::Unreachable {
                            error: e.to_string(),
                        });
                        if tx.send_blocking(down).is_err() {
                            return;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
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
                if reconnected
                    && self.view == View::Session
                    && let Some(id) = self.selected.clone()
                {
                    self.attach(id, cx);
                }
            }
            Msg::Event(Event::Snapshot { projects, sessions }) => {
                self.projects = projects;
                self.sessions = sessions;
                if self
                    .project_filter
                    .as_ref()
                    .is_some_and(|p| !self.projects.iter().any(|x| &x.id == p))
                {
                    self.project_filter = None;
                }
            }
            Msg::Event(Event::Projects { projects }) => self.projects = projects,
            Msg::Event(Event::Session { session }) => self.on_session(session, cx),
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

    fn on_session(&mut self, session: SessionSummary, cx: &mut Context<Self>) {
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
        if session.state == SessionState::WaitingForUser
            && was != Some(SessionState::WaitingForUser)
            && !watching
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
        // Reprise de la session affichée : on rattache le terminal.
        let relaunched = was.is_some_and(|w| w.is_terminal()) && !session.state.is_terminal();
        if watching && relaunched {
            self.attach(session.id, cx);
        }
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

    fn open_session(&mut self, id: String, cx: &mut Context<Self>) {
        self.view = View::Session;
        self.notice = None;
        if self.selected.as_deref() != Some(id.as_str()) || self.terminal.is_none() {
            self.attach(id, cx);
        }
        cx.notify();
    }

    fn show_board(&mut self, cx: &mut Context<Self>) {
        self.view = View::Board;
        cx.notify();
    }

    fn attach(&mut self, id: String, cx: &mut Context<Self>) {
        let (cols, rows) = self.term_size;
        self.selected = Some(id.clone());
        self.terminal = None;
        self.attach_error = None;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let attach_id = id.clone();
            let stream = cx
                .background_executor()
                .spawn(async move { client.attach(&attach_id) })
                .await;
            let mut stream = match stream {
                Ok(stream) => stream,
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.selected.as_deref() == Some(id.as_str()) {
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
                if this.selected.as_deref() != Some(id.as_str()) {
                    return false;
                }
                this.terminal = Some(AttachedTerminal {
                    id: id.clone(),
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
                    let Some(t) = this.terminal.as_mut().filter(|t| t.id == id) else {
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
                if let Some(t) = this.terminal.as_mut().filter(|t| t.id == id) {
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
            ],
            choice,
            self.projects.len(),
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

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn submit_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_mut().filter(|f| !f.busy) else {
            return;
        };
        if let Some(label) = form.missing() {
            form.error = Some(format!("« {label} » est obligatoire."));
            cx.notify();
            return;
        }
        form.busy = true;
        let request = match form.kind {
            FormKind::AddProject => {
                let raw = form.value(0);
                // `~` n'est pas développé par le daemon : on le fait ici (hors Windows/WSL2).
                let path = match (raw.strip_prefix("~/"), std::env::var_os("HOME")) {
                    (Some(rest), Some(home)) if !cfg!(windows) => PathBuf::from(home).join(rest),
                    _ => PathBuf::from(raw),
                };
                Request::AddProject { path }
            }
            FormKind::NewSession => {
                let (cols, rows) = self.term_size;
                let optional = |s: &str| Some(s.to_owned()).filter(|s| !s.is_empty());
                Request::CreateSession {
                    project_id: self.projects[form.choice.min(self.projects.len() - 1)]
                        .id
                        .clone(),
                    title: form.value(0).to_owned(),
                    prompt: optional(form.value(1)),
                    base_branch: optional(form.value(2)),
                    cols,
                    rows,
                }
            }
        };
        self.send(request, cx, |this, result, cx| match result {
            Ok(Response::ProjectAdded { project }) => {
                this.form = None;
                this.project_filter = Some(project.id);
                this.view = View::Board;
            }
            Ok(Response::SessionCreated { session }) => {
                this.form = None;
                this.open_session(session.id, cx);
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
        let cmd = if cfg!(target_os = "macos") {
            m.platform
        } else {
            m.control
        };
        let edit = match ks.key.as_str() {
            "escape" => return self.close_form(window, cx),
            "enter" => return self.submit_form(cx),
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
        palette::filter(&palette::items(&self.projects, &self.sessions), query)
    }

    fn on_palette_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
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

    fn send_input(&mut self, bytes: &[u8]) {
        if let Some(t) = self.terminal.as_mut().filter(|t| !t.ended) {
            t.model.scroll_to_bottom();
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
        if palette {
            self.open_palette("", window, cx);
        } else if new_session {
            self.open_new_session(window, cx);
        } else if self.view != View::Session {
            return;
        } else if paste {
            let text = cx.read_from_clipboard().and_then(|item| item.text());
            if let (Some(text), Some(t)) = (text, self.terminal.as_ref()) {
                let bytes = paste_bytes(&text, t.model.mode());
                self.send_input(&bytes);
            }
        } else {
            let app_cursor = self.terminal.as_ref().is_some_and(|t| {
                t.model
                    .mode()
                    .contains(alacritty_terminal::term::TermMode::APP_CURSOR)
            });
            let mods = Mods {
                ctrl: m.control,
                alt: m.alt,
                shift: m.shift,
                platform: m.platform,
            };
            let Some(bytes) = key_to_bytes(&ks.key, ks.key_char.as_deref(), mods, app_cursor)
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
        let width = viewport.width - px(SIDEBAR_W + 1. + 2. * TERM_PAD_X);
        let height = viewport.height
            - px(TOPBAR_H + SESSION_HEAD_H + attention + PTY_STRIP_H + STATUS_H + 2. * TERM_PAD_Y);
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
                    .child(div().text_color(rgb(ACCENT)).child("◆"))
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
                    .child(pill("Abonnement · interactif"))
                    .child(pill(format!("{} / {max} sessions", self.live_count())))
                    .child(button("new-session", "+ Nouvelle session", true).on_click(
                        cx.listener(|this, _, window, cx| this.open_new_session(window, cx)),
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
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(label.into()),
            )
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
        for p in &self.projects {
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
                    p.name.clone(),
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
        let live: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| !s.state.is_terminal())
            .filter(|s| {
                self.project_filter
                    .as_ref()
                    .is_none_or(|p| &s.project_id == p)
            })
            .collect();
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
                        s.id.clone(),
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
        let when = if s.state.is_terminal() {
            None
        } else {
            elapsed(s.started_at)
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
        if waiting {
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
                    .child(s.branch.clone()),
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
            .when(waiting || s.state.is_terminal(), |d| d.child(actions))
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
        let mut grid = div().flex().gap_3().min_w(px(6. * 220. + 5. * 12.));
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
                .min_w(px(220.))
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
        div()
            .id("board")
            .flex_1()
            .flex()
            .flex_col()
            .gap_4()
            .px_6()
            .py_5()
            .overflow_scroll()
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child("Projet"))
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
                    ))),
            )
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

    fn render_session_head(&self, s: &SessionSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let mut pills = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(state_pill(s.state))
            .child(pill(s.branch.clone()).font_family(MONO))
            .child(pill(agent_label(&s.agent)))
            .child(pill(self.project_name(&s.project_id)));
        if !s.state.is_terminal()
            && let Some(e) = elapsed(s.started_at)
        {
            pills = pills.child(pill(e));
        }
        let id = s.id.clone();
        let mut actions = div().ml_auto().flex().gap_2();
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
        let strip = self.selected_session().map(|s| {
            div()
                .h(px(PTY_STRIP_H))
                .flex_none()
                .flex()
                .items_center()
                .px_4()
                .border_b_1()
                .border_color(rgb(TERM_RULE))
                .font_family(MONO)
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .whitespace_nowrap()
                .overflow_hidden()
                .child(format!("PTY · {}", s.worktree.display()))
        });
        let body = div()
            .flex_1()
            .px(px(TERM_PAD_X))
            .py(px(TERM_PAD_Y))
            .overflow_hidden()
            .font_family(MONO)
            .text_size(px(FONT_SIZE))
            .line_height(px(LINE_H))
            .text_color(rgb(TERM_TEXT));
        let body = match (self.terminal.as_ref(), &self.attach_error) {
            (Some(t), _) => {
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
                    body = body.child(
                        div()
                            .mt_2()
                            .text_color(rgb(MUTED))
                            .child("— l'agent s'est terminé —"),
                    );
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
        div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(TERM_BG))
            .children(strip)
            .child(body)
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
                    .child(format!("{} : {error}", self.client.addr())),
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
                    .child(daemon_hint()),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child("Koudmen réessaie chaque seconde."),
            )
    }

    fn render_status(&self) -> impl IntoElement {
        let (dot, label) = match &self.conn {
            ConnState::Connecting => (MUTED, "● connexion à koudmend…".to_owned()),
            ConnState::Connected { version, .. } => {
                (GREEN, format!("● koudmend {version} connecté"))
            }
            ConnState::Unreachable { .. } => (RED, "● koudmend injoignable".to_owned()),
        };
        let waiting = self
            .sessions
            .iter()
            .filter(|s| s.state == SessionState::WaitingForUser)
            .count();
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
            .child(self.client.addr().to_owned())
            .child(format!(
                "{} projet{} · {} session{}",
                self.projects.len(),
                if self.projects.len() > 1 { "s" } else { "" },
                self.sessions.len(),
                if self.sessions.len() > 1 { "s" } else { "" }
            ))
            .when(waiting > 0, |d| {
                d.child(div().text_color(rgb(ACCENT)).child(format!(
                    "{waiting} attend{} ton action",
                    if waiting > 1 { "ent" } else { "" }
                )))
            })
            .when_some(self.notice.clone(), |d, n| {
                d.child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(rgb(RED))
                        .child(n),
                )
            })
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match form.kind {
            FormKind::NewSession => "Nouvelle session",
            FormKind::AddProject => "Ajouter un projet",
        };
        let mut fields = div().flex().flex_col().gap_3();
        if form.kind == FormKind::NewSession
            && let Some(p) = self.projects.get(form.choice)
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
                            .child(div().flex_1().child(format!(
                                "{} · {}",
                                p.name,
                                p.path.display()
                            )))
                            .child(cycle("project-next", "▶", 1, cx)),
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
                                        cx.listener(|this, _, _, cx| this.submit_form(cx)),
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
                main.child(self.render_unreachable(&error.clone()).into_any_element())
            }
            (_, View::Session, Some(s)) => {
                main = main.child(self.render_session_head(&s, cx).into_any_element());
                if Self::shows_attention(&s) {
                    main = main.child(Self::render_attention(&s).into_any_element());
                }
                main.child(self.render_terminal(cx).into_any_element())
            }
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
            .child(self.render_status())
            .when_some(self.form.as_ref(), |d, form| {
                d.child(self.render_form(form, cx))
            })
            .when_some(self.palette.as_ref(), |d, p| {
                d.child(self.render_palette(p, cx))
            })
    }
}
