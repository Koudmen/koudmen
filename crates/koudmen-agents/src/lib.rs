//! Adaptateurs d'agents (`docs/ARCHITECTURE.md`, « Workers » et « Détection de l'état »).
//!
//! Un adaptateur dit comment lancer et reprendre un agent dans un PTY, et s'il signale lui-même
//! son état. Claude Code le fait par ses hooks (`Notification`, `Stop`, `PreToolUse`…), que
//! Koudmen injecte avec `--settings` sans toucher au worktree. Les autres agents sont suivis par
//! une heuristique d'inactivité, côté daemon.
//!
//! Koudmen lance toujours le binaire officiel `claude`, connecté au compte de l'utilisateur ; il
//! ne lit ni ne réutilise jamais ses identifiants.

use koudmen_proto::SessionState;

pub mod catalog;
pub mod roles;
pub use catalog::Catalog;

/// Ce qu'il faut pour composer la ligne de commande d'une session.
pub struct LaunchContext<'a> {
    /// Identifiant Koudmen de la session.
    pub session_id: &'a str,
    /// Identifiant de conversation propre à l'agent (UUID pour Claude Code).
    pub agent_session_id: &'a str,
    pub title: &'a str,
    pub prompt: Option<&'a str>,
    /// Commande shell que les hooks de l'agent exécutent (`koudmend hook …`).
    pub hook_command: &'a str,
    /// Modèle et niveau d'effort choisis pour la session (sinon ceux de l'agent).
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    /// Ce que l'agent peut faire sans demander (sessions de fiche) ; sinon, ses propres réglages.
    pub permissions: Option<&'a Permissions>,
    /// Donne à Claude Code les rôles de Koudmen (`roles.toml`).
    pub roles: bool,
}

/// Permissions d'une session de fiche (`[agent]` de `koudmen.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permissions {
    /// Mode de permission de Claude Code (`acceptEdits`, `dontAsk`, `bypassPermissions`…).
    pub mode: String,
    /// Commandes autorisées, avec tous leurs arguments (`npm test`).
    pub commands: Vec<String>,
    /// Personne devant le terminal : ce qui demanderait une permission est refusé aussitôt.
    pub unattended: bool,
}

/// Commandes Git dont l'agent d'une fiche a toujours besoin.
const GIT_ALLOWED: &[&str] = &[
    "git status",
    "git diff",
    "git log",
    "git show",
    "git add",
    "git commit",
    "git fetch origin",
    "git merge",
];

/// Ce que l'agent d'une fiche ne fait jamais : Koudmen pousse, ouvre et merge les PR.
const DENIED: &[&str] = &[
    "git push",
    "git rebase",
    "git commit --amend",
    "gh pr create",
    "gh pr merge",
    "gh release",
];

impl Permissions {
    /// Clé `permissions` des réglages de Claude Code. ` *` final : la commande seule ou suivie
    /// d'arguments (<https://code.claude.com/docs/en/permissions>).
    fn settings(&self) -> serde_json::Value {
        let rules = |list: Vec<&str>| -> Vec<String> {
            list.into_iter()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                // `make *` et `make` disent la même chose : tous les arguments sont permis.
                .map(|c| c.trim_end_matches([' ', '*']))
                .filter(|c| !c.is_empty())
                .map(|c| format!("Bash({c} *)"))
                .collect()
        };
        let allow = GIT_ALLOWED
            .iter()
            .copied()
            .chain(self.commands.iter().map(String::as_str))
            .collect();
        serde_json::json!({
            "allow": rules(allow),
            "deny": rules(DENIED.to_vec()),
            "denyInsteadOfPrompting": self.unattended,
        })
    }
}

pub trait AgentAdapter: Send + Sync {
    /// Nom enregistré avec la session (`claude`, `aider`…).
    fn name(&self) -> &str;
    /// Programme à lancer, cherché dans le PATH.
    fn program(&self) -> &str;
    fn start_args(&self, ctx: &LaunchContext) -> Vec<String>;
    fn resume_args(&self, ctx: &LaunchContext) -> Vec<String>;
    /// `true` si l'agent signale son état par des hooks ; sinon, heuristique d'inactivité.
    fn reports_state(&self) -> bool;
    /// `true` si la consigne se tape dans le terminal une fois l'agent prêt (pas d'argument).
    fn types_prompt(&self) -> bool {
        false
    }
}

/// Claude Code en mode interactif, état lu par ses hooks.
pub struct ClaudeCode;

impl ClaudeCode {
    /// Réglages passés par `--settings` : chaque événement utile appelle la commande de hook.
    pub fn hook_settings(hook_command: &str) -> serde_json::Value {
        let hook =
            serde_json::json!([{ "hooks": [{ "type": "command", "command": hook_command }] }]);
        let tool_hook = serde_json::json!([{
            "matcher": "*",
            "hooks": [{ "type": "command", "command": hook_command }]
        }]);
        serde_json::json!({
            "hooks": {
                "UserPromptSubmit": hook,
                "Notification": hook,
                "Stop": hook,
                "PreToolUse": tool_hook,
                "PostToolUse": tool_hook,
            }
        })
    }

    fn settings(ctx: &LaunchContext) -> String {
        let mut settings = Self::hook_settings(ctx.hook_command);
        if let Some(p) = ctx.permissions {
            settings["permissions"] = p.settings();
        }
        settings.to_string()
    }
}

impl ClaudeCode {
    fn options(ctx: &LaunchContext) -> Vec<String> {
        let mut args = Vec::new();
        let mode = ctx.permissions.map(|p| p.mode.as_str());
        for (flag, value) in [
            ("--model", ctx.model),
            ("--effort", ctx.effort),
            ("--permission-mode", mode),
        ] {
            if let Some(v) = value.filter(|v| !v.trim().is_empty()) {
                args.extend([flag.to_owned(), v.to_owned()]);
            }
        }
        if ctx.roles {
            args.extend(["--agents".to_owned(), roles::builtin().to_string()]);
        }
        args
    }
}

impl AgentAdapter for ClaudeCode {
    fn name(&self) -> &str {
        "claude"
    }

    fn program(&self) -> &str {
        "claude"
    }

    fn start_args(&self, ctx: &LaunchContext) -> Vec<String> {
        let mut args = vec![
            "--session-id".into(),
            ctx.agent_session_id.into(),
            "--name".into(),
            ctx.title.into(),
            "--settings".into(),
            Self::settings(ctx),
        ];
        args.extend(Self::options(ctx));
        if let Some(prompt) = ctx.prompt.filter(|p| !p.trim().is_empty()) {
            args.push(prompt.into());
        }
        args
    }

    fn resume_args(&self, ctx: &LaunchContext) -> Vec<String> {
        let mut args = vec![
            "--resume".into(),
            ctx.agent_session_id.into(),
            "--settings".into(),
            Self::settings(ctx),
        ];
        args.extend(Self::options(ctx));
        args
    }

    fn reports_state(&self) -> bool {
        true
    }
}

/// N'importe quelle commande (Codex, Aider, bash…), relancée telle quelle à la reprise.
pub struct Generic {
    pub program: String,
    pub args: Vec<String>,
}

impl AgentAdapter for Generic {
    fn name(&self) -> &str {
        std::path::Path::new(&self.program)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.program)
    }

    fn program(&self) -> &str {
        &self.program
    }

    fn start_args(&self, _: &LaunchContext) -> Vec<String> {
        self.args.clone()
    }

    fn resume_args(&self, _: &LaunchContext) -> Vec<String> {
        self.args.clone()
    }

    fn reports_state(&self) -> bool {
        false
    }
}

/// État que signale un événement de hook de Claude Code, et ce qu'il faut afficher.
///
/// `None` : l'événement ne change rien (ex. `SessionStart`).
pub fn hook_transition(
    event: &str,
    message: Option<&str>,
) -> Option<(SessionState, Option<String>)> {
    match event {
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => Some((SessionState::Running, None)),
        "Notification" => Some((
            SessionState::WaitingForUser,
            Some(notification_notice(message)),
        )),
        "Stop" => Some((SessionState::WaitingForUser, Some(TURN_NOTICE.to_owned()))),
        _ => None,
    }
}

/// Annonce d'une fin de tour (hook `Stop`).
pub const TURN_NOTICE: &str = "A terminé son tour : à toi de répondre";
/// Début de l'annonce d'inactivité d'un agent sans hooks.
pub const IDLE_NOTICE: &str = "Aucune sortie";
/// Annonce d'une conversation reprise, qui attend une consigne sans rien faire.
pub const RESUME_NOTICE: &str = "Reprise : l'agent attend ta consigne";
/// Annonce d'une fiche passée à « faite » et commitée par l'agent, sans PR.
pub const FICHE_DONE_NOTICE: &str = "Fiche faite et commitée : ouvre la PR";
/// Annonce d'une question posée par Claude Code (outil `AskUserQuestion`).
pub const QUESTION_NOTICE: &str = "L'agent te pose une question dans son terminal";

/// Ce qu'affiche une notification de Claude Code. Une question (`AskUserQuestion`) passe par une
/// demande de permission : on l'annonce comme une question.
fn notification_notice(message: Option<&str>) -> String {
    match message {
        Some(m) if m.contains("AskUserQuestion") => QUESTION_NOTICE.to_owned(),
        Some(m) => m.to_owned(),
        None => "L'agent a besoin de toi".to_owned(),
    }
}

/// Notification d'inactivité de Claude Code (« Claude is waiting for your input ») : l'agent a
/// fini son tour depuis un moment, rien ne l'attend en particulier.
pub fn is_idle_notice(attention: &str) -> bool {
    attention == TURN_NOTICE
        || attention == RESUME_NOTICE
        || attention.starts_with(IDLE_NOTICE)
        || attention.contains("waiting for your input")
}

/// Met une chaîne entre apostrophes pour `sh` (les hooks sont lancés par un shell POSIX).
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(prompt: Option<&'a str>) -> LaunchContext<'a> {
        LaunchContext {
            session_id: "fix",
            agent_session_id: "11111111-2222-4333-8444-555555555555",
            title: "Corrige le bug",
            prompt,
            hook_command: "'/usr/bin/koudmend' hook fix",
            model: None,
            effort: None,
            permissions: None,
            roles: false,
        }
    }

    #[test]
    fn fiche_permissions_are_passed_to_claude() {
        let p = Permissions {
            mode: "acceptEdits".into(),
            commands: vec!["npm test".into(), " ".into()],
            unattended: true,
        };
        let mut c = ctx(None);
        c.permissions = Some(&p);
        for args in [ClaudeCode.start_args(&c), ClaudeCode.resume_args(&c)] {
            let at = args
                .iter()
                .position(|a| a == "--permission-mode")
                .expect("mode");
            assert_eq!(args[at + 1], "acceptEdits");
            let at = args
                .iter()
                .position(|a| a == "--settings")
                .expect("réglages");
            let s: serde_json::Value = serde_json::from_str(&args[at + 1]).expect("json");
            let has = |k: &str, rule: &str| {
                s["permissions"][k]
                    .as_array()
                    .is_some_and(|l| l.iter().any(|r| r == rule))
            };
            assert!(has("allow", "Bash(npm test *)") && has("allow", "Bash(git commit *)"));
            assert!(has("deny", "Bash(git push *)") && !has("allow", "Bash( *)"));
            assert_eq!(s["permissions"]["denyInsteadOfPrompting"], true);
            assert!(s["hooks"]["Stop"].is_array());
        }
    }

    #[test]
    fn claude_start_and_resume_arguments() {
        let start = ClaudeCode.start_args(&ctx(Some("Corrige le test")));
        assert_eq!(
            start[0..4],
            [
                "--session-id",
                "11111111-2222-4333-8444-555555555555",
                "--name",
                "Corrige le bug"
            ]
        );
        assert_eq!(start[4], "--settings");
        assert_eq!(start.last().map(String::as_str), Some("Corrige le test"));
        let settings: serde_json::Value = serde_json::from_str(&start[5]).expect("json");
        for event in [
            "Notification",
            "Stop",
            "PreToolUse",
            "PostToolUse",
            "UserPromptSubmit",
        ] {
            let command = &settings["hooks"][event][0]["hooks"][0]["command"];
            assert_eq!(command, "'/usr/bin/koudmend' hook fix", "{event}");
        }
        assert_eq!(settings["hooks"]["PreToolUse"][0]["matcher"], "*");

        assert_eq!(
            ClaudeCode.start_args(&ctx(Some("  "))).len(),
            6,
            "consigne vide ignorée"
        );
        let resume = ClaudeCode.resume_args(&ctx(None));
        assert_eq!(
            resume[0..2],
            ["--resume", "11111111-2222-4333-8444-555555555555"]
        );
        assert!(ClaudeCode.reports_state());
    }

    #[test]
    fn generic_agents() {
        let c = Catalog::builtin();
        let a = c.adapter("aider --model sonnet");
        assert_eq!((a.name(), a.program()), ("aider", "aider"));
        assert_eq!(a.start_args(&ctx(None)), ["--model", "sonnet"]);
        assert!(!a.reports_state());
        assert_eq!(c.adapter("claude").name(), "claude");
        assert_eq!(c.adapter("").name(), "claude");
        assert_eq!(c.adapter("/opt/bin/codex").name(), "codex");
    }

    #[test]
    fn claude_model_and_effort() {
        let mut c = ctx(None);
        c.model = Some("opus");
        c.effort = Some("high");
        let start = ClaudeCode.start_args(&c);
        assert_eq!(start[6..], ["--model", "opus", "--effort", "high"]);
        assert_eq!(
            ClaudeCode.resume_args(&c)[4..],
            ["--model", "opus", "--effort", "high"]
        );
    }

    #[test]
    fn claude_gets_the_roles() {
        let mut c = ctx(Some("Corrige le test"));
        c.roles = true;
        for args in [ClaudeCode.start_args(&c), ClaudeCode.resume_args(&c)] {
            let at = args.iter().position(|a| a == "--agents").expect("rôles");
            let roles: serde_json::Value = serde_json::from_str(&args[at + 1]).expect("json");
            assert!(roles["koudmen-testeur"]["prompt"].is_string());
        }
        let start = ClaudeCode.start_args(&c);
        assert_eq!(start.last().map(String::as_str), Some("Corrige le test"));
        // Les autres agents n'ont pas cette option.
        let gemini = Catalog::builtin().adapter("gemini");
        assert!(!gemini.start_args(&c).iter().any(|a| a == "--agents"));
    }

    #[test]
    fn hook_events_drive_the_state() {
        assert_eq!(
            hook_transition("UserPromptSubmit", None),
            Some((SessionState::Running, None))
        );
        assert_eq!(
            hook_transition("PostToolUse", None),
            Some((SessionState::Running, None))
        );
        let (state, why) = hook_transition(
            "Notification",
            Some("Claude needs your permission to use Bash"),
        )
        .expect("transition");
        assert_eq!(state, SessionState::WaitingForUser);
        assert_eq!(
            why.as_deref(),
            Some("Claude needs your permission to use Bash")
        );
        assert_eq!(
            hook_transition("Stop", None).map(|t| t.0),
            Some(SessionState::WaitingForUser)
        );
        assert_eq!(hook_transition("SessionStart", None), None);
        assert_eq!(
            hook_transition(
                "Notification",
                Some("Claude needs your permission to use AskUserQuestion")
            )
            .and_then(|t| t.1)
            .as_deref(),
            Some(QUESTION_NOTICE)
        );
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("/a b/koudmend"), "'/a b/koudmend'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }
}

/// Conversation lue dans un transcript de Claude Code (JSONL) : tes messages, ses réponses, ses
/// appels d'outils (nom et argument principal). Seules les lignes `user` et `assistant` sont lues.
pub fn transcript_messages(jsonl: &str) -> Vec<koudmen_proto::ChatMessage> {
    use koudmen_proto::ChatMessage;
    let mut out: Vec<ChatMessage> = Vec::new();
    for line in jsonl.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let role = v["type"].as_str().unwrap_or_default();
        if !matches!(role, "user" | "assistant")
            || v["isMeta"].as_bool() == Some(true)
            || v["isSidechain"].as_bool() == Some(true)
        {
            continue;
        }
        let push = |out: &mut Vec<ChatMessage>, role: &str, text: String| {
            let text = text.trim().to_owned();
            // Rapport d'un sous-agent, remis à l'agent comme un message de l'utilisateur.
            let report = role == "user" && text.starts_with("<agent-message ");
            if !text.is_empty() && !report {
                out.push(ChatMessage {
                    role: role.to_owned(),
                    text,
                });
            }
        };
        match &v["message"]["content"] {
            serde_json::Value::String(text) => push(&mut out, role, text.clone()),
            serde_json::Value::Array(blocks) => {
                for b in blocks {
                    match b["type"].as_str() {
                        Some("text") => {
                            push(&mut out, role, b["text"].as_str().unwrap_or("").into())
                        }
                        Some("tool_use") => {
                            let input = &b["input"];
                            let arg = ["command", "file_path", "pattern", "url", "description"]
                                .iter()
                                .find_map(|k| input[*k].as_str())
                                .unwrap_or("");
                            let name = b["name"].as_str().unwrap_or("outil");
                            push(&mut out, "tool", format!("{name} {arg}"));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Adresses locales (serveur de dev de l'agent) dans une sortie de terminal.
pub fn local_urls(screen: &str) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    for word in screen.split(|c: char| c.is_whitespace() || "\"'<>()[]".contains(c)) {
        let Some(start) = word.find("http://").or_else(|| word.find("https://")) else {
            continue;
        };
        let url = word[start..].trim_end_matches(['.', ',', ';', ':']);
        let host = url.split("://").nth(1).unwrap_or("");
        let local = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"]
            .iter()
            .any(|h| {
                host == *h
                    || host.starts_with(&format!("{h}:"))
                    || host.starts_with(&format!("{h}/"))
            });
        if local && !urls.iter().any(|u| u == url) {
            urls.push(url.replace("0.0.0.0", "localhost"));
        }
    }
    urls
}

/// Additionne les tokens d'un transcript de Claude Code (JSONL). Un même message apparaît sur
/// plusieurs lignes (un bloc de contenu par ligne) : on garde la dernière par identifiant.
pub fn transcript_usage(jsonl: &str) -> koudmen_proto::Usage {
    let mut by_id: std::collections::HashMap<String, koudmen_proto::Usage> = Default::default();
    for line in jsonl.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(m) = v.get("message").filter(|m| m.get("usage").is_some()) else {
            continue;
        };
        let u = &m["usage"];
        let n = |k: &str| u.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
        let id = m
            .get("id")
            .and_then(|i| i.as_str())
            .map_or_else(|| format!("ligne-{}", by_id.len()), str::to_owned);
        by_id.insert(
            id,
            koudmen_proto::Usage {
                input: n("input_tokens"),
                output: n("output_tokens"),
                cache_read: n("cache_read_input_tokens"),
                cache_write: n("cache_creation_input_tokens"),
            },
        );
    }
    by_id
        .values()
        .fold(koudmen_proto::Usage::default(), |a, u| {
            koudmen_proto::Usage {
                input: a.input + u.input,
                output: a.output + u.output,
                cache_read: a.cache_read + u.cache_read,
                cache_write: a.cache_write + u.cache_write,
            }
        })
}

/// Retire les séquences d'échappement ANSI (couleurs, déplacements) d'une sortie de terminal.
pub fn strip_ansi(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI : jusqu'à la lettre finale. Un déplacement horizontal devient une espace.
            Some('[') => {
                for f in chars.by_ref() {
                    if f.is_ascii_alphabetic() || f == '~' {
                        if f == 'G' || f == 'C' {
                            out.push(' ');
                        }
                        break;
                    }
                }
            }
            // OSC : jusqu'à BEL ou ESC \.
            Some(']') => {
                while let Some(f) = chars.next() {
                    if f == '\x07' || (f == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Question de confiance de Claude Code sur un dossier jamais ouvert : elle bloque l'agent tant
/// que personne n'y répond (une fois par dépôt).
/// Annonce d'une question de confiance (voir [`trust_prompt`]).
pub const TRUST_NOTICE: &str =
    "L'agent demande si tu fais confiance à ce dossier (une fois par dépôt)";
/// Annonce d'un dialogue à choix (voir [`pending_choice`]).
pub const CHOICE_NOTICE: &str = "L'agent attend un choix dans son terminal";

/// L'annonce d'attente est celle d'un dialogue à choix : un message tapé (texte puis Entrée) y
/// validerait l'option par défaut, « No, exit » pour la confiance de Claude Code.
///
/// Une demande de permission de Claude Code (« Claude needs your permission… ») est aussi un
/// dialogue : Entrée y accepterait l'outil. Une question (`QUESTION_NOTICE`) accepte une réponse.
pub fn is_dialog_notice(attention: &str) -> bool {
    attention == TRUST_NOTICE
        || attention == CHOICE_NOTICE
        || attention.starts_with("Claude needs your permission")
}

pub fn trust_prompt(screen: &str) -> Option<String> {
    let l = compact(screen);
    [
        "doyoutrust",
        "oneyoutrust",
        "trustthisfolder",
        "trustthisrepository",
    ]
    .iter()
    .any(|k| l.contains(k))
    .then(|| TRUST_NOTICE.to_owned())
}

/// Dialogue qui attend un choix : il bloque l'agent, quel qu'il soit (nouveauté annoncée, réglage
/// proposé, méthode de connexion…), sans passer par un hook. Claude Code : « enter to confirm ·
/// esc to cancel » ; Gemini CLI : « (Use Enter to select) ».
pub fn pending_choice(screen: &str) -> Option<String> {
    let l = compact(screen);
    // Plugin de langage proposé par Claude Code : l'agent continue, et l'encart s'en va seul.
    if l.contains("lsprecommendations") {
        return None;
    }
    ["entertoconfirm", "useentertoselect"]
        .iter()
        .any(|k| l.contains(k))
        .then(|| CHOICE_NOTICE.to_owned())
}

/// Texte en minuscules sans blancs : Claude Code remplace parfois les espaces par des
/// déplacements du curseur, qui n'en laissent pas toujours une.
fn compact(screen: &str) -> String {
    screen
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Annonce de limite d'usage de l'abonnement dans la sortie de Claude Code, s'il y en a une.
pub fn quota_notice(screen: &str) -> Option<String> {
    screen
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .find(|l| {
            let l = l.to_lowercase();
            l.contains("usage limit")
                || (l.contains("hit your") && l.contains("limit"))
                || l.contains("approaching") && (l.contains("limit") || l.contains("usage"))
        })
        .map(|l| {
            let l = l.trim_start_matches(|c: char| !c.is_alphanumeric());
            format!("Quota de l'abonnement : {l}")
        })
}

/// Une annonce de quota qui prévient seulement (« Approaching usage limit ») : l'agent continue.
pub fn is_quota_warning(notice: &str) -> bool {
    notice.to_lowercase().contains("approaching")
}

/// Jour de reprise annoncé avec l'heure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetDay {
    /// Prochaine occurrence de l'heure.
    Next,
    /// Jour de la semaine, 0 = lundi.
    Weekday(u32),
    /// Mois (1 à 12) et jour.
    Date(u32, u32),
}

/// Heure de reprise annoncée par l'agent (« resets 5:30pm », « resets Dec 24 at 3pm »), dans le
/// fuseau de la machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reset {
    pub day: ResetDay,
    pub hour: u32,
    pub minute: u32,
}

/// Lit l'heure de reprise dans une annonce de limite d'usage.
pub fn quota_reset(notice: &str) -> Option<Reset> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    let l = notice.to_lowercase();
    let rest = &l[l.find("reset")?..];
    let mut words = rest
        .split(|c: char| c.is_whitespace() || c == ',' || c == '(')
        .filter(|w| !w.is_empty())
        .skip(1)
        .peekable();
    let mut day = ResetDay::Next;
    while let Some(w) = words.next() {
        let at = |list: &[&str]| w.get(..3).and_then(|p| list.iter().position(|m| *m == p));
        if let Some(i) = at(&DAYS) {
            day = ResetDay::Weekday(i as u32);
        } else if let Some(m) = at(&MONTHS) {
            let d = words.next()?.parse().ok()?;
            day = ResetDay::Date(m as u32 + 1, d);
        } else if w.starts_with(|c: char| c.is_ascii_digit()) {
            let digits = w.trim_end_matches(|c: char| c.is_alphabetic() || c == '.');
            let suffix = match &w[digits.len()..] {
                "" => words.peek().copied().unwrap_or(""),
                s => s,
            };
            let (h, m) = digits.split_once([':', 'h']).unwrap_or((digits, "0"));
            let (h, minute): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
            let hour = match suffix.get(..2) {
                Some("am") => h % 12,
                Some("pm") => h % 12 + 12,
                _ => h,
            };
            return (hour < 24 && minute < 60).then_some(Reset { day, hour, minute });
        }
    }
    None
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    #[test]
    fn conversation_and_local_urls() {
        let jsonl = r#"{"type":"api-request-route","credential":"secret"}
{"type":"user","message":{"role":"user","content":"Ajoute un test"}}
{"type":"user","isMeta":true,"message":{"role":"user","content":"caveat"}}
{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Je regarde."},{"type":"tool_use","name":"Bash","input":{"command":"cargo test"}}]}}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]}}
{"type":"user","message":{"role":"user","content":"<agent-message from=\"koudmen-debogueur\">Rapport</agent-message>"}}"#;
        let m = transcript_messages(jsonl);
        let got: Vec<_> = m
            .iter()
            .map(|m| (m.role.as_str(), m.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("user", "Ajoute un test"),
                ("assistant", "Je regarde."),
                ("tool", "Bash cargo test")
            ]
        );
        assert!(!m.iter().any(|m| m.text.contains("secret")));

        let out = "  ➜  Local:   http://localhost:5173/\n  serveur sur http://0.0.0.0:8000. voir https://docs.rs/x";
        assert_eq!(
            local_urls(out),
            ["http://localhost:5173/", "http://localhost:8000"]
        );
        assert!(local_urls("http://localhost.evil.com/x").is_empty());
    }

    #[test]
    fn transcript_usage_deduplicates_messages() {
        let jsonl = r#"{"type":"user","message":{"role":"user","content":"x"}}
{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":10,"output_tokens":1,"cache_read_input_tokens":100}}}
{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100}}}
{"type":"assistant","message":{"id":"m2","usage":{"input_tokens":3,"output_tokens":7,"cache_creation_input_tokens":40}}}
pas du json"#;
        let u = transcript_usage(jsonl);
        assert_eq!(
            (u.input, u.output, u.cache_read, u.cache_write),
            (13, 12, 100, 40)
        );
        assert_eq!(u.total(), 165);
    }

    #[test]
    fn quota_reset_times() {
        let r = |s: &str| quota_reset(s).map(|r| (r.day, r.hour, r.minute));
        use ResetDay::*;
        assert_eq!(
            r("You've hit your limit · resets 7pm (America/Chicago)"),
            Some((Next, 19, 0))
        );
        assert_eq!(r("limit resets 5:30 pm"), Some((Next, 17, 30)));
        assert_eq!(r("resets 12am"), Some((Next, 0, 0)));
        assert_eq!(r("resets at 14:05"), Some((Next, 14, 5)));
        assert_eq!(r("resets Dec 24 at 3pm"), Some((Date(12, 24), 15, 0)));
        assert_eq!(r("resets Mon 9:00am"), Some((Weekday(0), 9, 0)));
        assert_eq!(r("You've hit your 5-hour limit"), None);
        assert_eq!(r("resets soon"), None);
        assert!(is_quota_warning(
            "Approaching usage limit · resets at 5:30pm"
        ));
    }

    #[test]
    fn quota_messages_are_spotted() {
        let raw = b"\x1b[3G\x1b[38;2;255;0;0m\xe2\x8e\xbf\x1b[6GYou've\x1b[13Ghit\x1b[17Gyour\x1b[22G5-hour\x1b[29Glimit\x1b[0m\r\n";
        let screen = strip_ansi(raw);
        assert!(
            screen.contains("You've hit your 5-hour limit"),
            "{screen:?}"
        );
        assert_eq!(
            quota_notice(&screen).as_deref(),
            Some("Quota de l'abonnement : You've hit your 5-hour limit")
        );
        assert!(quota_notice("⚠ Usage limit reached · limit resets 5:30pm").is_some());
        assert!(quota_notice("Approaching usage limit · resets at 5:30pm").is_some());
        assert_eq!(quota_notice("Read src/limit.rs\nTout va bien"), None);
        assert_eq!(strip_ansi(b"\x1b]0;titre\x07ok"), "ok");
        assert!(
            trust_prompt("Quick safety check: Is this a project you created or one you trust?")
                .is_some()
        );
        assert!(trust_prompt("Do you trust the files in this folder?").is_some());
        assert_eq!(trust_prompt("Read src/trust.rs"), None);
        assert!(trust_prompt("Do you trust this folder?").is_some_and(|n| is_dialog_notice(&n)));
        assert!(pending_choice("enter to confirm").is_some_and(|n| is_dialog_notice(&n)));
        assert!(!is_dialog_notice("A terminé son tour : à toi de répondre"));
        assert!(is_dialog_notice("Claude needs your permission to use Bash"));
        assert!(!is_dialog_notice(QUESTION_NOTICE));
        assert!(is_idle_notice("Claude is waiting for your input"));
        assert!(is_idle_notice(TURN_NOTICE));
        assert!(is_idle_notice(RESUME_NOTICE));
        assert!(!is_idle_notice("Claude needs your permission to use Bash"));
        // Claude Code 2.1.353, tel que relevé dans le PTY (espaces perdues).
        assert!(trust_prompt("Trustthisrepository?\n/home/u/repo").is_some());
        assert!(
            pending_choice("❯ 1. Yes, try it\n  2. Not now\nentertoconfirm·esctocancel").is_some()
        );
        assert!(pending_choice("enter to confirm · esc to cancel").is_some());
        assert_eq!(pending_choice("Press enter to continue"), None);
        // Claude Code 2.1.356, pendant que l'agent travaille.
        let lsp = "Install this LSP plugin?\n❯ 1. Not now\n4. Disable all LSP recommendations\n\
                   Enter to confirm · Esc to cancel";
        assert_eq!(pending_choice(lsp), None);
        // Gemini CLI 0.74.1, choix de la méthode de connexion.
        assert!(
            pending_choice(
                "│   ● 1. Sign in with Google                │\n│   (Use Enter to select)   │"
            )
            .is_some()
        );
    }
}
