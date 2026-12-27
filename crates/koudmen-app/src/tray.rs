//! Icône système : barre des menus de macOS, zone de notification de Windows (`tray-icon`) et de
//! Linux (`ksni`, protocole StatusNotifierItem sur D-Bus). Un point rouge dit qu'un agent attend.

use async_channel::Sender;
use koudmen_proto::SessionSummary;

use crate::board::Column;

const OPEN: &str = "Ouvrir Koudmen";
const QUIT: &str = "Quitter Koudmen";

/// Ce que demande l'icône système, ou une seconde instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Show,
    Quit,
}

/// Résumé des sessions montré par l'icône.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    connected: bool,
    running: usize,
    waiting: usize,
    needs_fix: usize,
    ready: usize,
}

impl Status {
    /// `asked` : questions et jalons du pilote. Une session pilotée au repos ne t'attend pas : elle
    /// compte comme en cours, et sa PR prête sera mergée sans toi.
    pub fn of(
        connected: bool,
        sessions: &[SessionSummary],
        piloted: impl Fn(&SessionSummary) -> bool,
        asked: usize,
    ) -> Self {
        if !connected {
            return Self::default();
        }
        let mut status = Self {
            connected,
            waiting: asked,
            ..Self::default()
        };
        for s in sessions {
            match (Column::of(s.state), piloted(s)) {
                (Column::Running, _) | (Column::Waiting, true) => status.running += 1,
                (Column::Waiting, false) => status.waiting += 1,
                (Column::NeedsFix, _) => status.needs_fix += 1,
                (Column::Ready, false) => status.ready += 1,
                (Column::Ready, true) | (Column::Review | Column::Finished, _) => {}
            }
        }
        status
    }

    /// Un agent attend une réponse : l'icône porte un point rouge.
    fn attention(&self) -> bool {
        self.waiting > 0
    }

    fn label(&self) -> String {
        if !self.connected {
            return "Daemon non connecté".into();
        }
        let parts: Vec<String> = [
            (self.waiting, "en attente de toi"),
            (self.running, "en cours"),
            (self.needs_fix, "à corriger"),
            (self.ready, "à merger"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
        if parts.is_empty() {
            "Aucun agent en cours".into()
        } else {
            parts.join(", ")
        }
    }
}

/// Symbole monochrome : macOS le teinte selon la barre des menus (image « modèle »).
#[cfg(target_os = "macos")]
const TEMPLATE: &[u8] = include_bytes!("../../../assets/tray/macos/koudmenTemplate@2x.png");
/// Pastille en couleurs, lisible sur une barre claire ou sombre.
#[cfg(target_os = "macos")]
const PLATE: &[u8] = include_bytes!("../../../assets/linux/hicolor/64x64/apps/koudmen.png");
#[cfg(not(any(windows, target_os = "macos")))]
const PLATE: &[u8] = include_bytes!("../../../assets/linux/hicolor/32x32/apps/koudmen.png");
/// Symbole foncé pour une barre des tâches claire, clair pour une sombre.
#[cfg(windows)]
const ON_LIGHT: &[u8] = include_bytes!("../../../assets/tray/windows/theme-clair-32.png");
#[cfg(windows)]
const ON_DARK: &[u8] = include_bytes!("../../../assets/tray/windows/theme-sombre-32.png");

/// Image PNG en RGBA (côté, pixels), avec le point rouge si `attention`.
fn icon(file: &[u8], attention: bool) -> Option<(u32, Vec<u8>)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(file))
        .read_info()
        .ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    if info.color_type != png::ColorType::Rgba || info.width != info.height {
        return None;
    }
    rgba.truncate(info.buffer_size());
    if attention {
        badge(&mut rgba, info.width);
    }
    Some((info.width, rgba))
}

/// Point rouge détaché du symbole par un vide, en bas à droite.
fn badge(rgba: &mut [u8], side: u32) {
    let radius = side as f32 * 0.24;
    let center = side as f32 - radius;
    for (i, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = (i as u32 % side) as f32 + 0.5;
        let y = (i as u32 / side) as f32 + 0.5;
        let distance = (x - center).hypot(y - center);
        if distance <= radius * 0.78 {
            *pixel = [0xF2, 0x6D, 0x6D, 0xFF];
        } else if distance <= radius {
            *pixel = [0; 4];
        }
    }
}

pub use platform::Tray;

#[cfg(any(windows, target_os = "macos"))]
mod platform {
    use std::sync::Arc;

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    use super::*;

    /// À créer et garder sur le fil de l'interface ; l'icône disparaît avec cette valeur.
    pub struct Tray {
        icon: TrayIcon,
        summary: MenuItem,
        /// Ce que l'icône montre : point rouge, barre des tâches claire.
        #[cfg(windows)]
        shown: std::cell::Cell<(bool, bool)>,
    }

    impl Tray {
        pub fn new(commands: Sender<Command>) -> Option<Self> {
            Self::build(commands)
                .inspect_err(|e| eprintln!("koudmen : icône système indisponible : {e}"))
                .ok()
        }

        fn build(commands: Sender<Command>) -> Result<Self, Box<dyn std::error::Error>> {
            let label = Status::default().label();
            let summary = MenuItem::new(&label, false, None);
            let open = MenuItem::new(OPEN, true, None);
            let quit = MenuItem::new(QUIT, true, None);
            let menu = Menu::new();
            menu.append_items(&[&summary, &PredefinedMenuItem::separator(), &open, &quit])?;
            #[cfg(windows)]
            let shown = std::cell::Cell::new((false, light_taskbar()));
            let builder = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                // Windows : le clic gauche ouvre la fenêtre. macOS : il déroule le menu.
                .with_menu_on_left_click(cfg!(target_os = "macos"))
                .with_tooltip(format!("Koudmen : {label}"));
            #[cfg(target_os = "macos")]
            let builder = builder.with_icon_templated(image(false).ok_or("image illisible")?);
            #[cfg(windows)]
            let builder = builder.with_icon(image(false, shown.get().1).ok_or("image illisible")?);
            let icon = builder.build()?;

            let (open, quit) = (open.id().clone(), quit.id().clone());
            let clicks = commands.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                if event.id == open {
                    let _ = commands.try_send(Command::Show);
                } else if event.id == quit {
                    let _ = commands.try_send(Command::Quit);
                }
            })));
            TrayIconEvent::set_event_handler(Some(move |event| {
                if cfg!(windows)
                    && let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                {
                    let _ = clicks.try_send(Command::Show);
                }
            }));
            Ok(Self {
                icon,
                summary,
                #[cfg(windows)]
                shown,
            })
        }

        pub fn visible(&self) -> bool {
            true
        }

        pub fn set_status(&self, status: &Status) {
            let label = status.label();
            self.summary.set_text(&label);
            let _ = self.icon.set_tooltip(Some(format!("Koudmen : {label}")));
            self.show(status.attention());
        }

        /// Une image modèle perd ses couleurs : le point rouge demande la pastille.
        #[cfg(target_os = "macos")]
        fn show(&self, attention: bool) {
            let image = image(attention);
            let _ = if attention {
                self.icon.set_icon(image)
            } else {
                self.icon.set_icon_templated(image)
            };
        }

        #[cfg(windows)]
        fn show(&self, attention: bool) {
            let light = light_taskbar();
            self.shown.set((attention, light));
            let _ = self.icon.set_icon(image(attention, light));
        }

        /// Reprend l'image adaptée si la barre des tâches a changé de thème.
        #[cfg(windows)]
        pub fn follow_theme(&self) {
            let (attention, light) = self.shown.get();
            if light != light_taskbar() {
                self.show(attention);
            }
        }
    }

    /// Dessinée sur 18 points, la taille conseillée dans la barre des menus.
    #[cfg(target_os = "macos")]
    fn image(attention: bool) -> Option<Icon> {
        let (side, rgba) = icon(if attention { PLATE } else { TEMPLATE }, attention)?;
        Icon::from_rgba_with_scale(rgba, side, side, f64::from(side) / 18.).ok()
    }

    #[cfg(windows)]
    fn image(attention: bool, light: bool) -> Option<Icon> {
        let (side, rgba) = icon(if light { ON_LIGHT } else { ON_DARK }, attention)?;
        Icon::from_rgba(rgba, side, side).ok()
    }

    /// Thème de la barre des tâches, distinct de celui des applications. Sombre si inconnu.
    #[cfg(windows)]
    fn light_taskbar() -> bool {
        windows_registry::CURRENT_USER
            .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|key| key.get_u32("SystemUsesLightTheme"))
            .is_ok_and(|light| light != 0)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use ksni::blocking::TrayMethods;
    use ksni::menu::{MenuItem, StandardItem};

    use super::*;

    /// L'icône vit sur son propre fil : un bus D-Bus lent ne bloque pas l'interface.
    pub struct Tray {
        status: Sender<Status>,
        visible: Arc<AtomicBool>,
    }

    impl Tray {
        pub fn new(commands: Sender<Command>) -> Option<Self> {
            let (status, received) = async_channel::unbounded();
            let visible = Arc::new(AtomicBool::new(false));
            let item = Item {
                commands,
                status: Status::default(),
                visible: visible.clone(),
            };
            std::thread::spawn(move || {
                let visible = item.visible.clone();
                visible.store(true, Ordering::Relaxed);
                // Bureau sans zone de notification, ou pas encore prête : l'icône apparaîtra
                // avec elle (`watcher_online`).
                let handle = match item.assume_sni_available(true).spawn() {
                    Ok(handle) => handle,
                    Err(e) => {
                        visible.store(false, Ordering::Relaxed);
                        eprintln!("koudmen : icône système indisponible : {e}");
                        return;
                    }
                };
                while let Ok(status) = received.recv_blocking() {
                    handle.update(|item| item.status = status);
                }
                handle.shutdown().wait();
            });
            Some(Self { status, visible })
        }

        pub fn visible(&self) -> bool {
            self.visible.load(Ordering::Relaxed)
        }

        pub fn set_status(&self, status: &Status) {
            let _ = self.status.try_send(status.clone());
        }
    }

    struct Item {
        commands: Sender<Command>,
        status: Status,
        visible: Arc<AtomicBool>,
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "io.github.koudmen".into()
        }

        fn title(&self) -> String {
            "Koudmen".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let Some((side, mut data)) = icon(PLATE, self.status.attention()) else {
                return Vec::new();
            };
            for pixel in data.as_chunks_mut::<4>().0 {
                pixel.rotate_right(1); // RGBA vers ARGB
            }
            vec![ksni::Icon {
                width: side as i32,
                height: side as i32,
                data,
            }]
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: "Koudmen".into(),
                description: self.status.label(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.commands.try_send(Command::Show);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let entry = |label: &str, command| {
                StandardItem {
                    label: label.into(),
                    activate: Box::new(move |this: &mut Self| {
                        let _ = this.commands.try_send(command);
                    }),
                    ..Default::default()
                }
                .into()
            };
            vec![
                StandardItem {
                    label: self.status.label(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                entry(OPEN, Command::Show),
                entry(QUIT, Command::Quit),
            ]
        }

        fn watcher_online(&self) {
            self.visible.store(true, Ordering::Relaxed);
        }

        fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
            self.visible.store(false, Ordering::Relaxed);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(waiting: usize, running: usize) -> Status {
        Status {
            connected: true,
            waiting,
            running,
            ..Default::default()
        }
    }

    #[test]
    fn label_sums_up_the_sessions() {
        assert_eq!(
            Status::of(false, &[], |_| false, 0).label(),
            "Daemon non connecté"
        );
        assert_eq!(
            Status::of(true, &[], |_| false, 0).label(),
            "Aucun agent en cours"
        );
        // Un jalon du pilote attend ta validation.
        assert!(Status::of(true, &[], |_| true, 1).attention());
        assert_eq!(status(1, 2).label(), "1 en attente de toi, 2 en cours");
    }

    #[test]
    fn badge_shows_only_when_an_agent_waits() {
        assert!(!status(0, 3).attention());
        #[cfg(windows)]
        let files = [ON_LIGHT, ON_DARK];
        #[cfg(target_os = "macos")]
        let files = [TEMPLATE, PLATE];
        #[cfg(not(any(windows, target_os = "macos")))]
        let files = [PLATE];
        for file in files {
            let (side, plain) = icon(file, false).unwrap();
            let (_, marked) = icon(file, status(1, 0).attention()).unwrap();
            assert_eq!(plain.len(), (side * side * 4) as usize);
            assert_eq!(plain.len(), marked.len());
            let red = |rgba: &[u8]| rgba.as_chunks::<4>().0.contains(&[0xF2, 0x6D, 0x6D, 0xFF]);
            assert!(!red(&plain) && red(&marked));
        }
    }
}
