//! La fenêtre Koudmen : barre de titre, liste des sessions, terminal.

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    App, Context, FocusHandle, Focusable, FontWeight, HighlightStyle, Hsla, KeyDownEvent, Pixels,
    Rgba, ScrollEvent, SharedString, StyledText, Window, div, font, prelude::*, px, rgb,
};
use koudmen_proto::{Request, Response, SessionState, SessionSummary};

use crate::client::{self, ConnState, TerminalWriter};
use crate::terminal::{Mods, TerminalModel, key_to_bytes, paste_bytes};

const BG: u32 = 0x0E1013;
const PANEL: u32 = 0x15181D;
const BORDER: u32 = 0x262A31;
const TEXT: u32 = 0xE6E8EB;
const MUTED: u32 = 0x9BA3AE;
const ACCENT: u32 = 0xF5A524;
const BLUE: u32 = 0x5B9DFF;
const RED: u32 = 0xF26D6D;
const GREEN: u32 = 0x3FB950;

const SIDEBAR_W: f32 = 240.;
const HEADER_H: f32 = 36.;
const TERM_PAD: f32 = 8.;
const FONT_SIZE: f32 = 13.;
const LINE_H: f32 = 17.;

#[cfg(target_os = "macos")]
const MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
const MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const MONO: &str = "DejaVu Sans Mono";

fn state_color(state: SessionState) -> u32 {
    use SessionState::*;
    match state {
        Running | PrOpen => BLUE,
        WaitingForUser => ACCENT,
        NeedsFix | Failed => RED,
        ReadyToMerge | Done => GREEN,
        Created | Preparing | Stopped => MUTED,
    }
}

fn state_label(state: SessionState) -> &'static str {
    use SessionState::*;
    match state {
        Created => "créée",
        Preparing => "préparation",
        Running => "en cours",
        WaitingForUser => "attend ton action",
        PrOpen => "PR ouverte",
        NeedsFix => "à corriger",
        ReadyToMerge => "prête à merger",
        Done => "terminée",
        Stopped => "arrêtée",
        Failed => "échec",
    }
}

fn to_hsla(c: alacritty_terminal::vte::ansi::Rgb) -> Hsla {
    Rgba {
        r: c.r as f32 / 255.,
        g: c.g as f32 / 255.,
        b: c.b as f32 / 255.,
        a: 1.,
    }
    .into()
}

/// Commande à afficher quand le daemon ne répond pas.
fn daemon_hint() -> &'static str {
    if cfg!(windows) {
        "Dans WSL2 : wsl -- ~/.local/bin/koudmend"
    } else {
        "Dans un terminal : koudmend"
    }
}

struct AttachedTerminal {
    id: String,
    model: TerminalModel,
    writer: TerminalWriter,
    ended: bool,
}

#[derive(Default)]
struct NewSessionForm {
    fields: [String; 3],
    focused: usize,
    error: Option<String>,
    busy: bool,
}

const FORM_LABELS: [&str; 3] = ["Dossier du repo", "Branche de base", "Titre"];

pub struct Koudmen {
    addr: String,
    conn: ConnState,
    sessions: Vec<SessionSummary>,
    selected: Option<String>,
    terminal: Option<AttachedTerminal>,
    form: Option<NewSessionForm>,
    last_repo: String,
    focus: FocusHandle,
    form_focus: FocusHandle,
    cell_width: Option<Pixels>,
    tried_bundled_daemon: bool,
}

impl Koudmen {
    pub fn new(addr: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let this = Self {
            addr,
            conn: ConnState::Connecting,
            sessions: Vec::new(),
            selected: None,
            terminal: None,
            form: None,
            last_repo: String::new(),
            focus,
            form_focus: cx.focus_handle(),
            cell_width: None,
            tried_bundled_daemon: false,
        };
        this.start_polling(cx);
        this
    }

    /// Interroge le daemon chaque seconde.
    // ponytail: sondage ; un flux d'événements poussé par le daemon le remplacera à l'étape 1.
    fn start_polling(&self, cx: &mut Context<Self>) {
        let addr = self.addr.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let a = addr.clone();
                let (conn, sessions) = cx
                    .background_executor()
                    .spawn(async move { client::poll(&a) })
                    .await;
                let alive = this
                    .update(cx, |this, cx| this.on_poll(conn, sessions, cx))
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    fn on_poll(&mut self, conn: ConnState, sessions: Vec<SessionSummary>, cx: &mut Context<Self>) {
        let reconnected = !matches!(self.conn, ConnState::Connected { .. })
            && matches!(conn, ConnState::Connected { .. });
        if matches!(conn, ConnState::Unreachable { .. }) && !self.tried_bundled_daemon {
            self.tried_bundled_daemon = true;
            let addr = self.addr.clone();
            cx.background_executor()
                .spawn(async move { client::spawn_bundled_daemon(&addr) })
                .detach();
        }
        self.conn = conn;
        self.sessions = sessions;
        let selected_exists = self
            .selected
            .as_ref()
            .is_some_and(|id| self.sessions.iter().any(|s| &s.id == id));
        if !selected_exists {
            self.selected = None;
            self.terminal = None;
        }
        // Au (re)démarrage de l'interface, on retrouve la session active.
        if self.selected.is_none()
            && let Some(id) = self
                .sessions
                .iter()
                .find(|s| !s.state.is_terminal())
                .or(self.sessions.last())
                .map(|s| s.id.clone())
        {
            self.select(id, cx);
        } else if reconnected && let Some(id) = self.selected.clone() {
            self.select(id, cx);
        }
        cx.notify();
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        let (cols, rows) = self
            .terminal
            .as_ref()
            .map_or((100, 30), |t| (t.model.cols(), t.model.rows()));
        self.selected = Some(id.clone());
        self.terminal = None;
        let addr = self.addr.clone();
        cx.spawn(async move |this, cx| {
            let attach_id = id.clone();
            let stream = cx
                .background_executor()
                .spawn(async move { client::attach(&addr, &attach_id) })
                .await;
            let mut stream = match stream {
                Ok(stream) => stream,
                Err(err) => {
                    tracing_err(&format!("attachement à {id} : {err}"));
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
                if this.selected.as_deref() == Some(id.as_str()) {
                    this.terminal = Some(AttachedTerminal {
                        id: id.clone(),
                        model: TerminalModel::new(cols, rows),
                        writer: stream.writer,
                        ended: false,
                    });
                    cx.notify();
                    true
                } else {
                    false
                }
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
                    if let Some(t) = this.terminal.as_mut().filter(|t| t.id == id) {
                        t.model.feed(&bytes);
                        let replies = t.model.take_replies();
                        if !replies.is_empty() {
                            let _ = t.writer.input(&replies);
                        }
                        cx.notify();
                        true
                    } else {
                        false
                    }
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

    fn send_input(&mut self, bytes: &[u8]) {
        if let Some(t) = self.terminal.as_mut().filter(|t| !t.ended) {
            t.model.scroll_to_bottom();
            if let Err(err) = t.writer.input(bytes) {
                tracing_err(&format!("saisie : {err}"));
            }
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        if let (Some(text), Some(t)) = (text, self.terminal.as_ref()) {
            let bytes = paste_bytes(&text, t.model.mode());
            self.send_input(&bytes);
        }
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = Some(NewSessionForm {
            fields: [self.last_repo.clone(), "main".into(), String::new()],
            focused: if self.last_repo.is_empty() { 0 } else { 2 },
            ..Default::default()
        });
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
        let [repo, base, title] = form.fields.clone().map(|f| f.trim().to_owned());
        if repo.is_empty() || base.is_empty() || title.is_empty() {
            form.error = Some("Les trois champs sont obligatoires.".into());
            cx.notify();
            return;
        }
        form.busy = true;
        form.error = None;
        self.last_repo = repo.clone();
        let (cols, rows) = self
            .terminal
            .as_ref()
            .map_or((100, 30), |t| (t.model.cols(), t.model.rows()));
        let addr = self.addr.clone();
        let request = Request::CreateSession {
            repo_path: PathBuf::from(repo),
            base_branch: base,
            title,
            cols,
            rows,
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client::request(&addr, &request) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Response::SessionCreated { session }) => {
                        this.form = None;
                        this.sessions.push(session.clone());
                        this.select(session.id, cx);
                    }
                    Ok(other) => {
                        if let Some(f) = this.form.as_mut() {
                            f.busy = false;
                            f.error = Some(format!("réponse inattendue : {other:?}"));
                        }
                    }
                    Err(err) => {
                        if let Some(f) = this.form.as_mut() {
                            f.busy = false;
                            f.error = Some(err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_selected(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let addr = self.addr.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(err) = client::request(&addr, &Request::StopSession { id }) {
                    tracing_err(&format!("arrêt : {err}"));
                }
            })
            .detach();
    }

    fn on_terminal_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let m = &ks.modifiers;
        let new_session = if cfg!(target_os = "macos") {
            m.platform && ks.key == "n"
        } else {
            m.control && m.shift && ks.key == "n"
        };
        if new_session {
            self.open_form(window, cx);
            cx.stop_propagation();
            return;
        }
        let paste = if cfg!(target_os = "macos") {
            m.platform && ks.key == "v"
        } else {
            m.control && m.shift && ks.key == "v"
        };
        if paste {
            self.paste(cx);
            cx.stop_propagation();
            return;
        }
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
        if let Some(bytes) = key_to_bytes(&ks.key, ks.key_char.as_deref(), mods, app_cursor) {
            self.send_input(&bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_form_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let m = &ks.modifiers;
        match ks.key.as_str() {
            "escape" => return self.close_form(window, cx),
            "enter" => return self.submit_form(cx),
            _ => {}
        }
        let paste_key = if cfg!(target_os = "macos") {
            m.platform
        } else {
            m.control
        };
        let pasted = (paste_key && ks.key == "v")
            .then(|| cx.read_from_clipboard().and_then(|i| i.text()))
            .flatten();
        let Some(form) = self.form.as_mut() else {
            return;
        };
        match ks.key.as_str() {
            "tab" if m.shift => form.focused = (form.focused + 2) % 3,
            "tab" | "down" => form.focused = (form.focused + 1) % 3,
            "up" => form.focused = (form.focused + 2) % 3,
            "backspace" => {
                form.fields[form.focused].pop();
            }
            _ if pasted.is_some() => {
                if let Some(text) = pasted {
                    form.fields[form.focused].push_str(text.trim());
                }
            }
            _ if m.control || m.platform => return,
            _ => match (&ks.key_char, ks.key.as_str()) {
                (Some(c), _) => form.fields[form.focused].push_str(c),
                (None, "space") => form.fields[form.focused].push(' '),
                _ => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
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
        let viewport = window.viewport_size();
        let width = viewport.width - px(SIDEBAR_W + 2. * TERM_PAD + 1.);
        let height = viewport.height - px(2. * HEADER_H + 2. * TERM_PAD);
        let cols = (width / cell_w).floor().max(2.) as u16;
        let rows = (height / px(LINE_H)).floor().max(1.) as u16;
        if let Some(t) = self.terminal.as_mut()
            && t.model.resize(cols, rows)
            && !t.ended
        {
            let _ = t.writer.resize(cols, rows);
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_px().p_1();
        for s in &self.sessions {
            let selected = self.selected.as_deref() == Some(s.id.as_str());
            let id = s.id.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("session-{}", s.id)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(rgb(BORDER)))
                    .hover(|d| d.bg(rgb(BORDER)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select(id.clone(), cx);
                        window.focus(&this.focus, cx);
                    }))
                    .child(div().size_2().rounded_full().bg(rgb(state_color(s.state))))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(div().text_sm().text_color(rgb(TEXT)).child(s.title.clone()))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "{} · {}",
                                s.branch,
                                state_label(s.state)
                            ))),
                    ),
            );
        }
        div()
            .w(px(SIDEBAR_W))
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .h(px(HEADER_H))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("SESSIONS"))
                    .child(
                        div()
                            .id("new-session")
                            .px_2()
                            .rounded_md()
                            .text_sm()
                            .text_color(rgb(ACCENT))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(BORDER)))
                            .on_click(cx.listener(|this, _, window, cx| this.open_form(window, cx)))
                            .child("+ Nouvelle"),
                    ),
            )
            .child(list)
    }

    fn render_terminal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let body = div()
            .flex_1()
            .p(px(TERM_PAD))
            .overflow_hidden()
            .font_family(MONO)
            .text_size(px(FONT_SIZE))
            .line_height(px(LINE_H))
            .text_color(rgb(TEXT));
        let Some(t) = self.terminal.as_ref() else {
            let msg = if self.sessions.is_empty() {
                "Aucune session. Crée-en une avec « + Nouvelle »."
            } else {
                "Connexion au terminal…"
            };
            return body.child(div().text_color(rgb(MUTED)).child(msg));
        };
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
            let mut text = String::new();
            let mut highlights = Vec::new();
            for run in &line {
                let start = text.len();
                text.push_str(&run.text);
                highlights.push((
                    start..text.len(),
                    HighlightStyle {
                        color: Some(to_hsla(run.fg)),
                        background_color: Some(to_hsla(run.bg)),
                        font_weight: run.bold.then_some(FontWeight::BOLD),
                        font_style: run.italic.then_some(gpui::FontStyle::Italic),
                        underline: run.underline.then(|| gpui::UnderlineStyle {
                            thickness: px(1.),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ));
            }
            body = body.child(
                div()
                    .h(px(LINE_H))
                    .whitespace_nowrap()
                    .child(StyledText::new(text).with_highlights(highlights)),
            );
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
                    .text_color(rgb(RED))
                    .child("Daemon koudmend injoignable"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(format!("{} : {error}", self.addr)),
            )
            .child(
                div()
                    .mt_2()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .font_family(MONO)
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .child(daemon_hint()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Koudmen réessaie chaque seconde."),
            )
    }

    fn render_form(&self, form: &NewSessionForm, cx: &mut Context<Self>) -> impl IntoElement {
        let mut fields = div().flex().flex_col().gap_3();
        for (i, label) in FORM_LABELS.iter().enumerate() {
            let focused = form.focused == i;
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
                    .child(div().text_xs().text_color(rgb(MUTED)).child(*label))
                    .child(
                        div()
                            .h(px(28.))
                            .px_2()
                            .flex()
                            .items_center()
                            .rounded_md()
                            .bg(rgb(BG))
                            .border_1()
                            .border_color(rgb(if focused { ACCENT } else { BORDER }))
                            .font_family(MONO)
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(format!(
                                "{}{}",
                                form.fields[i],
                                if focused { "▏" } else { "" }
                            )),
                    ),
            );
        }
        div()
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000099))
            .child(
                div()
                    .track_focus(&self.form_focus)
                    .on_key_down(cx.listener(Self::on_form_key))
                    .w(px(460.))
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .rounded_lg()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(div().text_color(rgb(TEXT)).child("Nouvelle session"))
                    .child(fields)
                    .when_some(form.error.clone(), |d, e| {
                        d.child(div().text_sm().text_color(rgb(RED)).child(e))
                    })
                    .child(div().text_xs().text_color(rgb(MUTED)).child(if form.busy {
                        "Création du worktree et lancement de l'agent…"
                    } else {
                        "Entrée : créer · Tab : champ suivant · Échap : annuler"
                    })),
            )
    }
}

fn tracing_err(msg: &str) {
    eprintln!("koudmen : {msg}");
}

impl Focusable for Koudmen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Koudmen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit_terminal(window);
        let selected = self
            .selected
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|s| &s.id == id));
        let project = selected
            .and_then(|s| {
                // <repo>/../.koudmen-worktrees/<slug> : le nom du projet est celui du repo.
                s.worktree
                    .parent()?
                    .parent()?
                    .file_name()?
                    .to_str()
                    .map(str::to_owned)
            })
            .map(|p| format!(" · {p}"))
            .unwrap_or_default();
        let status = match &self.conn {
            ConnState::Connecting => ("connexion…".to_owned(), MUTED),
            ConnState::Connected { version } => (format!("koudmend {version}"), GREEN),
            ConnState::Unreachable { .. } => ("daemon injoignable".to_owned(), RED),
        };
        let header = div()
            .h(px(HEADER_H))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_color(rgb(ACCENT)).child("Koudmen"))
                    .child(div().text_sm().text_color(rgb(MUTED)).child(project)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size_2().rounded_full().bg(rgb(status.1)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(status.0)),
            );
        let session_bar = selected.map(|s| {
            let running = !s.state.is_terminal();
            div()
                .h(px(HEADER_H))
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .px_3()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(div().text_sm().text_color(rgb(MUTED)).child(format!(
                    "{} — {}",
                    s.title,
                    s.worktree.display()
                )))
                .when(running, |d| {
                    d.child(
                        div()
                            .id("stop")
                            .px_2()
                            .rounded_md()
                            .text_sm()
                            .text_color(rgb(RED))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(BORDER)))
                            .on_click(cx.listener(|this, _, _, cx| this.stop_selected(cx)))
                            .child("Arrêter"),
                    )
                })
        });
        let main = div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_terminal_key))
            .children(session_bar);
        let main = match &self.conn {
            ConnState::Unreachable { error } => {
                main.child(self.render_unreachable(&error.clone()).into_any_element())
            }
            _ => main.child(self.render_terminal(cx).into_any_element()),
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(header)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_sidebar(cx))
                    .child(main),
            )
            .when_some(self.form.as_ref(), |d, form| {
                d.child(self.render_form(form, cx))
            })
    }
}
