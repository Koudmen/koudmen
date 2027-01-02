//! Koudmen — application de bureau (GPUI). Joint le daemon `koudmend` en TCP local.
// Pas de console sous Windows en version publiée.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod background;
mod board;
mod client;
mod form;
mod hosts;
mod instance;
mod markdown;
mod palette;
mod plan;
mod terminal;
mod theme;
mod tray;
mod update;
mod wsl;

use gpui::{App, KeyBinding, actions};
use koudmen_proto::DEFAULT_ADDR;

actions!(koudmen, [Quit]);

fn main() {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("koudmen {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let addr = std::env::var("KOUDMEN_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_owned());
    let (commands, received) = async_channel::unbounded();
    // Koudmen tourne déjà, peut-être sans fenêtre : on lui demande de se montrer.
    if !instance::acquire(&addr, commands.clone()) {
        eprintln!("koudmen : déjà ouvert, sa fenêtre est affichée");
        return;
    }
    let app = gpui_platform::application();
    // macOS : clic sur l'icône du Dock, ou nouveau lancement depuis le Finder.
    app.on_reopen(background::show);
    app.run(move |cx: &mut App| {
        cx.set_app_identity("io.github.koudmen", "Koudmen");
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        background::start(addr, commands, received, cx);
    });
}
