//! State of the person's own host fields (issue #321): the Settings
//! dialog that defines them, and a host's values in the editor.

use oryxis_core::models::CustomFieldKind;
use uuid::Uuid;

use super::SecretInput;

/// Settings > Connection's "Custom fields" dialog. The fields on its
/// right are the selected definition's; an edit is saved as it is made,
/// a new field when Create is pressed.
#[derive(Debug, Clone, Default)]
pub(crate) struct CustomFieldsUi {
    pub open: bool,
    /// The definition being edited, `None` = a new one.
    pub selected: Option<Uuid>,
    pub name: String,
    pub kind: CustomFieldKind,
    pub options: Vec<String>,
    pub option_input: String,
    pub error: Option<String>,
    pub confirm_delete: bool,
}

/// One field of the host in the editor.
#[derive(Debug, Clone)]
pub(crate) struct HostField {
    pub field_id: Uuid,
    /// The value as text, whatever the type; always empty on a secret.
    pub value: String,
    pub secret: SecretInput,
    pub secret_visible: bool,
    /// The vault holds a secret for it on this device.
    pub has_secret: bool,
    /// The saved host lists it with nothing to show: a secret, which
    /// this device may not have the value of (a host synced without its
    /// passwords), or a field whose definition has not arrived. It stays
    /// listed until it is edited or taken off.
    pub listed_blank: bool,
}

impl HostField {
    pub fn new(field_id: Uuid) -> Self {
        Self {
            field_id,
            value: String::new(),
            secret: SecretInput::default(),
            secret_visible: false,
            has_secret: false,
            listed_blank: false,
        }
    }

    /// The field as the saved host has it.
    pub fn saved(v: &oryxis_core::models::CustomFieldValue, has_secret: bool) -> Self {
        Self {
            value: v.value.clone(),
            has_secret,
            listed_blank: v.value.is_empty(),
            ..Self::new(v.field_id)
        }
    }

    /// Whether the host keeps the field when it is saved. A field left
    /// blank is a field the host does not have.
    pub fn kept(&self) -> bool {
        match self.secret.resolve() {
            Some(typed) => !typed.is_empty(),
            None => !self.value.trim().is_empty() || self.listed_blank,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oryxis_core::models::CustomFieldValue;

    fn saved(value: &str) -> HostField {
        HostField::saved(&CustomFieldValue { field_id: Uuid::nil(), value: value.into() }, false)
    }

    #[test]
    fn a_blank_field_is_not_saved_but_an_unseen_secret_is_kept() {
        // Added and left empty, or emptied: the host does not have it.
        assert!(!HostField::new(Uuid::nil()).kept());
        let mut f = saved("GRU2");
        assert!(f.kept());
        f.value = "  ".into();
        assert!(!f.kept());

        // A secret synced without its value stays until edited to empty.
        let mut f = saved("");
        assert!(f.kept());
        f.secret.set("1234".into());
        assert!(f.kept());
        f.secret.set(String::new());
        assert!(!f.kept());
    }
}
