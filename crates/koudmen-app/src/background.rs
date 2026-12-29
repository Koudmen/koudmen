//! Vie de l'application sans fenêtre : fermer la fenêtre laisse Koudmen dans la zone de
//! notification (ou la barre des menus), abonné au daemon, et l'icône système la rouvre telle
//! quelle. Sans icône visible (GNOME sans extension, par exemple), fermer la fenêtre quitte.

use async_channel::{Receiver, Sender};
use gpui::{
    App, Bounds, Entity, Global, SystemNotification, TitlebarOptions, WindowBounds, WindowOptions,
    prelude::*, px, size,
};

use crate::app::Koudmen;
use crate::tray::{Command, Status, Tray};

/// Fichier du dossier de données : l'annonce « reste ouvert » a déjà été faite.
const HINT_FILE: &str = "arriere-plan-annonce";

struct Background {
    addr: String,
    tray: Option<Tray>,
    status: Option<Status>,
    /// La vue survit à sa fenêtre : c'est elle qui tient l'abonnement aux événements.
    view: Option<Entity<Koudmen>>,
    /// Ouverture de fenêtre en cours, pour ne pas en ouvrir deux.
    opening: bool,
}

impl Global for Background {}

/// Installe l'icône système et ouvre la première fenêtre.
pub fn start(addr: String, commands: Sender<Command>, received: Receiver<Command>, cx: &mut App) {
    cx.set_quit_mode(gpui::QuitMode::Explicit);
    cx.set_global(Background {
        addr,
        tray: Tray::new(commands),
        status: None,
        view: None,
        opening: false,
    });
    // Windows n'annonce pas à l'icône un changement de thème de la barre des tâches.
    #[cfg(windows)]
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(5))
                .await;
            cx.update(|cx| {
                if let Some(tray) = &cx.global::<Background>().tray {
                    tray.follow_theme();
                }
            });
        }
    })
    .detach();
    cx.on_window_closed(|cx, _| {
        if !cx.windows().is_empty() {
            return;
        }
        let tray = cx.global::<Background>().tray.as_ref();
        if tray.is_some_and(Tray::visible) {
            announce(cx);
        } else {
            cx.quit();
        }
    })
    .detach();
    // Windows garde une icône fantôme si elle n'est pas retirée avant la fin du processus.
    cx.on_app_quit(|cx| {
        drop(cx.global_mut::<Background>().tray.take());
        async {}
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(command) = received.recv().await {
            cx.update(|cx| match command {
                Command::Show => show(cx),
                Command::Quit => cx.quit(),
            });
        }
    })
    .detach();
    show(cx);
}

/// Montre la fenêtre : au premier plan si elle est ouverte, sinon une nouvelle, avec la même vue.
pub fn show(cx: &mut App) {
    cx.activate(true);
    if let Some(window) = cx.windows().first().copied() {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        return;
    }
    if !cx.has_global::<Background>() || cx.global::<Background>().opening {
        return;
    }
    let state = cx.global_mut::<Background>();
    state.opening = true;
    let (addr, view) = (state.addr.clone(), state.view.clone());
    let first = view.is_none();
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
        move |window, cx| match view {
            Some(view) => {
                view.clone().update(cx, |this, cx| this.refocus(window, cx));
                view
            }
            None => {
                let view = cx.new(|cx| Koudmen::new(addr, window, cx));
                cx.observe(&view, |view, cx| update_tray(&view, cx))
                    .detach();
                cx.global_mut::<Background>().view = Some(view.clone());
                view
            }
        },
    );
    cx.spawn(async move |cx| {
        let result = opened.await;
        cx.update(|cx| {
            cx.global_mut::<Background>().opening = false;
            if let Err(err) = result {
                eprintln!("koudmen : ouverture de la fenêtre impossible : {err:#}");
                if first {
                    cx.quit();
                }
            }
        });
    })
    .detach();
}

/// Reporte l'état des agents sur l'icône, seulement quand il change.
fn update_tray(view: &Entity<Koudmen>, cx: &mut App) {
    let status = view.read(cx).tray_status();
    if cx.global::<Background>().status.as_ref() == Some(&status) {
        return;
    }
    let state = cx.global_mut::<Background>();
    if let Some(tray) = &state.tray {
        tray.set_status(&status);
    }
    state.status = Some(status);
}

/// À la toute première fermeture, dit où Koudmen est passé.
fn announce(cx: &mut App) {
    let Some(seen) = koudmen_proto::data_dir().map(|d| d.join(HINT_FILE)) else {
        return;
    };
    if seen.exists() || std::fs::write(&seen, "").is_err() {
        return;
    }
    let place = if cfg!(target_os = "macos") {
        "la barre des menus"
    } else {
        "la zone de notification"
    };
    cx.show_system_notification(SystemNotification {
        tag: "arriere-plan".into(),
        title: "Koudmen reste ouvert en arrière-plan".into(),
        body: format!("Son icône, dans {place}, rouvre la fenêtre ou quitte l'application.").into(),
        actions: Vec::new(),
    });
}
