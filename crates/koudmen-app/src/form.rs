//! Formulaires simples (nouvelle session, ajout de projet) : champs texte édités au clavier.

/// Ce qu'une touche fait dans un formulaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Insert(String),
    Backspace,
    /// Supprime le mot précédent (Alt/Ctrl+Retour arrière).
    DeleteWord,
    Next,
    Prev,
    /// Change le choix (projet) : -1 ou +1.
    Cycle(i32),
}

#[derive(Debug, Clone)]
pub struct Field {
    pub label: &'static str,
    pub value: String,
    pub placeholder: String,
    pub required: bool,
}

impl Field {
    pub fn new(label: &'static str, placeholder: impl Into<String>, required: bool) -> Self {
        Self {
            label,
            value: String::new(),
            placeholder: placeholder.into(),
            required,
        }
    }

    pub fn with_value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormKind {
    NewSession,
    AddProject,
    /// Nouveau projet depuis un dossier de besoins et de maquettes (mode projet).
    NewProject,
    /// Message libre au worker.
    Message,
    /// Commentaire sur une ligne du diff, renvoyé au worker.
    Comment,
    /// Nouvel objectif, découpé par l'orchestrateur.
    Goal,
    /// Tâche ajoutée à la main à un objectif.
    Task,
    /// Agent, modèle et effort d'une session en cours.
    SwitchAgent,
    /// Corrections demandées au bureau sur un jalon (mode pilote).
    Correct,
    /// Décision sur une fiche en attente (mode pilote).
    Answer,
    /// Machine distante (destination SSH).
    AddHost,
}

#[derive(Debug, Clone)]
pub struct Form {
    pub kind: FormKind,
    pub fields: Vec<Field>,
    pub focused: usize,
    /// Indice du projet choisi (nouvelle session).
    pub choice: usize,
    pub choices: usize,
    pub error: Option<String>,
    pub busy: bool,
}

impl Form {
    pub fn new(kind: FormKind, fields: Vec<Field>, choice: usize, choices: usize) -> Self {
        Self {
            kind,
            fields,
            focused: 0,
            choice,
            choices,
            error: None,
            busy: false,
        }
    }

    pub fn edit(&mut self, edit: Edit) {
        let n = self.fields.len().max(1);
        let value = &mut self.fields[self.focused.min(n - 1)].value;
        match edit {
            Edit::Insert(text) => value.push_str(&text.replace(['\r', '\n'], " ")),
            Edit::Backspace => {
                value.pop();
            }
            Edit::DeleteWord => {
                let trimmed = value.trim_end().len();
                let cut = value[..trimmed].rfind(' ').map_or(0, |i| i + 1);
                value.truncate(cut);
            }
            Edit::Next => self.focused = (self.focused + 1) % n,
            Edit::Prev => self.focused = (self.focused + n - 1) % n,
            Edit::Cycle(step) if self.choices > 0 => {
                let c = self.choices as i32;
                self.choice = ((self.choice as i32 + step).rem_euclid(c)) as usize;
            }
            Edit::Cycle(_) => {}
        }
        self.error = None;
    }

    /// Valeur d'un champ, sans espaces autour.
    pub fn value(&self, i: usize) -> &str {
        self.fields.get(i).map_or("", |f| f.value.trim())
    }

    /// Premier champ obligatoire vide, s'il y en a un.
    pub fn missing(&self) -> Option<&'static str> {
        self.fields
            .iter()
            .find(|f| f.required && f.value.trim().is_empty())
            .map(|f| f.label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> Form {
        Form::new(
            FormKind::NewSession,
            vec![
                Field::new("Titre", "", true),
                Field::new("Consigne", "facultative", false),
            ],
            0,
            3,
        )
    }

    #[test]
    fn typing_and_navigation() {
        let mut f = form();
        assert_eq!(f.missing(), Some("Titre"));
        f.edit(Edit::Insert("Corrige le".into()));
        f.edit(Edit::Insert(" bug\n".into()));
        assert_eq!(f.value(0), "Corrige le bug");
        f.edit(Edit::DeleteWord);
        assert_eq!(f.fields[0].value, "Corrige le ");
        f.edit(Edit::Backspace);
        assert_eq!(f.fields[0].value, "Corrige le");
        assert_eq!(f.missing(), None, "consigne facultative");
        f.edit(Edit::Next);
        f.edit(Edit::Insert("x".into()));
        assert_eq!(f.value(1), "x");
        f.edit(Edit::Next);
        assert_eq!(f.focused, 0, "on boucle");
        f.edit(Edit::Prev);
        assert_eq!(f.focused, 1);
    }

    #[test]
    fn cycling_choices_wraps() {
        let mut f = form();
        f.edit(Edit::Cycle(-1));
        assert_eq!(f.choice, 2);
        f.edit(Edit::Cycle(1));
        assert_eq!(f.choice, 0);
        f.error = Some("x".into());
        f.edit(Edit::Backspace);
        assert_eq!(f.error, None, "taper efface l'erreur");
    }
}
