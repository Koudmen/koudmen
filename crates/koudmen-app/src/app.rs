//! La fenêtre Koudmen, alignée sur la maquette `docs/maquette/session.html` :
//! barre du haut, colonne des sessions, en-tête de session, terminal, barre d'état.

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

// Palette de la maquette (docs/maquette/README.md).
const BG: u32 = 0x0E1013;
const CHROME: u32 = 0x111317;
const PANEL: u32 = 0x15181D;
const BORDER: u32 = 0x262A31;
const CONTROL: u32 = 0x1B1F25;
const CONTROL_BORDER: u32 = 0x2E333B;
const SELECTED: u32 = 0x1F242B;
const TERM_BG: u32 = 0x0A0C0E;
const TERM_RULE: u32 = 0x1C2026;
const TEXT: u32 = 0xE6E8EB;
const MUTED: u32 = 0x9BA3AE;
const PILL_TEXT: u32 = 0xA9B1BC;
const ACCENT: u32 = 0xF5A524;
const ON_ACCENT: u32 = 0x16130C;
const BLUE: u32 = 0x5B9DFF;
const RED: u32 = 0xF26D6D;
const GREEN: u32 = 0x3FB950;

// Géométrie fixe : la taille du terminal s'en déduit.
const TOPBAR_H: f32 = 48.;
const SIDEBAR_W: f32 = 220.;
const SESSION_HEAD_H: f32 = 72.;
const PTY_STRIP_H: f32 = 30.;
const STATUS_H: f32 = 26.;
const TERM_PAD_X: f32 = 16.;
const TERM_PAD_Y: f32 = 12.;
const UI_SIZE: f32 = 13.;
const FONT_SIZE: f32 = 12.5;
// ponytail: interligne serré (la maquette montre 1,7) pour que les cadres des TUI restent jointifs.
const LINE_H: f32 = 18.;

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

/// Bordure des pastilles d'état : la couleur de l'état, assombrie.
fn state_border(state: SessionState) -> u32 {
    match state_color(state) {
        BLUE => 0x2A4366,
        ACCENT => 0x5A4417,
        RED => 0x5C2B2E,
        GREEN => 0x24502E,
        _ => CONTROL_BORDER,
    }
}

fn state_label(state: SessionState) -> &'static str {
    use SessionState::*;
    match state {
        Created => "Créée",
        Preparing => "Préparation",
        Running => "En cours",
        WaitingForUser => "Attend ton action",
        PrOpen => "PR ouverte",
        NeedsFix => "À corriger",
        ReadyToMerge => "Prêt à merger",
        Done => "Terminée",
        Stopped => "Arrêtée",
        Failed => "Erreur",
    }
}

fn agent_label(agent: &str) -> String {
    match agent {
        "claude" => "Claude Code".into(),
        "" => "agent".into(),
        other => other.into(),
    }
}

/// Durée écoulée depuis `started_at`, en minutes ou heures.
fn elapsed(started_at: u64) -> Option<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let min = now.checked_sub(started_at).filter(|_| started_at > 0)? / 60;
    Some(if min < 60 {
        format!("{min} min")
    } else {
        format!("{} h {:02}", min / 60, min % 60)
    })
}

/// Pastille arrondie, comme `.pill` dans la maquette.
fn pill(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .flex_none()
        .h(px(18.))
        .px_2()
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(rgb(CONTROL_BORDER))
        .text_size(px(11.))
        .text_color(rgb(PILL_TEXT))
        .whitespace_nowrap()
        .child(text.into())
}

/// Bouton, comme `.btn` dans la maquette ; `.btn.pri` (ambre) si `primary`.
fn button(id: &'static str, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    let (bg, border, fg, hover) = if primary {
        (ACCENT, ACCENT, ON_ACCENT, 0xFFB84A)
    } else {
        (CONTROL, CONTROL_BORDER, TEXT, SELECTED)
    };
    div()
        .id(id)
        .flex_none()
        .h(px(32.))
        .px_3()
        .flex()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(bg))
        .text_size(px(UI_SIZE))
        .text_color(rgb(fg))
        .when(primary, |d| d.font_weight(FontWeight::SEMIBOLD))
        .cursor_pointer()
        .hover(move |d| d.bg(rgb(hover)))
        .child(label)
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
        let width = viewport.width - px(SIDEBAR_W + 1. + 2. * TERM_PAD_X);
        let height = viewport.height
            - px(TOPBAR_H + SESSION_HEAD_H + PTY_STRIP_H + STATUS_H + 2. * TERM_PAD_Y);
        let cols = (width / cell_w).floor().max(2.) as u16;
        let rows = (height / px(LINE_H)).floor().max(1.) as u16;
        if let Some(t) = self.terminal.as_mut()
            && t.model.resize(cols, rows)
            && !t.ended
        {
            let _ = t.writer.resize(cols, rows);
        }
    }

    fn selected_session(&self) -> Option<&SessionSummary> {
        let id = self.selected.as_ref()?;
        self.sessions.iter().find(|s| &s.id == id)
    }

    fn render_topbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // <repo>/../.koudmen-worktrees/<slug> : le projet porte le nom du dossier parent.
        let project = self.selected_session().and_then(|s| {
            let repo_parent = s.worktree.parent()?.parent()?;
            Some(repo_parent.file_name()?.to_string_lossy().into_owned())
        });
        let live = self
            .sessions
            .iter()
            .filter(|s| !s.state.is_terminal())
            .count();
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
            .when_some(project, |d, p| {
                d.child(
                    div()
                        .h(px(32.))
                        .px_3()
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(CONTROL_BORDER))
                        .bg(rgb(CONTROL))
                        .child(p),
                )
            })
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(pill("Abonnement · interactif"))
                    .child(pill(format!(
                        "{live} session{} active{}",
                        if live > 1 { "s" } else { "" },
                        if live > 1 { "s" } else { "" }
                    )))
                    .child(
                        button("new-session", "+ Nouvelle session", true).on_click(
                            cx.listener(|this, _, window, cx| this.open_form(window, cx)),
                        ),
                    ),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let section = |label: &'static str| {
            div()
                .mt_4()
                .mb(px(6.))
                .mx(px(10.))
                .text_size(px(11.))
                .text_color(rgb(MUTED))
                .child(label)
        };
        let item = |s: &SessionSummary, cx: &mut Context<Self>| {
            let selected = self.selected.as_deref() == Some(s.id.as_str());
            let id = s.id.clone();
            div()
                .id(SharedString::from(format!("session-{}", s.id)))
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select(id.clone(), cx);
                    window.focus(&this.focus, cx);
                }))
                .child(
                    div()
                        .flex_none()
                        .size_2()
                        .rounded_full()
                        .bg(rgb(state_color(s.state))),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(s.id.clone()),
                )
        };
        let (live, ended): (Vec<_>, Vec<_>) =
            self.sessions.iter().partition(|s| !s.state.is_terminal());
        let mut nav = div()
            .w(px(SIDEBAR_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p_3()
            .bg(rgb(CHROME))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(6.))
                    .bg(rgb(SELECTED))
                    .child("▤")
                    .child("Sessions"),
            )
            .child(section("SESSIONS ACTIVES"));
        if live.is_empty() {
            nav = nav.child(
                div()
                    .px(px(10.))
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child("Aucune"),
            );
        }
        for s in live {
            nav = nav.child(item(s, cx));
        }
        if !ended.is_empty() {
            nav = nav.child(section("TERMINÉES"));
            for s in ended {
                nav = nav.child(item(s, cx));
            }
        }
        nav
    }

    fn render_session_head(&self, s: &SessionSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let color = state_color(s.state);
        let mut pills = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                pill(format!("● {}", state_label(s.state)))
                    .text_color(rgb(color))
                    .border_color(rgb(state_border(s.state))),
            )
            .child(pill(s.branch.clone()).font_family(MONO))
            .child(pill(agent_label(&s.agent)));
        if !s.state.is_terminal()
            && let Some(e) = elapsed(s.started_at)
        {
            pills = pills.child(pill(e));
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
            .when(!s.state.is_terminal(), |d| {
                d.child(
                    div().ml_auto().child(
                        button("stop", "Arrêter", false)
                            .text_color(rgb(RED))
                            .on_click(cx.listener(|this, _, _, cx| this.stop_selected(cx))),
                    ),
                )
            })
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
            .text_color(rgb(0xC9CFD6));
        let body = match self.terminal.as_ref() {
            None => {
                let msg = if self.sessions.is_empty() {
                    "Aucune session. Crée-en une avec « + Nouvelle session » (Cmd+N ou Ctrl+Maj+N)."
                } else {
                    "Connexion au terminal…"
                };
                body.child(div().text_color(rgb(MUTED)).child(msg))
            }
            Some(t) => {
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
                    body = body.child(render_line(&line));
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
                    .child(format!("{} : {error}", self.addr)),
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
            ConnState::Connected { version } => (GREEN, format!("● koudmend {version} connecté")),
            ConnState::Unreachable { .. } => (RED, "● koudmend injoignable".to_owned()),
        };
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
            .child(self.addr.clone())
            .child(format!(
                "{} session{}",
                self.sessions.len(),
                if self.sessions.len() > 1 { "s" } else { "" }
            ))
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
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(*label),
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
                            .child(format!(
                                "{}{}",
                                form.fields[i],
                                if focused { "▏" } else { "" }
                            )),
                    ),
            );
        }
        let hint = if form.busy {
            "Création du worktree et lancement de l'agent…"
        } else {
            "Entrée : créer · Tab : champ suivant · Échap : annuler"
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
                    .w(px(480.))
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
                            .child("Nouvelle session"),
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
                                    .child(button("form-create", "Créer", true).on_click(
                                        cx.listener(|this, _, _, cx| this.submit_form(cx)),
                                    )),
                            ),
                    ),
            )
    }
}

/// Une ligne du terminal : un `StyledText`, les couleurs des cellules en surlignage.
fn render_line(line: &[crate::terminal::Run]) -> impl IntoElement {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for run in line {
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
    div()
        .h(px(LINE_H))
        .whitespace_nowrap()
        .child(StyledText::new(text).with_highlights(highlights))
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
        let mut main = div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_terminal_key));
        match &self.conn {
            ConnState::Unreachable { error } => {
                main = main.child(self.render_unreachable(error).into_any_element());
            }
            _ => {
                if let Some(s) = self.selected_session() {
                    main = main.child(self.render_session_head(s, cx).into_any_element());
                }
                main = main.child(self.render_terminal(cx).into_any_element());
            }
        }
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_size(px(UI_SIZE))
            .text_color(rgb(TEXT))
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
    }
}
