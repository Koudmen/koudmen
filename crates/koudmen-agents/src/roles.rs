//! Rôles spécialisés donnés à Claude Code (`roles.toml`), passés par `--agents` : ils valent pour
//! la session seulement, et marchent dans le bac à sable sans fichier à monter.

const BUILTIN: &str = include_str!("roles.toml");

/// Rôles intégrés, au format JSON attendu par `--agents`.
pub fn builtin() -> serde_json::Value {
    // Fichier du dépôt, vérifié par les tests : ne peut pas échouer en production.
    toml::from_str(BUILTIN).unwrap_or_else(|e| panic!("roles.toml intégré : {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_roles_are_complete() {
        let roles = builtin();
        let roles = roles.as_object().expect("objet");
        assert_eq!(roles.len(), 4);
        for (name, role) in roles {
            assert!(name.starts_with("koudmen-"), "{name}");
            for field in ["description", "prompt"] {
                let text = role[field].as_str().unwrap_or("");
                assert!(!text.trim().is_empty(), "{name} : {field}");
            }
        }
    }

    #[test]
    fn only_the_tester_can_edit_files() {
        for (name, role) in builtin().as_object().expect("objet") {
            let tools = role["tools"].as_array();
            let edits = tools.is_none_or(|t| t.iter().any(|t| t == "Edit" || t == "Write"));
            assert_eq!(edits, name == "koudmen-testeur", "{name}");
        }
    }
}
