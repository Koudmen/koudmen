//! Catalogue des agents : `agents.toml` intégré, complété par `<data_dir>/agents.toml`.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::{AgentAdapter, ClaudeCode, Generic, LaunchContext};

const BUILTIN: &str = include_str!("agents.toml");

/// Description d'un agent (une table de `agents.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct AgentSpec {
    pub name: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub prompt: Option<Vec<String>>,
    #[serde(default)]
    pub model: Vec<String>,
    #[serde(default)]
    pub effort: Vec<String>,
    #[serde(default)]
    pub resume: Option<Vec<String>>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub verified: bool,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    agents: BTreeMap<String, AgentSpec>,
}

impl Catalog {
    pub fn builtin() -> Self {
        // Fichier du dépôt, vérifié par les tests : ne peut pas échouer en production.
        Self::parse(BUILTIN).unwrap_or_else(|e| panic!("agents.toml intégré : {e}"))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let agents = toml::from_str(text).map_err(|e| e.to_string())?;
        Ok(Self { agents })
    }

    /// Catalogue intégré, complété (ou remplacé agent par agent) par le fichier de l'utilisateur.
    pub fn load(user_file: Option<&Path>) -> Result<Self, String> {
        let mut catalog = Self::builtin();
        if let Some(path) = user_file.filter(|p| p.exists()) {
            let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let user = Self::parse(&text).map_err(|e| format!("{} : {e}", path.display()))?;
            catalog.agents.extend(user.agents);
        }
        Ok(catalog)
    }

    pub fn get(&self, id: &str) -> Option<&AgentSpec> {
        self.agents.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &AgentSpec)> {
        self.agents.iter()
    }

    /// Adaptateur d'un agent : `claude` (ou vide) → Claude Code ; un identifiant du catalogue →
    /// sa description ; autre chose → la commande telle quelle.
    pub fn adapter(&self, agent: &str) -> Box<dyn AgentAdapter> {
        match agent {
            "" | "claude" => Box::new(ClaudeCode),
            id => match self.agents.get(id) {
                Some(spec) => Box::new(Declared {
                    id: id.to_owned(),
                    spec: spec.clone(),
                }),
                None => {
                    let mut words = id.split_whitespace().map(str::to_owned);
                    Box::new(Generic {
                        program: words.next().unwrap_or_default(),
                        args: words.collect(),
                    })
                }
            },
        }
    }
}

/// Agent décrit dans le catalogue, suivi par l'heuristique d'inactivité.
pub struct Declared {
    id: String,
    spec: AgentSpec,
}

fn fill(template: &[String], value: Option<&str>) -> Vec<String> {
    match value.filter(|v| !v.trim().is_empty()) {
        Some(v) => template.iter().map(|a| a.replace("{}", v)).collect(),
        None => Vec::new(),
    }
}

impl Declared {
    fn options(&self, ctx: &LaunchContext) -> Vec<String> {
        let mut args = fill(&self.spec.model, ctx.model);
        args.extend(fill(&self.spec.effort, ctx.effort));
        args
    }
}

impl AgentAdapter for Declared {
    fn name(&self) -> &str {
        &self.id
    }

    fn program(&self) -> &str {
        &self.spec.program
    }

    fn start_args(&self, ctx: &LaunchContext) -> Vec<String> {
        let mut args = self.spec.args.clone();
        args.extend(self.options(ctx));
        if let Some(prompt) = &self.spec.prompt {
            args.extend(fill(prompt, ctx.prompt));
        }
        args
    }

    fn resume_args(&self, ctx: &LaunchContext) -> Vec<String> {
        let mut args = self
            .spec
            .resume
            .clone()
            .unwrap_or_else(|| self.spec.args.clone());
        args.extend(self.options(ctx));
        args
    }

    fn reports_state(&self) -> bool {
        false
    }

    fn types_prompt(&self) -> bool {
        self.spec.prompt.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(prompt: Option<&'a str>, model: Option<&'a str>) -> LaunchContext<'a> {
        LaunchContext {
            session_id: "s",
            agent_session_id: "",
            title: "t",
            prompt,
            hook_command: "",
            model,
            effort: None,
            permissions: None,
            roles: false,
        }
    }

    #[test]
    fn builtin_catalog_parses_and_is_complete() {
        let c = Catalog::builtin();
        for (id, spec) in c.iter() {
            assert!(!spec.name.is_empty() && !spec.program.is_empty(), "{id}");
        }
        assert!(c.iter().count() >= 10);
    }

    #[test]
    fn declared_agents_compose_their_command_line() {
        let c = Catalog::builtin();
        let gemini = c.adapter("gemini");
        assert_eq!(gemini.program(), "gemini");
        assert_eq!(
            gemini.start_args(&ctx(Some("Corrige"), Some("gemini-2.5-pro"))),
            ["-m", "gemini-2.5-pro", "-i", "Corrige"]
        );
        assert_eq!(gemini.resume_args(&ctx(None, None)), ["-r", "latest"]);
        assert!(!gemini.types_prompt());
        let aider = c.adapter("aider");
        assert!(aider.types_prompt());
        assert_eq!(
            aider.start_args(&ctx(Some("x"), None)),
            Vec::<String>::new()
        );
        let codex = c.adapter("codex");
        let mut e = ctx(None, None);
        e.effort = Some("high");
        assert_eq!(codex.start_args(&e), ["-c", "model_reasoning_effort=high"]);
        assert_eq!(c.adapter("claude").name(), "claude");
        assert_eq!(c.adapter("bash -l").program(), "bash");
    }

    #[test]
    fn user_file_adds_and_overrides() {
        let dir = std::env::temp_dir().join(format!("koudmen-agents-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dossier");
        let file = dir.join("agents.toml");
        std::fs::write(
            &file,
            "[maison]\nname = \"Maison\"\nprogram = \"mon-agent\"\n\n[aider]\nname = \"Aider\"\nprogram = \"aider\"\nargs = [\"--no-git\"]\n",
        )
        .expect("écriture");
        let c = Catalog::load(Some(&file)).expect("catalogue");
        assert_eq!(c.adapter("maison").program(), "mon-agent");
        assert_eq!(
            c.adapter("aider").start_args(&ctx(None, None)),
            ["--no-git"]
        );
        assert!(c.get("gemini").is_some());
        std::fs::write(&file, "[x]\nprogram = 3\n").expect("écriture");
        assert!(Catalog::load(Some(&file)).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
