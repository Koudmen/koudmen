//! Palette, tailles et composants de base, d'après `docs/maquette/`.

use gpui::{
    Div, ElementId, FontWeight, HighlightStyle, Hsla, Rgba, SharedString, Stateful, StyledText,
    div, prelude::*, px, rgb,
};
use koudmen_proto::SessionState;

use crate::terminal::Run;

pub const BG: u32 = 0x0E1013;
pub const CHROME: u32 = 0x111317;
pub const PANEL: u32 = 0x15181D;
pub const BORDER: u32 = 0x262A31;
pub const CONTROL: u32 = 0x1B1F25;
pub const CONTROL_BORDER: u32 = 0x2E333B;
pub const SELECTED: u32 = 0x1F242B;
pub const TERM_BG: u32 = 0x0A0C0E;
pub const TERM_RULE: u32 = 0x1C2026;
pub const TERM_TEXT: u32 = 0xC9CFD6;
pub const TEXT: u32 = 0xE6E8EB;
pub const MUTED: u32 = 0x9BA3AE;
pub const PILL_TEXT: u32 = 0xA9B1BC;
pub const ACCENT: u32 = 0xF5A524;
pub const ACCENT_SOFT: u32 = 0xFFC35C;
pub const WAITING_BG: u32 = 0x1E1A11;
pub const ON_ACCENT: u32 = 0x16130C;
pub const BLUE: u32 = 0x5B9DFF;
pub const RED: u32 = 0xF26D6D;
pub const GREEN: u32 = 0x3FB950;

pub const UI_SIZE: f32 = 13.;
pub const FONT_SIZE: f32 = 12.5;
// ponytail: interligne serré (la maquette montre 1,7) pour que les cadres des TUI restent jointifs.
pub const LINE_H: f32 = 18.;

#[cfg(target_os = "macos")]
pub const MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
pub const MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const MONO: &str = "DejaVu Sans Mono";

pub fn state_color(state: SessionState) -> u32 {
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
pub fn state_border(state: SessionState) -> u32 {
    match state_color(state) {
        BLUE => 0x2A4366,
        ACCENT => 0x5A4417,
        RED => 0x5C2B2E,
        GREEN => 0x24502E,
        _ => CONTROL_BORDER,
    }
}

pub fn state_label(state: SessionState) -> &'static str {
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

pub fn agent_label(agent: &str) -> String {
    match agent {
        "claude" => "Claude Code".into(),
        "" => "agent".into(),
        other => other.into(),
    }
}

/// Durée depuis `since` (secondes Unix), en minutes ou heures.
pub fn elapsed(since: u64) -> Option<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let min = now.checked_sub(since).filter(|_| since > 0)? / 60;
    Some(if min < 60 {
        format!("{min} min")
    } else {
        format!("{} h {:02}", min / 60, min % 60)
    })
}

/// Tokens affichés : entrée, sortie et écriture de cache (les lectures de cache, nombreuses et
/// peu coûteuses, gonfleraient le chiffre sans refléter le travail).
pub fn tokens(u: &koudmen_proto::Usage) -> u64 {
    u.input + u.output + u.cache_write
}

/// « 820 tokens », « 41 k tokens », « 1,2 M tokens ».
pub fn format_tokens(n: u64) -> String {
    if n < 1_000 {
        format!("{n} tokens")
    } else if n < 1_000_000 {
        format!("{} k tokens", (n + 500) / 1_000)
    } else {
        let tenths = (n + 50_000) / 100_000;
        format!("{},{} M tokens", tenths / 10, tenths % 10)
    }
}

pub fn to_hsla(c: alacritty_terminal::vte::ansi::Rgb) -> Hsla {
    Rgba {
        r: c.r as f32 / 255.,
        g: c.g as f32 / 255.,
        b: c.b as f32 / 255.,
        a: 1.,
    }
    .into()
}

/// Pastille arrondie, comme `.pill` dans la maquette.
pub fn pill(text: impl Into<SharedString>) -> Div {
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

/// Pastille d'état, à la couleur de l'état.
pub fn state_pill(state: SessionState) -> Div {
    pill(format!("● {}", state_label(state)))
        .text_color(rgb(state_color(state)))
        .border_color(rgb(state_border(state)))
}

/// Bouton, comme `.btn` dans la maquette ; `.btn.pri` (ambre) si `primary`.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
) -> Stateful<Div> {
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
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(bg))
        .text_size(px(UI_SIZE))
        .text_color(rgb(fg))
        .when(primary, |d| d.font_weight(FontWeight::SEMIBOLD))
        .cursor_pointer()
        .hover(move |d| d.bg(rgb(hover)))
        .child(label.into())
}

/// Petit titre de section en capitales, dans la colonne latérale.
pub fn section(label: &'static str) -> Div {
    div()
        .mt_4()
        .mb(px(6.))
        .mx(px(10.))
        .text_size(px(11.))
        .text_color(rgb(MUTED))
        .child(label)
}

/// Une ligne du terminal : un `StyledText`, les couleurs des cellules en surlignage.
pub fn terminal_line(line: &[Run]) -> Div {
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

#[cfg(test)]
mod tests {
    #[test]
    fn token_counts_read_well() {
        assert_eq!(super::format_tokens(820), "820 tokens");
        assert_eq!(super::format_tokens(41_000), "41 k tokens");
        assert_eq!(super::format_tokens(1_234_567), "1,2 M tokens");
    }
}
