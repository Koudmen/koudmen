//! Modèle du terminal, indépendant du rendu : émulation par `alacritty_terminal`,
//! découpage de l'écran en segments de style, traduction des touches en octets.

use std::sync::{Arc, Mutex};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};

/// Texte et fond du terminal, d'après la maquette (`docs/maquette/session.html`).
pub const FOREGROUND: Rgb = Rgb {
    r: 0xC9,
    g: 0xCF,
    b: 0xD6,
};
pub const BACKGROUND: Rgb = Rgb {
    r: 0x0A,
    g: 0x0C,
    b: 0x0E,
};

/// Fond d'une sélection à la souris.
pub const SELECTION: Rgb = Rgb {
    r: 0x26,
    g: 0x4F,
    b: 0x78,
};

/// Les 16 couleurs ANSI, accordées au thème.
const ANSI: [Rgb; 16] = [
    Rgb {
        r: 0x1C,
        g: 0x1F,
        b: 0x24,
    },
    Rgb {
        r: 0xF2,
        g: 0x6D,
        b: 0x6D,
    },
    Rgb {
        r: 0x3F,
        g: 0xB9,
        b: 0x50,
    },
    Rgb {
        r: 0xF5,
        g: 0xA5,
        b: 0x24,
    },
    Rgb {
        r: 0x5B,
        g: 0x9D,
        b: 0xFF,
    },
    Rgb {
        r: 0xC6,
        g: 0x78,
        b: 0xDD,
    },
    Rgb {
        r: 0x56,
        g: 0xB6,
        b: 0xC2,
    },
    Rgb {
        r: 0xC8,
        g: 0xCC,
        b: 0xD2,
    },
    Rgb {
        r: 0x5C,
        g: 0x63,
        b: 0x70,
    },
    Rgb {
        r: 0xFF,
        g: 0x8A,
        b: 0x8A,
    },
    Rgb {
        r: 0x5F,
        g: 0xD8,
        b: 0x6F,
    },
    Rgb {
        r: 0xFF,
        g: 0xC1,
        b: 0x5A,
    },
    Rgb {
        r: 0x82,
        g: 0xB6,
        b: 0xFF,
    },
    Rgb {
        r: 0xDA,
        g: 0x9B,
        b: 0xEC,
    },
    Rgb {
        r: 0x7F,
        g: 0xD3,
        b: 0xDD,
    },
    Rgb {
        r: 0xFF,
        g: 0xFF,
        b: 0xFF,
    },
];

/// Couleur xterm-256 par défaut.
fn indexed(i: u8) -> Rgb {
    match i {
        0..=15 => ANSI[i as usize],
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Rgb {
                r: level(i / 36),
                g: level((i / 6) % 6),
                b: level(i % 6),
            }
        }
        232..=255 => {
            let v = 8 + (i - 232) * 10;
            Rgb { r: v, g: v, b: v }
        }
    }
}

fn dim(c: Rgb) -> Rgb {
    let f = |v: u8| (v as u16 * 2 / 3) as u8;
    Rgb {
        r: f(c.r),
        g: f(c.g),
        b: f(c.b),
    }
}

fn resolve(color: Color, colors: &Colors) -> Rgb {
    match color {
        Color::Spec(rgb) => rgb,
        Color::Indexed(i) => colors[i as usize].unwrap_or_else(|| indexed(i)),
        Color::Named(n) => colors[n].unwrap_or_else(|| match n {
            NamedColor::Background => BACKGROUND,
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor => {
                FOREGROUND
            }
            NamedColor::DimForeground => dim(FOREGROUND),
            n if (n as usize) < 16 => ANSI[n as usize],
            // Dim* : la couleur de base (DimBlack suit Cursor dans l'énumération), assombrie.
            n => dim(ANSI[(n as usize).saturating_sub(NamedColor::DimBlack as usize) % 8]),
        }),
    }
}

/// Un segment de texte d'un même style sur une ligne.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

impl Run {
    fn same_style(&self, other: &Run) -> bool {
        (self.fg, self.bg, self.bold, self.italic, self.underline)
            == (
                other.fg,
                other.bg,
                other.bold,
                other.italic,
                other.underline,
            )
    }
}

/// Recueille les réponses que le terminal doit renvoyer à l'agent (requêtes DSR, DA…).
#[derive(Clone, Default)]
struct Replies(Arc<Mutex<Vec<u8>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(text) = event
            && let Ok(mut out) = self.0.lock()
        {
            out.extend_from_slice(text.as_bytes());
        }
    }
}

#[derive(Clone, Copy)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct TerminalModel {
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
    size: Size,
}

impl TerminalModel {
    pub fn new(cols: u16, rows: u16) -> Self {
        let size = Size {
            cols: cols.max(2) as usize,
            rows: rows.max(1) as usize,
        };
        let replies = Replies::default();
        let config = Config {
            scrolling_history: 10_000,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &size, replies.clone()),
            parser: Processor::new(),
            replies,
            size,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    /// Octets que le terminal veut renvoyer à l'agent.
    pub fn take_replies(&mut self) -> Vec<u8> {
        self.replies
            .0
            .lock()
            .map(|mut r| std::mem::take(&mut *r))
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn rows(&self) -> u16 {
        self.size.rows as u16
    }

    /// Redimensionne ; renvoie `true` si la taille a changé.
    pub fn resize(&mut self, cols: u16, rows: u16) -> bool {
        let size = Size {
            cols: cols.max(2) as usize,
            rows: rows.max(1) as usize,
        };
        if (size.cols, size.rows) == (self.size.cols, self.size.rows) {
            return false;
        }
        self.size = size;
        self.term.resize(size);
        true
    }

    /// Défile dans l'historique : positif vers le haut.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// Case de la grille sous une cellule de l'écran visible (`col`, `row` depuis le haut).
    fn grid_point(&self, col: usize, row: usize) -> Point {
        let offset = self.term.grid().display_offset() as i32;
        Point::new(
            Line(row.min(self.size.rows.saturating_sub(1)) as i32 - offset),
            Column(col.min(self.size.cols.saturating_sub(1))),
        )
    }

    /// Début d'une sélection à la souris.
    pub fn select_start(&mut self, col: usize, row: usize) {
        let point = self.grid_point(col, row);
        self.term.selection = Some(Selection::new(SelectionType::Simple, point, Side::Left));
    }

    /// Prolonge la sélection jusqu'à cette cellule (incluse).
    pub fn select_to(&mut self, col: usize, row: usize) {
        let point = self.grid_point(col, row);
        if let Some(sel) = self.term.selection.as_mut() {
            sel.update(point, Side::Right);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    /// Texte sélectionné, s'il y en a.
    pub fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|t| !t.is_empty())
    }

    /// L'écran visible, ligne par ligne, avec le curseur incrusté (couleurs inversées).
    pub fn lines(&self) -> Vec<Vec<Run>> {
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let cursor = (content.cursor.shape != CursorShape::Hidden).then_some(content.cursor.point);
        let selection = content.selection;
        let mut lines: Vec<Vec<Run>> = vec![Vec::new(); self.size.rows];
        for item in content.display_iter {
            let cell = &item.cell;
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let row = item.point.line.0 + offset;
            let Some(line) = usize::try_from(row).ok().and_then(|r| lines.get_mut(r)) else {
                continue;
            };
            let mut fg = resolve(cell.fg, content.colors);
            let mut bg = resolve(cell.bg, content.colors);
            if cell.flags.contains(Flags::DIM) {
                fg = dim(fg);
            }
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cursor == Some(item.point) {
                std::mem::swap(&mut fg, &mut bg);
                if fg == bg {
                    (fg, bg) = (BACKGROUND, FOREGROUND);
                }
            }
            if selection.is_some_and(|s| s.contains(item.point)) {
                (fg, bg) = (FOREGROUND, SELECTION);
            }
            let c = if cell.flags.contains(Flags::HIDDEN) {
                ' '
            } else {
                cell.c
            };
            let run = Run {
                text: c.to_string(),
                fg,
                bg,
                bold: cell.flags.contains(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
            };
            match line.last_mut() {
                Some(last) if last.same_style(&run) => last.text.push(c),
                _ => line.push(run),
            }
            if let Some(zw) = cell.zerowidth()
                && let Some(last) = line.last_mut()
            {
                last.text.extend(zw);
            }
        }
        lines
    }

    /// Texte brut de l'écran visible (lignes sans les espaces de fin).
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.lines()
            .iter()
            .map(|l| {
                l.iter()
                    .map(|r| r.text.as_str())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Modificateurs utiles à la traduction des touches.
#[derive(Debug, Default, Clone, Copy)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Cmd sous macOS, touche Windows ailleurs : jamais envoyée au terminal.
    pub platform: bool,
}

/// Touche qui tape du texte, à laisser à la plateforme plutôt qu'aux écouteurs de touches. Sous
/// Windows, une touche traitée par un écouteur ne passe pas par `TranslateMessage` : une touche
/// morte (^, ¨) ou une combinaison AltGr ne s'y compose jamais. Laissée passer, elle revient en
/// caractère composé (`WM_CHAR`) au gestionnaire de saisie.
pub fn is_typed_text(key_char: Option<&str>, m: Mods, prefer_character_input: bool) -> bool {
    prefer_character_input || (key_char.is_some() && !m.ctrl && !m.alt && !m.platform)
}

/// Traduit une touche GPUI (`key`, `key_char`) en octets pour le PTY.
pub fn key_to_bytes(
    key: &str,
    key_char: Option<&str>,
    m: Mods,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    if m.platform {
        return None;
    }
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    let arrow = |c: char| {
        if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let named = match key {
        "enter" if m.shift || m.alt => Some(b"\x1b\r".to_vec()),
        "enter" => Some(b"\r".to_vec()),
        "backspace" if m.alt => Some(b"\x1b\x7f".to_vec()),
        "backspace" if m.ctrl => Some(b"\x08".to_vec()),
        "backspace" => Some(b"\x7f".to_vec()),
        "tab" if m.shift => Some(csi("Z")),
        "tab" => Some(b"\t".to_vec()),
        "escape" => Some(b"\x1b".to_vec()),
        "up" => Some(arrow('A')),
        "down" => Some(arrow('B')),
        "right" => Some(arrow('C')),
        "left" => Some(arrow('D')),
        "home" => Some(arrow('H')),
        "end" => Some(arrow('F')),
        "pageup" => Some(csi("5~")),
        "pagedown" => Some(csi("6~")),
        "delete" => Some(csi("3~")),
        "insert" => Some(csi("2~")),
        "space" if m.ctrl => Some(vec![0]),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    // Ctrl+lettre (sans AltGr, qui arrive sous Windows comme Ctrl+Alt) → caractère de contrôle.
    if m.ctrl && !m.alt {
        let mut chars = key.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            let byte = match c.to_ascii_lowercase() {
                c @ 'a'..='z' => c as u8 - b'a' + 1,
                '@' | '2' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' | '7' => 0x1f,
                _ => return None,
            };
            return Some(vec![byte]);
        }
    }
    let text = key_char.or(if key == "space" { Some(" ") } else { None });
    // Alt seul, sans caractère propre (macOS Option garde ses caractères : ~, |, [ …) → Meta.
    if m.alt && text.is_none_or(|t| t == key) && key.chars().count() == 1 {
        let mut out = vec![0x1b];
        out.extend_from_slice(key.as_bytes());
        return Some(out);
    }
    text.map(|t| t.as_bytes().to_vec())
}

/// Texte collé, encadré si l'application a demandé le mode « bracketed paste ».
pub fn paste_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
    } else {
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_is_left_to_the_platform() {
        let none = Mods::default();
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        // Lettre, majuscule, espace : du texte.
        assert!(is_typed_text(Some("e"), none, false));
        assert!(is_typed_text(Some("E"), shift, false));
        assert!(is_typed_text(Some(" "), none, false));
        // Touche morte ou AltGr (Ctrl+Alt sous Windows) : GPUI demande la saisie de caractères.
        assert!(is_typed_text(Some("^"), none, true));
        let altgr = Mods {
            ctrl: true,
            alt: true,
            ..Mods::default()
        };
        assert!(is_typed_text(Some("@"), altgr, true));
        // Raccourcis et touches sans caractère : pour les écouteurs.
        assert!(!is_typed_text(Some("c"), ctrl, false));
        assert!(!is_typed_text(None, none, false));
    }

    #[test]
    fn plain_text_and_newlines() {
        let mut t = TerminalModel::new(20, 3);
        t.feed(b"bonjour\r\nmonde");
        assert_eq!(t.text(), "bonjour\nmonde\n");
    }

    #[test]
    fn colors_split_runs() {
        let mut t = TerminalModel::new(20, 1);
        t.feed(b"a\x1b[31mb\x1b[0mc\x1b[38;2;1;2;3md");
        let line = &t.lines()[0];
        assert_eq!(line[0].text, "a");
        assert_eq!(line[1].text, "b");
        assert_eq!(line[1].fg, ANSI[1]);
        assert_eq!(line[2].text, "c");
        assert_eq!(line[3].fg, Rgb { r: 1, g: 2, b: 3 });
    }

    #[test]
    fn cursor_is_drawn_inverted() {
        let mut t = TerminalModel::new(5, 1);
        t.feed(b"ab");
        let line = &t.lines()[0];
        let cursor = line.iter().find(|r| r.bg == FOREGROUND).expect("curseur");
        assert!(cursor.text.starts_with(' '));
        t.feed(b"\x1b[?25l");
        assert!(t.lines()[0].iter().all(|r| r.bg != FOREGROUND));
    }

    #[test]
    fn scrollback_and_resize() {
        let mut t = TerminalModel::new(10, 2);
        t.feed(b"1\r\n2\r\n3\r\n4");
        assert_eq!(t.text(), "3\n4");
        t.scroll(2);
        assert_eq!(t.text(), "1\n2");
        t.scroll_to_bottom();
        assert!(t.resize(10, 4));
        assert!(!t.resize(10, 4));
        assert_eq!(t.rows(), 4);
        assert!(t.text().contains('4'));
    }

    #[test]
    fn device_status_report_is_answered() {
        let mut t = TerminalModel::new(10, 2);
        t.feed(b"ab\x1b[6n");
        assert_eq!(t.take_replies(), b"\x1b[1;3R");
        assert!(t.take_replies().is_empty());
    }

    #[test]
    fn keys() {
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..none };
        let alt = Mods { alt: true, ..none };
        assert_eq!(
            key_to_bytes("enter", None, none, false),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            key_to_bytes("backspace", None, none, false),
            Some(vec![0x7f])
        );
        assert_eq!(
            key_to_bytes("up", None, none, false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            key_to_bytes("up", None, none, true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(key_to_bytes("c", Some("c"), ctrl, false), Some(vec![3]));
        assert_eq!(
            key_to_bytes("é", Some("é"), none, false),
            Some("é".as_bytes().to_vec())
        );
        assert_eq!(
            key_to_bytes("space", None, none, false),
            Some(b" ".to_vec())
        );
        // Option+n sous macOS produit ~ : on garde le caractère.
        assert_eq!(
            key_to_bytes("n", Some("~"), alt, false),
            Some(b"~".to_vec())
        );
        // Alt+b sans caractère propre : Meta.
        assert_eq!(
            key_to_bytes("b", Some("b"), alt, false),
            Some(b"\x1bb".to_vec())
        );
        // AltGr sous Windows (Ctrl+Alt) : le caractère produit.
        let altgr = Mods {
            ctrl: true,
            alt: true,
            ..none
        };
        assert_eq!(
            key_to_bytes("0", Some("@"), altgr, false),
            Some(b"@".to_vec())
        );
        let cmd = Mods {
            platform: true,
            ..none
        };
        assert_eq!(key_to_bytes("v", Some("v"), cmd, false), None);
        assert_eq!(key_to_bytes("shift", None, none, false), None);
    }

    #[test]
    fn mouse_selection_is_copied() {
        let mut t = TerminalModel::new(20, 3);
        t.feed(b"bonjour le monde\r\nseconde ligne");
        assert_eq!(t.selected_text(), None);
        t.select_start(8, 0);
        t.select_to(15, 0);
        assert_eq!(t.selected_text().as_deref(), Some("le monde"));
        t.select_to(6, 1);
        assert_eq!(t.selected_text().as_deref(), Some("le monde\nseconde"));
        let line: Vec<_> = t.lines().remove(0);
        assert!(
            line.iter()
                .any(|r| r.bg == SELECTION && r.text.contains("le monde"))
        );
        t.clear_selection();
        assert_eq!(t.selected_text(), None);
    }

    #[test]
    fn paste_is_bracketed_on_request() {
        assert_eq!(paste_bytes("a\nb", TermMode::empty()), b"a\rb");
        assert_eq!(
            paste_bytes("x", TermMode::BRACKETED_PASTE),
            b"\x1b[200~x\x1b[201~"
        );
    }

    #[test]
    fn palette() {
        assert_eq!(indexed(16), Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(
            indexed(231),
            Rgb {
                r: 255,
                g: 255,
                b: 255
            }
        );
        assert_eq!(indexed(232), Rgb { r: 8, g: 8, b: 8 });
    }
}
