//! Koudmen — application de bureau (GPUI). Joint le daemon `koudmend` en TCP local.
// Pas de console sous Windows en version publiée.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod board;
mod client;
mod form;
mod hosts;
mod palette;
mod plan;
mod terminal;
mod theme;
mod update;

use gpui::{
    App, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, actions, prelude::*, px,
    size,
};
use koudmen_proto::DEFAULT_ADDR;

actions!(koudmen, [Quit]);

fn main() {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("koudmen {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let addr = std::env::var("KOUDMEN_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_owned());
    gpui_platform::application().run(move |cx: &mut App| {
        cx.set_app_identity("io.github.koudmen", "Koudmen");
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(1200.), px(780.)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Koudmen".into()),
                    ..Default::default()
                }),
                app_id: Some("io.github.koudmen".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| app::Koudmen::new(addr, window, cx)),
        );
        cx.spawn(async move |cx| {
            if let Err(err) = opened.await {
                eprintln!("koudmen : ouverture de la fenêtre impossible : {err:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
}
