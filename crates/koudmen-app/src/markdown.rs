//! Markdown des agents (questions du pilote, conversation), mis en page avec les éléments de GPUI.

use std::ops::Range;

use gpui::{Div, FontWeight, HighlightStyle, StyledText, div, prelude::*, px, rgb};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::theme::{ACCENT_SOFT, CONTROL, MONO, MUTED};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Block {
    /// Profondeur dans les listes : 0 hors liste.
    depth: usize,
    /// Puce ou numéro, sur le premier bloc d'un élément de liste.
    marker: Option<String>,
    /// Bloc de code : chasse fixe, sauts de ligne gardés.
    code: bool,
    text: String,
    spans: Vec<(Range<usize>, Style)>,
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    current: Block,
    style: Style,
    /// Listes ouvertes ; le prochain numéro d'une liste numérotée.
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    /// Lien ouvert : son adresse, et où son texte commence dans le bloc.
    link: Option<(String, usize)>,
}

impl Builder {
    fn push(&mut self, text: &str, style: Style) {
        let start = self.current.text.len();
        self.current.text.push_str(text);
        if style != Style::default() && !text.is_empty() {
            let end = self.current.text.len();
            self.current.spans.push((start..end, style));
        }
    }

    /// Termine le bloc en cours, s'il contient quelque chose.
    fn flush(&mut self) {
        let mut block = std::mem::take(&mut self.current);
        if block.text.trim().is_empty() {
            return;
        }
        block.depth = self.lists.len();
        block.marker = self.marker.take();
        self.blocks.push(block);
    }
}

fn parse(source: &str) -> Vec<Block> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut b = Builder::default();
    for event in Parser::new_ext(source, options) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Strong => b.style.bold = true,
                Tag::Emphasis => b.style.italic = true,
                Tag::Strikethrough => b.style.strike = true,
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    b.link = Some((dest_url.into_string(), b.current.text.len()));
                }
                Tag::TableCell => {
                    if !b.current.text.is_empty() {
                        b.push(" · ", Style::default());
                    }
                }
                Tag::List(first) => {
                    b.flush();
                    b.lists.push(first);
                }
                Tag::Item => {
                    b.flush();
                    b.marker = Some(match b.lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}.", *n - 1)
                        }
                        _ => "•".to_owned(),
                    });
                }
                Tag::Heading { .. } | Tag::TableHead => {
                    b.flush();
                    b.style.bold = true;
                }
                Tag::CodeBlock(_) => {
                    b.flush();
                    b.current.code = true;
                }
                _ => b.flush(),
            },
            Event::End(tag) => match tag {
                TagEnd::Strong => b.style.bold = false,
                TagEnd::Emphasis => b.style.italic = false,
                TagEnd::Strikethrough => b.style.strike = false,
                // Le texte n'est pas cliquable : l'adresse reste lisible.
                TagEnd::Link | TagEnd::Image => {
                    if let Some((url, start)) = b.link.take()
                        && b.current.text.get(start..) != Some(url.as_str())
                    {
                        b.push(&format!(" ({url})"), Style::default());
                    }
                }
                TagEnd::TableCell => {}
                TagEnd::List(_) => {
                    b.flush();
                    b.lists.pop();
                }
                TagEnd::Item => {
                    b.flush();
                    b.marker = None;
                }
                TagEnd::Heading(_) | TagEnd::TableHead => {
                    b.flush();
                    b.style.bold = false;
                }
                TagEnd::CodeBlock => {
                    let end = b.current.text.trim_end().len();
                    b.current.text.truncate(end);
                    b.flush();
                    b.current.code = false;
                }
                _ => b.flush(),
            },
            Event::Code(t) => {
                let style = Style {
                    code: true,
                    ..b.style
                };
                b.push(&t, style);
            }
            // `<fiche>` dans une phrase est du texte, pas une balise à cacher.
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => {
                let style = b.style;
                b.push(&t, style);
            }
            Event::SoftBreak => b.push(" ", Style::default()),
            Event::HardBreak => b.push("\n", Style::default()),
            Event::TaskListMarker(done) => b.push(if done { "☑ " } else { "☐ " }, Style::default()),
            _ => {}
        }
    }
    b.flush();
    b.blocks
}

/// Le texte mis en page : paragraphes, listes, gras, italique, code.
pub fn render(source: &str) -> Div {
    let mut list = div().flex().flex_col().gap(px(6.));
    for block in parse(source) {
        let highlights: Vec<_> = block
            .spans
            .into_iter()
            .map(|(range, s)| {
                let style = HighlightStyle {
                    color: s.code.then(|| rgb(ACCENT_SOFT).into()),
                    font_weight: s.bold.then_some(FontWeight::BOLD),
                    font_style: s.italic.then_some(gpui::FontStyle::Italic),
                    strikethrough: s.strike.then(|| gpui::StrikethroughStyle {
                        thickness: px(1.),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                (range, style)
            })
            .collect();
        let text = div()
            .flex_1()
            .min_w_0()
            .when(block.code, |d| {
                d.px_3()
                    .py_2()
                    .rounded(px(6.))
                    .bg(rgb(CONTROL))
                    .font_family(MONO)
                    .text_size(px(12.))
            })
            .child(StyledText::new(block.text).with_highlights(highlights));
        let mut row = div().flex();
        if block.depth > 0 {
            row = row.pl(px(18. * (block.depth - 1) as f32)).child(
                div()
                    .w(px(18.))
                    .flex_none()
                    .text_color(rgb(MUTED))
                    .child(block.marker.unwrap_or_default()),
            );
        }
        list = list.child(row.child(text));
    }
    list
}

/// Le même texte sans balises, pour une notification du système.
pub fn plain(source: &str) -> String {
    let lines: Vec<String> = parse(source)
        .into_iter()
        .map(|b| match b.marker {
            Some(m) => format!("{m} {}", b.text),
            None => b.text,
        })
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_loses_its_marks() {
        let q = "Deux points.\n\n**1. Qui accepte ?** La spec exige l'accord du service et\n\
                 celui de la société.\n\n- **A (recommandé)** : oui, `snake_case` **et** <nom>.\n\
                 - **B** : non.\n  1. un\n  2. deux\n\nRéponds « 1A ».";
        assert_eq!(
            plain(q),
            "Deux points.\n1. Qui accepte ? La spec exige l'accord du service et celui de la \
             société.\n• A (recommandé) : oui, snake_case et <nom>.\n• B : non.\n1. un\n2. deux\n\
             Réponds « 1A »."
        );
        let blocks = parse(q);
        let bold = |b: &Block| -> Vec<String> {
            let spans = b.spans.iter().filter(|(_, s)| s.bold);
            spans.map(|(r, _)| b.text[r.clone()].to_owned()).collect()
        };
        assert_eq!(bold(&blocks[1]), ["1. Qui accepte ?"]);
        assert_eq!(bold(&blocks[2]), ["A (recommandé)", "et"]);
        let depths: Vec<_> = blocks.iter().map(|b| b.depth).collect();
        assert_eq!(depths, [0, 0, 1, 1, 2, 2, 0]);
    }

    #[test]
    fn plain_text_code_and_tables_survive() {
        let t = "Plan à relire : https://github.com/o/r/pull/12";
        assert_eq!(plain(t), t);
        assert_eq!(
            plain("faite, à valider (#3) : 2 * 3"),
            "faite, à valider (#3) : 2 * 3"
        );
        assert_eq!(plain("```\na\n  b\n```\nfin"), "a\n  b\nfin");
        assert_eq!(plain("| A | B |\n|---|---|\n| 1 | 2 |"), "A · B\n1 · 2");
        assert_eq!(plain("## Titre\ntexte"), "Titre\ntexte");
        assert_eq!(
            plain("Voir [la PR](https://x.fr/1) et [a.rs](a.rs)."),
            "Voir la PR (https://x.fr/1) et a.rs."
        );
        assert!(parse("").is_empty());
    }
}
