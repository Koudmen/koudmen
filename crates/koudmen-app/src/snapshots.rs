//! Captures de l'interface, rendues hors écran (Metal sous macOS, wgpu sous Linux) avec un état
//! de démonstration : de quoi vérifier le rendu sans écran ni daemon.
//!
//! ```text
//! cargo test -p koudmen-app snapshots -- --ignored
//! ```
//!
//! Les PNG sont écrits dans `target/snapshots/`.

use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{HeadlessAppContext, Window, px, size};
use koudmen_proto::{
    AgentInfo, ChatMessage, Checks, DiffFile, DiffLine, Goal, GoalStatus, Hunk, JournalEntry,
    LineKind, Project, PullRequest, Review, ReviewStatus, ServiceInfo, ServiceState, SessionState,
    SessionSummary, Task,
};

use super::*;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn session(
    id: &str,
    title: &str,
    state: SessionState,
    attention: Option<&str>,
    pr: Option<PullRequest>,
) -> SessionSummary {
    SessionSummary {
        id: id.into(),
        project_id: "api-master".into(),
        title: title.into(),
        branch: format!("koudmen/{id}"),
        worktree: format!("/home/jessie/code/.koudmen-worktrees/{id}").into(),
        state,
        agent: "claude".into(),
        started_at: now() - 7 * 60,
        updated_at: now(),
        attention: attention.map(str::to_owned),
        base_branch: "main".into(),
        pr,
        usage: Some(koudmen_proto::Usage {
            input: 4_100,
            output: 36_900,
            cache_read: 1_200_000,
            cache_write: 0,
        }),
        services: Vec::new(),
        sandbox: None,
        model: None,
        effort: None,
        review: None,
        prompt: None,
        shells: Vec::new(),
        pinned: false,
        previews: Vec::new(),
        fiche: None,
        planning: false,
        fixes: 0,
    }
}

fn pr(number: u64, checks: Checks, approved: bool) -> Option<PullRequest> {
    Some(PullRequest {
        number,
        url: format!("https://github.com/o/r/pull/{number}"),
        checks,
        failed: if checks == Checks::Failing {
            vec!["phpunit".into()]
        } else {
            vec![]
        },
        approved,
        ..Default::default()
    })
}

/// Un faux flux terminal : une paire de sockets locales.
fn writer() -> TerminalWriter {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let stream = TcpStream::connect(listener.local_addr().expect("addr")).expect("connexion");
    let _ = listener.accept();
    TerminalWriter::for_test(stream)
}

/// L'état de la maquette : un projet, une session par colonne, un terminal, un diff.
fn demo(window: &mut Window, cx: &mut Context<Koudmen>) -> Koudmen {
    let mut k = Koudmen::empty("127.0.0.1:47321".into(), window, cx);
    k.conn = ConnState::Connected {
        version: env!("CARGO_PKG_VERSION").into(),
        max_sessions: 4,
        containers: true,
        host: "WSL2 · noyau 6.6.87".into(),
    };
    k.projects = vec![Project {
        id: "api-master".into(),
        name: "api-master".into(),
        path: "/home/jessie/code/api-master".into(),
        base_branch: "main".into(),
        agent: "claude".into(),
        pinned: false,
    }];
    k.sessions = vec![
        session(
            "devis-export",
            "Endpoint GET /devis/export",
            SessionState::Running,
            None,
            None,
        ),
        session(
            "devis-tests",
            "Tests fonctionnels export",
            SessionState::WaitingForUser,
            Some("Claude needs your permission to use Bash: doctrine:migrations:migrate"),
            None,
        ),
        session(
            "devis-repo",
            "Refacto DevisRepository",
            SessionState::NeedsFix,
            Some("CI en échec : phpunit"),
            pr(414, Checks::Failing, false),
        ),
        session(
            "filtre-centre",
            "Filtre API Platform par centre",
            SessionState::PrOpen,
            Some("PR #412 · CI en cours"),
            pr(412, Checks::Pending, false),
        ),
        session(
            "devis-dto",
            "DTO DevisCsvRow",
            SessionState::ReadyToMerge,
            Some("PR #411 · CI verte, approuvée"),
            pr(411, Checks::Passing, true),
        ),
        session(
            "devis-old",
            "Ancienne approche",
            SessionState::Stopped,
            Some("Arrêtée à ta demande."),
            None,
        ),
    ];
    // Une base par session, un Redis partagé par le projet.
    let redis = ServiceInfo {
        name: "redis".into(),
        container: "redis-api-master".into(),
        image: "redis:7".into(),
        port: Some(63790),
        shared: true,
        state: ServiceState::Running,
        error: None,
    };
    for (i, s) in k.sessions.iter_mut().enumerate().take(3) {
        s.services = vec![
            ServiceInfo {
                name: "postgres".into(),
                container: format!("postgres-{}", s.id),
                image: "postgres:16".into(),
                port: Some(54321 + i as u16),
                shared: false,
                state: if i == 2 {
                    ServiceState::Failed
                } else {
                    ServiceState::Running
                },
                error: (i == 2).then(|| "arrêté (code 1)".to_owned()),
            },
            redis.clone(),
        ];
    }
    for s in k.sessions.iter_mut().take(4) {
        s.sandbox = Some("koudmen/dev-php:8.4".into());
    }
    // Agents et modèles variés ; avis du relecteur sur les PR.
    let agent = |id: &str, name: &str, installed: bool, models: &[&str]| AgentInfo {
        id: id.into(),
        name: name.into(),
        program: id.into(),
        installed,
        models: models.iter().map(|m| (*m).to_owned()).collect(),
        efforts: Vec::new(),
    };
    k.agents = vec![
        agent(
            "claude",
            "Claude Code",
            true,
            &["fable", "opus", "sonnet", "haiku"],
        ),
        agent("codex", "Codex", false, &[]),
        agent("gemini", "Gemini CLI", true, &["auto", "gemini-2.5-pro"]),
    ];
    k.sessions[0].model = Some("opus".into());
    k.sessions[0].shells = vec!["devis-export:1".into()];
    k.sessions[4].pinned = true;
    k.sessions[0].previews = vec![
        "http://localhost:8000/".into(),
        "http://localhost:5173/".into(),
    ];
    k.projects[0].pinned = true;
    k.sessions[0].prompt =
        Some("Implémente GET /devis/export?centre=… en CSV, DTO dédié, tests fonctionnels.".into());
    k.files = Some(Ok([
        "composer.json",
        "src/Controller/DevisExportController.php",
        "src/Dto/DevisCsvRow.php",
        "src/Entity/Devis.php",
        "tests/Functional/DevisExportTest.php",
    ]
    .map(str::to_owned)
    .to_vec()));
    k.sessions[0].effort = Some("high".into());
    k.sessions[1].agent = "gemini".into();
    k.sessions[1].model = Some("gemini-2.5-pro".into());
    let review = |status, text: &str| {
        Some(Review {
            head: "h".into(),
            status,
            text: text.into(),
            at: now(),
        })
    };
    k.sessions[2].review = review(
        ReviewStatus::ChangesRequested,
        "1. DevisRepository.php:42 requête sans filtre de centre",
    );
    k.sessions[3].review = review(ReviewStatus::Running, "");
    k.sessions[4].review = review(ReviewStatus::Approved, "Rien à signaler.");
    k.box_config = Some((
        "api-master".into(),
        "[sandbox]\nimage = \"koudmen/dev-php:8.4\"\n\n[services.postgres]\nimage = \"postgres:16\"\nport = 5432          # → DATABASE_URL\n\n[services.redis]\nimage = \"redis:7\"\nscope = \"projet\"\nport = 6379\n".into(),
    ));
    let task = |title: &str, prompt: &str, deps: &[usize], session: Option<&str>| Task {
        title: title.into(),
        prompt: prompt.into(),
        depends_on: deps.to_vec(),
        session_id: session.map(str::to_owned),
        ..Default::default()
    };
    k.goals = vec![
        Goal {
            id: "export-csv".into(),
            project_id: "api-master".into(),
            text: "Export CSV des devis par centre".into(),
            status: GoalStatus::Running,
            tasks: vec![
                task("DTO DevisCsvRow", "DTO de ligne CSV", &[], Some("devis-dto")),
                task("Endpoint GET /devis/export", "Réponse en flux", &[0], Some("devis-export")),
                task("Tests fonctionnels export", "Cas nominal, centre interdit", &[], Some("devis-tests")),
            ],
            max_parallel: 2,
            error: None,
            created_at: now() - 3600,
        },
        Goal {
            id: "notifications".into(),
            project_id: "api-master".into(),
            text: "Ajouter un export CSV des devis filtrable par centre, avec contrôle d'accès par centre et tests fonctionnels".into(),
            status: GoalStatus::Draft,
            tasks: vec![
                task("Entité Devis : champ centre + migration", "Ajouter la relation Centre, la migration Doctrine et l'index sur (centre, date).", &[], None),
                task("Endpoint GET /devis/export + voter par centre", "DTO DevisCsvRow, réponse en flux, voter qui vérifie l'accès au centre.", &[0], None),
                task("Tests fonctionnels de l'export", "Cas nominal, centre interdit, centre vide ; fixtures Foundry.", &[], None),
            ],
            max_parallel: 2,
            error: None,
            created_at: now(),
        },
    ];
    let fiche = |id: &str, m: &str, title: &str, state, missing: &[&str]| koudmen_proto::Fiche {
        id: id.into(),
        title: title.into(),
        path: format!("docs/taches/{m}/{id}.md"),
        milestone: Some(m.into()),
        state,
        missing: missing.iter().map(|s| (*s).to_owned()).collect(),
        model: Some("sonnet".into()),
        ..Default::default()
    };
    use koudmen_proto::FicheState as F;
    let mut running = fiche(
        "M2-03",
        "M2",
        "Endpoint GET /devis/export + voter par centre",
        F::Running,
        &[],
    );
    running.session_id = Some("devis-export".into());
    let mut stop = fiche(
        "M2-05",
        "M2",
        "Vérification de fin de jalon sur clone propre",
        F::Waiting,
        &["M2-04 (a_faire)"],
    );
    stop.stop = true;
    let mut sensitive = fiche(
        "M3-02",
        "M3",
        "Droits d'envoi du devis par courriel",
        F::Waiting,
        &["M2-05 (a_faire)"],
    );
    sensitive.sensitive = true;
    k.plans = vec![koudmen_proto::Plan {
        project_id: "api-master".into(),
        dir: "docs/taches".into(),
        source: "origin/master".into(),
        milestones: vec!["M1".into(), "M2".into(), "M3".into()],
        fiches: vec![
            fiche(
                "M1-01",
                "M1",
                "Entité Devis : champ centre + migration",
                F::Done,
                &[],
            ),
            fiche("M1-02", "M1", "Fixtures Foundry des centres", F::Done, &[]),
            fiche("M2-01", "M2", "DTO DevisCsvRow", F::Done, &[]),
            fiche(
                "M2-02",
                "M2",
                "Tests fonctionnels de l'export",
                F::Ready,
                &[],
            ),
            running,
            fiche("M2-04", "M2", "Filtre par période", F::Blocked, &[]),
            stop,
            fiche("M3-01", "M3", "Export PDF des devis", F::Draft, &[]),
            sensitive,
        ],
        warnings: Vec::new(),
        planning_session: None,
        error: None,
        read_at: now(),
        pilot: koudmen_proto::Pilot {
            status: koudmen_proto::PilotStatus::Running,
            milestone: Some("M2".into()),
            questions: vec![
                koudmen_proto::PilotQuestion {
                    fiche: "M1-01".into(),
                    text: "faite, à valider (point d'arrêt) : d'autres fiches l'attendent".into(),
                    can_validate: true,
                    ..Default::default()
                },
                koudmen_proto::PilotQuestion {
                    fiche: "M1-02".into(),
                    text: "faite, à valider (sensible) : d'autres fiches l'attendent".into(),
                    can_validate: true,
                    ..Default::default()
                },
                koudmen_proto::PilotQuestion {
                    fiche: "M2-04".into(),
                    text: "Un point que la spec ne tranche pas.\n\n\
                           **1. Quelle date filtre la période ?** L'écran montre la date de\n\
                           création, l'export celle d'envoi.\n\n\
                           - **A (recommandé)** : la création, `created_at`. Un devis jamais envoyé \
                           reste **toujours** visible, ce que demande le suivi commercial. Les \
                           exports déjà produits ne changent pas.\n\
                           - **B** : l'envoi, `sent_at`.\n\n\
                           Une réponse comme « 1A » suffit."
                        .into(),
                    decision: true,
                    ..Default::default()
                },
            ],
            fiches_today: 3,
            fiches_max: Some(12),
            tokens_today: 1_240_000,
            ..Default::default()
        },
    }];
    let mut model = TerminalModel::new(100, 30);
    model.feed(
        "\x1b[38;2;150;150;150m> Implémente GET /devis/export?centre=… en CSV, DTO dédié, tests.\x1b[0m\r\n\r\n\
         \x1b[32m●\x1b[0m Read src/Entity/Devis.php\r\n\
         \x1b[32m●\x1b[0m Write src/Dto/DevisCsvRow.php \x1b[32m(+28)\x1b[0m\r\n\
         \x1b[32m●\x1b[0m Bash php bin/phpunit tests/Functional/DevisExportTest.php\r\n\
         \x20 \x1b[2mOK (6 tests, 18 assertions)\x1b[0m\r\n\
         \x1b[34m●\x1b[0m J'ajoute le filtre par centre…\r\n"
            .as_bytes(),
    );
    k.terminal = Some(AttachedTerminal {
        attach: 0,
        model,
        writer: writer(),
        ended: false,
    });
    k.selected = Some("devis-export".into());
    let line = |kind, n: u32, text: &str| DiffLine {
        kind,
        old: (kind != LineKind::Added).then_some(n),
        new: (kind != LineKind::Removed).then_some(n),
        text: text.into(),
    };
    k.diff = Some(Ok(vec![
        DiffFile {
            path: "src/Controller/DevisExportController.php".into(),
            added: 4,
            removed: 1,
            binary: false,
            hunks: vec![Hunk {
                header: "@@ -0,0 +1,42 @@".into(),
                lines: vec![
                    line(LineKind::Context, 1, "<?php"),
                    line(LineKind::Removed, 2, "// TODO"),
                    line(
                        LineKind::Added,
                        2,
                        "#[Route('/devis/export', methods: ['GET'])]",
                    ),
                    line(
                        LineKind::Added,
                        3,
                        "public function __invoke(Request $request): StreamedResponse",
                    ),
                    line(LineKind::Added, 4, "{"),
                    line(
                        LineKind::Added,
                        5,
                        "    $centre = $request->query->getInt('centre');",
                    ),
                ],
            }],
        },
        DiffFile {
            path: "src/Dto/DevisCsvRow.php".into(),
            added: 28,
            removed: 0,
            binary: false,
            hunks: vec![],
        },
    ]));
    k.journal = vec![
        JournalEntry {
            kind: "hook".into(),
            text: "UserPromptSubmit".into(),
            at: now() - 400,
        },
        JournalEntry {
            kind: "état".into(),
            text: "running".into(),
            at: now() - 390,
        },
        JournalEntry {
            kind: "message".into(),
            text: "Commentaire de revue sur `src/Dto/DevisCsvRow.php`…".into(),
            at: now() - 60,
        },
    ];
    k
}

fn out_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/snapshots");
    std::fs::create_dir_all(&dir).expect("dossier des captures");
    dir
}

/// Rend `prepare(demo)` dans une fenêtre 1440×900 hors écran et l'écrit en PNG.
fn capture(
    name: &str,
    prepare: impl FnOnce(&mut Koudmen, &mut Window, &mut Context<Koudmen>) + 'static,
) {
    let text_system = Arc::new(gpui_platform_apple::AppleTextSystem::new());
    let mut cx = HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let window = cx
        .open_window(size(px(1440.), px(900.)), move |window, cx| {
            cx.new(|cx| {
                let mut k = demo(window, cx);
                prepare(&mut k, window, cx);
                k
            })
        })
        .expect("fenêtre");
    cx.run_until_parked();
    // Deux images : la première mesure le terminal, la seconde dessine à la bonne taille.
    cx.update_window(window.into(), |_, window, _| window.refresh())
        .expect("rafraîchissement");
    cx.run_until_parked();
    let image = cx.capture_screenshot(window.into()).expect("capture");
    let path = out_dir().join(format!("{name}.png"));
    image.save(&path).expect("PNG");
    eprintln!("capture : {}", path.display());
}

#[test]
#[ignore = "rendu GPU : à lancer exprès (--ignored)"]
fn snapshots() {
    capture("1-kanban", |_, _, _| {});
    capture("2-session", |k, _, _| k.view = View::Session);
    capture("3-journal", |k, _, _| {
        k.view = View::Session;
        k.side = Side::Journal;
    });
    capture("4-palette", |k, window, cx| {
        k.open_palette("rep", window, cx)
    });
    capture("5-nouvelle-session", |k, window, cx| {
        k.open_new_session(window, cx);
        if let Some(f) = k.form.as_mut() {
            f.fields[0].value = "Export CSV des devis".into();
        }
    });
    capture("7-objectif", |k, _, _| {
        k.view = View::Goals;
        k.selected_goal = Some("notifications".into());
    });
    capture("8-objectifs", |k, _, _| k.view = View::Goals);
    capture("16-plan", |k, _, _| {
        k.view = View::Plan;
        k.project_filter = Some("api-master".into());
    });
    capture("14-conversation", |k, _, _| {
        k.view = View::Session;
        k.show_chat = true;
        let m = |role: &str, text: &str| ChatMessage {
            role: role.into(),
            text: text.into(),
        };
        k.conversation = Some(Ok(vec![
            m(
                "user",
                "Implémente GET /devis/export?centre=… en CSV, DTO dédié, tests fonctionnels.",
            ),
            m(
                "assistant",
                "Je regarde l'entité Devis et les contrôleurs existants.",
            ),
            m("tool", "Read src/Entity/Devis.php"),
            m("tool", "Write src/Dto/DevisCsvRow.php"),
            m(
                "tool",
                "Bash php bin/phpunit tests/Functional/DevisExportTest.php",
            ),
            m(
                "assistant",
                "Les **6 tests** passent :\n\n- export d'un centre ;\n- refus sans le rôle \
                 `ROLE_GESTION`.\n\n```php\n$centre = $request->query->getInt('centre');\n\
                 ```\n\nJ'ajoute le filtre par centre.",
            ),
        ]));
    });
    capture("15-apercu", |k, _, _| {
        k.view = View::Session;
        k.side = Side::Preview;
    });
    capture("12-resume", |k, _, _| {
        k.view = View::Session;
        k.side = Side::Summary;
    });
    capture("13-fichiers", |k, _, _| {
        k.view = View::Session;
        k.side = Side::Files;
        k.file_view = Some((
            "src/Dto/DevisCsvRow.php".into(),
            Ok("<?php\n\nnamespace App\\Dto;\n\nfinal readonly class DevisCsvRow\n{\n    public function __construct(\n        public string $numero,\n        public string $centre,\n        public int $montantCentimes,\n    ) {}\n}\n".into()),
        ));
    });
    capture("11-selection", |k, window, _| {
        k.view = View::Session;
        // Le redimensionnement du premier rendu efface la sélection : on le fait avant.
        k.fit_terminal(window);
        if let Some(t) = k.terminal.as_mut() {
            t.model.select_start(2, 2);
            t.model.select_to(20, 3);
        }
    });
    capture("10-changer-agent", |k, window, cx| {
        k.view = View::Session;
        k.open_switch_agent("devis-export".into(), window, cx);
    });
    capture("9-conteneurs", |k, _, _| k.view = View::Containers);
    capture("9-conteneurs-mac", |k, _, _| {
        k.view = View::Containers;
        if let ConnState::Connected { host, .. } = &mut k.conn {
            *host = "macOS 27.2".into();
        }
    });
    capture("11-daemon-ancien", |k, _, _| {
        if let ConnState::Connected { version, .. } = &mut k.conn {
            *version = "1.10.0".into();
        }
    });
    capture("6-commentaire", |k, window, cx| {
        k.view = View::Session;
        k.open_comment(
            (
                "src/Controller/DevisExportController.php".into(),
                5,
                "$centre = $request->query->getInt('centre');".into(),
            ),
            window,
            cx,
        );
    });
}
