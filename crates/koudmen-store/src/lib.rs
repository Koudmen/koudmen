//! Stockage SQLite de Koudmen (`docs/ARCHITECTURE.md`, « Modèle de données ») :
//! projets, sessions et journal d'événements. Les tables `goal`, `task`, `container` et `usage`
//! arrivent avec l'orchestrateur, `koudmen-box` et le suivi des coûts.

use std::path::Path;
use std::str::FromStr;

use koudmen_proto::{
    Goal, GoalStatus, Project, PullRequest, Review, SessionState, SessionSummary, Task, Usage,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions, SqliteRow};
use sqlx::{AssertSqlSafe, Row};

pub use sqlx::Error;
pub type Result<T> = std::result::Result<T, Error>;

/// Migrations, dans l'ordre : l'indice + 1 est la `user_version` atteinte.
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE project (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    path        TEXT NOT NULL UNIQUE,
    base_branch TEXT NOT NULL,
    agent       TEXT NOT NULL
);
CREATE TABLE session (
    id               TEXT PRIMARY KEY,
    project_id       TEXT NOT NULL REFERENCES project(id),
    title            TEXT NOT NULL,
    branch           TEXT NOT NULL,
    worktree         TEXT NOT NULL,
    state            TEXT NOT NULL,
    agent            TEXT NOT NULL,
    started_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    attention        TEXT,
    prompt           TEXT,
    agent_session_id TEXT
);
CREATE TABLE event (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    kind       TEXT NOT NULL,
    content    TEXT NOT NULL,
    at         INTEGER NOT NULL
);
CREATE INDEX event_session ON event(session_id, id);
"#,
    r#"
ALTER TABLE session ADD COLUMN base_branch TEXT NOT NULL DEFAULT '';
ALTER TABLE session ADD COLUMN pr TEXT;
"#,
    r#"
CREATE TABLE usage (
    session_id  TEXT PRIMARY KEY REFERENCES session(id) ON DELETE CASCADE,
    input       INTEGER NOT NULL,
    output      INTEGER NOT NULL,
    cache_read  INTEGER NOT NULL,
    cache_write INTEGER NOT NULL,
    counting    TEXT NOT NULL,
    updated_at  INTEGER NOT NULL
);
"#,
    r#"
CREATE TABLE goal (
    id           TEXT PRIMARY KEY,
    project_id   TEXT NOT NULL REFERENCES project(id),
    text         TEXT NOT NULL,
    status       TEXT NOT NULL,
    max_parallel INTEGER NOT NULL,
    error        TEXT,
    created_at   INTEGER NOT NULL
);
CREATE TABLE task (
    goal_id    TEXT NOT NULL REFERENCES goal(id) ON DELETE CASCADE,
    ord        INTEGER NOT NULL,
    title      TEXT NOT NULL,
    prompt     TEXT NOT NULL,
    depends_on TEXT NOT NULL,
    session_id TEXT,
    PRIMARY KEY (goal_id, ord)
);
"#,
    // 5 : agent, modèle et effort par session et par tâche ; avis du relecteur.
    r#"
ALTER TABLE session ADD COLUMN model TEXT;
ALTER TABLE session ADD COLUMN effort TEXT;
ALTER TABLE session ADD COLUMN review TEXT;
ALTER TABLE task ADD COLUMN agent TEXT;
ALTER TABLE task ADD COLUMN model TEXT;
ALTER TABLE task ADD COLUMN effort TEXT;
"#,
    // 6 : projets et sessions épinglés.
    r#"
ALTER TABLE project ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE session ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
"#,
    // 7 : mode projet, fiche portée par la session et session bureau.
    r#"
ALTER TABLE session ADD COLUMN fiche TEXT;
ALTER TABLE session ADD COLUMN planning INTEGER NOT NULL DEFAULT 0;
"#,
    // 8 : pilote du mode projet (état en JSON, par projet), corrections demandées par session.
    r#"
CREATE TABLE pilot (
    project_id TEXT PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE,
    state      TEXT NOT NULL
);
ALTER TABLE session ADD COLUMN fixes INTEGER NOT NULL DEFAULT 0;
"#,
];

/// Une session telle qu'elle est stockée : le résumé, plus ce qu'il faut pour la reprendre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub summary: SessionSummary,
    /// Consigne initiale.
    pub prompt: Option<String>,
    /// Identifiant de conversation de l'agent (`claude --session-id`), pour la reprise.
    pub agent_session_id: Option<String>,
}

fn state_to_str(state: SessionState) -> String {
    serde_json::to_value(state)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "failed".into())
}

fn state_from_str(s: &str) -> SessionState {
    serde_json::from_value(serde_json::Value::String(s.to_owned())).unwrap_or(SessionState::Failed)
}

fn pr_json(pr: Option<&PullRequest>) -> Option<String> {
    pr.and_then(|p| serde_json::to_string(p).ok())
}

#[derive(Debug, Clone, Copy)]
pub enum Pinnable {
    Project,
    Session,
}

fn project_from_row(r: &SqliteRow) -> Project {
    Project {
        id: r.get("id"),
        name: r.get("name"),
        path: r.get::<String, _>("path").into(),
        base_branch: r.get("base_branch"),
        agent: r.get("agent"),
        pinned: r.get::<i64, _>("pinned") != 0,
    }
}

fn session_from_row(r: &SqliteRow) -> SessionRecord {
    SessionRecord {
        summary: SessionSummary {
            id: r.get("id"),
            project_id: r.get("project_id"),
            title: r.get("title"),
            branch: r.get("branch"),
            worktree: r.get::<String, _>("worktree").into(),
            state: state_from_str(r.get("state")),
            agent: r.get("agent"),
            started_at: r.get::<i64, _>("started_at") as u64,
            updated_at: r.get::<i64, _>("updated_at") as u64,
            attention: r.get("attention"),
            base_branch: r.get("base_branch"),
            pr: r
                .get::<Option<String>, _>("pr")
                .and_then(|j| serde_json::from_str(&j).ok()),
            usage: r.get::<Option<i64>, _>("u_input").map(|input| Usage {
                input: input as u64,
                output: r.get::<i64, _>("u_output") as u64,
                cache_read: r.get::<i64, _>("u_cache_read") as u64,
                cache_write: r.get::<i64, _>("u_cache_write") as u64,
            }),
            // Les services vivent avec le daemon : rien à relire.
            services: Vec::new(),
            sandbox: None,
            model: r.get("model"),
            effort: r.get("effort"),
            review: r
                .get::<Option<String>, _>("review")
                .and_then(|j| serde_json::from_str(&j).ok()),
            prompt: r.get("prompt"),
            shells: Vec::new(),
            pinned: r.get::<i64, _>("pinned") != 0,
            previews: Vec::new(),
            fiche: r.get("fiche"),
            planning: r.get::<i64, _>("planning") != 0,
            fixes: r.get::<i64, _>("fixes") as u32,
        },
        prompt: r.get("prompt"),
        agent_session_id: r.get("agent_session_id"),
    }
}

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// Ouvre (ou crée) la base et applique les migrations manquantes.
    pub async fn open(path: &Path) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true);
        Self::with_options(options, 4).await
    }

    /// Base en mémoire, pour les tests.
    pub async fn open_in_memory() -> Result<Self> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        // Une seule connexion : chaque connexion en mémoire aurait sa propre base.
        Self::with_options(options, 1).await
    }

    async fn with_options(options: SqliteConnectOptions, max: u32) -> Result<Self> {
        let pool = SqlitePoolOptions::new()
            .max_connections(max)
            .connect_with(options)
            .await?;
        let store = Self { pool };
        store.migrate().await?;
        Ok(store)
    }

    async fn migrate(&self) -> Result<()> {
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&self.pool)
            .await?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version.max(0) as usize) {
            let mut tx = self.pool.begin().await?;
            // SQL sûr : migrations constantes du code, version entière.
            sqlx::raw_sql(AssertSqlSafe(*sql)).execute(&mut *tx).await?;
            sqlx::raw_sql(AssertSqlSafe(format!("PRAGMA user_version = {}", i + 1)))
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        Ok(())
    }

    pub async fn add_project(&self, p: &Project) -> Result<()> {
        sqlx::query(
            "INSERT INTO project (id, name, path, base_branch, agent) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&p.id)
        .bind(&p.name)
        .bind(p.path.to_string_lossy())
        .bind(&p.base_branch)
        .bind(&p.agent)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn projects(&self) -> Result<Vec<Project>> {
        let rows = sqlx::query("SELECT * FROM project ORDER BY name")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.iter().map(project_from_row).collect())
    }

    /// Épingle un projet (`project`) ou une session (`session`).
    pub async fn set_pinned(&self, table: Pinnable, id: &str, pinned: bool) -> Result<()> {
        let sql = match table {
            Pinnable::Project => "UPDATE project SET pinned = ? WHERE id = ?",
            Pinnable::Session => "UPDATE session SET pinned = ? WHERE id = ?",
        };
        sqlx::query(sql)
            .bind(pinned as i64)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn remove_project(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM project WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn insert_session(&self, s: &SessionRecord) -> Result<()> {
        let m = &s.summary;
        sqlx::query(
            "INSERT INTO session (id, project_id, title, branch, worktree, state, agent, \
             started_at, updated_at, attention, prompt, agent_session_id, base_branch, pr, \
             model, effort, fiche, planning) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&m.id)
        .bind(&m.project_id)
        .bind(&m.title)
        .bind(&m.branch)
        .bind(m.worktree.to_string_lossy())
        .bind(state_to_str(m.state))
        .bind(&m.agent)
        .bind(m.started_at as i64)
        .bind(m.updated_at as i64)
        .bind(&m.attention)
        .bind(&s.prompt)
        .bind(&s.agent_session_id)
        .bind(&m.base_branch)
        .bind(pr_json(m.pr.as_ref()))
        .bind(&m.model)
        .bind(&m.effort)
        .bind(&m.fiche)
        .bind(m.planning as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Change l'agent d'une session (et sa conversation, qui repart de zéro).
    pub async fn update_agent(&self, s: &SessionRecord) -> Result<()> {
        let m = &s.summary;
        sqlx::query(
            "UPDATE session SET agent = ?, model = ?, effort = ?, prompt = ?, \
             agent_session_id = ? WHERE id = ?",
        )
        .bind(&m.agent)
        .bind(&m.model)
        .bind(&m.effort)
        .bind(&s.prompt)
        .bind(&s.agent_session_id)
        .bind(&m.id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Enregistre le worktree d'une session déplacée.
    pub async fn update_worktree(&self, id: &str, path: &std::path::Path) -> Result<()> {
        sqlx::query("UPDATE session SET worktree = ? WHERE id = ?")
            .bind(path.to_string_lossy())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Enregistre le nombre de corrections demandées à l'agent par le pilote.
    pub async fn set_fixes(&self, id: &str, fixes: u32) -> Result<()> {
        sqlx::query("UPDATE session SET fixes = ? WHERE id = ?")
            .bind(fixes as i64)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Enregistre l'état du pilote d'un projet (JSON, propre au daemon).
    pub async fn save_pilot(&self, project_id: &str, state: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO pilot (project_id, state) VALUES (?, ?) \
             ON CONFLICT(project_id) DO UPDATE SET state = excluded.state",
        )
        .bind(project_id)
        .bind(state)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// État des pilotes, par projet.
    pub async fn pilots(&self) -> Result<Vec<(String, String)>> {
        let rows = sqlx::query("SELECT project_id, state FROM pilot")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .iter()
            .map(|r| (r.get("project_id"), r.get("state")))
            .collect())
    }

    /// Enregistre l'avis du relecteur.
    pub async fn update_review(&self, id: &str, review: Option<&Review>) -> Result<()> {
        sqlx::query("UPDATE session SET review = ? WHERE id = ?")
            .bind(review.and_then(|r| serde_json::to_string(r).ok()))
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Enregistre l'état, la cause éventuelle et l'heure du changement.
    pub async fn update_state(
        &self,
        id: &str,
        state: SessionState,
        attention: Option<&str>,
        at: u64,
    ) -> Result<()> {
        sqlx::query("UPDATE session SET state = ?, attention = ?, updated_at = ? WHERE id = ?")
            .bind(state_to_str(state))
            .bind(attention)
            .bind(at as i64)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Enregistre le dernier relevé de la PR de la session.
    pub async fn update_pr(&self, id: &str, pr: Option<&PullRequest>) -> Result<()> {
        sqlx::query("UPDATE session SET pr = ? WHERE id = ?")
            .bind(pr_json(pr))
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn sessions(&self) -> Result<Vec<SessionRecord>> {
        let rows = sqlx::query(
            "SELECT session.*, usage.input AS u_input, usage.output AS u_output, \
             usage.cache_read AS u_cache_read, usage.cache_write AS u_cache_write \
             FROM session LEFT JOIN usage ON usage.session_id = session.id \
             ORDER BY started_at, id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(session_from_row).collect())
    }

    /// Enregistre les tokens consommés par la session (décompte : abonnement, mode interactif).
    pub async fn set_usage(&self, id: &str, u: &Usage, at: u64) -> Result<()> {
        sqlx::query(
            "INSERT INTO usage (session_id, input, output, cache_read, cache_write, counting, updated_at) \
             VALUES (?, ?, ?, ?, ?, 'abonnement', ?) \
             ON CONFLICT(session_id) DO UPDATE SET input = excluded.input, output = excluded.output, \
             cache_read = excluded.cache_read, cache_write = excluded.cache_write, \
             updated_at = excluded.updated_at",
        )
        .bind(id)
        .bind(u.input as i64)
        .bind(u.output as i64)
        .bind(u.cache_read as i64)
        .bind(u.cache_write as i64)
        .bind(at as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Enregistre l'objectif et remplace ses tâches.
    pub async fn save_goal(&self, g: &Goal) -> Result<()> {
        let status = serde_json::to_value(g.status)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO goal (id, project_id, text, status, max_parallel, error, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET text = excluded.text, \
             status = excluded.status, max_parallel = excluded.max_parallel, error = excluded.error",
        )
        .bind(&g.id)
        .bind(&g.project_id)
        .bind(&g.text)
        .bind(status)
        .bind(g.max_parallel as i64)
        .bind(&g.error)
        .bind(g.created_at as i64)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM task WHERE goal_id = ?")
            .bind(&g.id)
            .execute(&mut *tx)
            .await?;
        for (i, t) in g.tasks.iter().enumerate() {
            sqlx::query(
                "INSERT INTO task (goal_id, ord, title, prompt, depends_on, session_id, agent, \
                 model, effort) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&g.id)
            .bind(i as i64)
            .bind(&t.title)
            .bind(&t.prompt)
            .bind(serde_json::to_string(&t.depends_on).unwrap_or_else(|_| "[]".into()))
            .bind(&t.session_id)
            .bind(&t.agent)
            .bind(&t.model)
            .bind(&t.effort)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    pub async fn goals(&self) -> Result<Vec<Goal>> {
        let rows = sqlx::query("SELECT * FROM goal ORDER BY created_at, id")
            .fetch_all(&self.pool)
            .await?;
        let mut goals = Vec::new();
        for r in rows {
            let id: String = r.get("id");
            let tasks = sqlx::query("SELECT * FROM task WHERE goal_id = ? ORDER BY ord")
                .bind(&id)
                .fetch_all(&self.pool)
                .await?
                .iter()
                .map(|t| Task {
                    title: t.get("title"),
                    prompt: t.get("prompt"),
                    depends_on: serde_json::from_str(&t.get::<String, _>("depends_on"))
                        .unwrap_or_default(),
                    session_id: t.get("session_id"),
                    agent: t.get("agent"),
                    model: t.get("model"),
                    effort: t.get("effort"),
                })
                .collect();
            goals.push(Goal {
                id,
                project_id: r.get("project_id"),
                text: r.get("text"),
                status: serde_json::from_value(serde_json::Value::String(r.get("status")))
                    .unwrap_or(GoalStatus::Draft),
                tasks,
                max_parallel: r.get::<i64, _>("max_parallel") as usize,
                error: r.get("error"),
                created_at: r.get::<i64, _>("created_at") as u64,
            });
        }
        Ok(goals)
    }

    pub async fn remove_goal(&self, id: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM task WHERE goal_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM goal WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }

    pub async fn remove_session(&self, id: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM usage WHERE session_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM event WHERE session_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM session WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }

    /// Ajoute une entrée au journal de la session (hook, changement d'état…).
    pub async fn add_event(
        &self,
        session_id: &str,
        kind: &str,
        content: &serde_json::Value,
        at: u64,
    ) -> Result<()> {
        sqlx::query("INSERT INTO event (session_id, kind, content, at) VALUES (?, ?, ?, ?)")
            .bind(session_id)
            .bind(kind)
            .bind(content.to_string())
            .bind(at as i64)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Les `limit` derniers événements d'une session, du plus ancien au plus récent.
    pub async fn events(
        &self,
        session_id: &str,
        limit: u32,
    ) -> Result<Vec<(String, serde_json::Value, u64)>> {
        let rows = sqlx::query(
            "SELECT kind, content, at FROM \
             (SELECT * FROM event WHERE session_id = ? ORDER BY id DESC LIMIT ?) ORDER BY id",
        )
        .bind(session_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| {
                let content: String = r.get("content");
                (
                    r.get("kind"),
                    serde_json::from_str(&content).unwrap_or(serde_json::Value::Null),
                    r.get::<i64, _>("at") as u64,
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Project {
        Project {
            id: "api".into(),
            name: "api".into(),
            path: "/code/api".into(),
            base_branch: "main".into(),
            agent: "claude".into(),
            pinned: false,
        }
    }

    fn record(id: &str) -> SessionRecord {
        SessionRecord {
            summary: SessionSummary {
                id: id.into(),
                project_id: "api".into(),
                title: "Titre".into(),
                branch: format!("koudmen/{id}"),
                worktree: format!("/code/.koudmen-worktrees/{id}").into(),
                state: SessionState::Running,
                agent: "claude".into(),
                started_at: 10,
                updated_at: 10,
                attention: None,
                base_branch: "main".into(),
                pr: None,
                usage: None,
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
            },
            prompt: Some("Fais ceci".into()),
            agent_session_id: Some("0b5c…".into()),
        }
    }

    #[tokio::test]
    async fn projects_and_sessions_round_trip() {
        let store = Store::open_in_memory().await.expect("base");
        store.add_project(&project()).await.expect("projet");
        assert!(store.add_project(&project()).await.is_err(), "id unique");
        assert_eq!(store.projects().await.expect("liste"), vec![project()]);

        store.insert_session(&record("a")).await.expect("session");
        store
            .update_state(
                "a",
                SessionState::WaitingForUser,
                Some("permission Bash"),
                20,
            )
            .await
            .expect("état");
        let got = store.sessions().await.expect("sessions");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].summary.state, SessionState::WaitingForUser);
        assert_eq!(got[0].summary.attention.as_deref(), Some("permission Bash"));
        assert_eq!(got[0].summary.updated_at, 20);
        assert_eq!(got[0].agent_session_id, record("a").agent_session_id);
        assert_eq!(got[0].summary.base_branch, "main");

        let pr = PullRequest {
            number: 12,
            url: "https://github.com/o/r/pull/12".into(),
            ..Default::default()
        };
        store.update_pr("a", Some(&pr)).await.expect("pr");
        assert_eq!(
            store.sessions().await.expect("sessions")[0].summary.pr,
            Some(pr)
        );

        let u = Usage {
            input: 1,
            output: 2,
            cache_read: 3,
            cache_write: 4,
        };
        store.set_usage("a", &u, 30).await.expect("usage");
        store
            .set_usage("a", &Usage { output: 9, ..u }, 31)
            .await
            .expect("usage bis");
        assert_eq!(
            store.sessions().await.expect("sessions")[0].summary.usage,
            Some(Usage { output: 9, ..u })
        );
        store
            .remove_session("a")
            .await
            .expect("suppression avec usage");
    }

    #[tokio::test]
    async fn goals_and_tasks_round_trip() {
        let store = Store::open_in_memory().await.expect("base");
        store.add_project(&project()).await.expect("projet");
        let mut g = Goal {
            id: "export".into(),
            project_id: "api".into(),
            text: "Export CSV".into(),
            status: GoalStatus::Draft,
            tasks: vec![
                Task {
                    title: "a".into(),
                    prompt: "pa".into(),
                    depends_on: vec![],
                    session_id: None,
                    ..Default::default()
                },
                Task {
                    title: "b".into(),
                    prompt: "pb".into(),
                    depends_on: vec![0],
                    session_id: None,
                    ..Default::default()
                },
            ],
            max_parallel: 2,
            error: None,
            created_at: 5,
        };
        store.save_goal(&g).await.expect("objectif");
        g.status = GoalStatus::Running;
        g.tasks[0].session_id = Some("a".into());
        g.tasks.pop();
        store.save_goal(&g).await.expect("mise à jour");
        assert_eq!(store.goals().await.expect("objectifs"), vec![g]);
        store.remove_goal("export").await.expect("retrait");
        assert!(store.goals().await.expect("objectifs").is_empty());
    }

    #[tokio::test]
    async fn pilot_state_goes_with_its_project() {
        let store = Store::open_in_memory().await.expect("base");
        store.add_project(&project()).await.expect("projet");
        store.save_pilot("api", "{}").await.expect("pilote");
        store.save_pilot("api", "{\"on\":true}").await.expect("maj");
        assert_eq!(
            store.pilots().await.expect("pilotes"),
            [("api".to_owned(), "{\"on\":true}".to_owned())]
        );
        store.insert_session(&record("a")).await.expect("session");
        store.set_fixes("a", 2).await.expect("corrections");
        assert_eq!(store.sessions().await.expect("liste")[0].summary.fixes, 2);
        store.remove_session("a").await.expect("retrait");
        store.remove_project("api").await.expect("retrait");
        assert!(store.pilots().await.expect("pilotes").is_empty());
    }

    #[tokio::test]
    async fn session_needs_an_existing_project() {
        let store = Store::open_in_memory().await.expect("base");
        assert!(store.insert_session(&record("a")).await.is_err());
    }

    #[tokio::test]
    async fn events_are_kept_per_session_and_removed_with_it() {
        let store = Store::open_in_memory().await.expect("base");
        store.add_project(&project()).await.expect("projet");
        store.insert_session(&record("a")).await.expect("session");
        for i in 0..5 {
            let content = serde_json::json!({ "n": i });
            store
                .add_event("a", "hook", &content, i)
                .await
                .expect("événement");
        }
        let last = store.events("a", 2).await.expect("journal");
        assert_eq!(last.iter().map(|e| e.2).collect::<Vec<_>>(), vec![3, 4]);
        store.remove_session("a").await.expect("suppression");
        assert!(store.events("a", 10).await.expect("journal").is_empty());
        assert!(store.sessions().await.expect("sessions").is_empty());
    }

    #[tokio::test]
    async fn file_database_persists_and_migrates_once() {
        let dir = std::env::temp_dir().join(format!("koudmen-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dossier");
        let path = dir.join("koudmen.db");
        {
            let store = Store::open(&path).await.expect("création");
            store.add_project(&project()).await.expect("projet");
        }
        let store = Store::open(&path).await.expect("réouverture");
        assert_eq!(store.projects().await.expect("liste").len(), 1);
    }
}
