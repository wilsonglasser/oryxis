//! Fields the person adds to their hosts (issue #321): a datacenter, a
//! management link, a renewal date.
//!
//! The DEFINITION (name, type, list options) is a record of its own,
//! made once in Settings. A host holds only values, each pointing at its
//! definition by id, so renaming a field touches no host.

use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use uuid::Uuid;

/// What a field holds. Written as its code (`text`, `list`, ...), and a
/// code this build does not know is kept as it came and shown as text: a
/// type added later is then no reason to stop an older peer from syncing.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(from = "String", into = "String")]
pub enum CustomFieldKind {
    #[default]
    Text,
    Multiline,
    Link,
    /// One of the definition's `options`.
    List,
    /// `YYYY-MM-DD`, the way the app writes dates.
    Date,
    /// Stored encrypted, apart from the host's other values.
    Secret,
    Other(String),
}

impl CustomFieldKind {
    /// Every type this build offers, in picker order.
    pub const ALL: [Self; 6] = [
        Self::Text,
        Self::Multiline,
        Self::Link,
        Self::List,
        Self::Date,
        Self::Secret,
    ];

    pub fn code(&self) -> &str {
        match self {
            Self::Text => "text",
            Self::Multiline => "multiline",
            Self::Link => "link",
            Self::List => "list",
            Self::Date => "date",
            Self::Secret => "secret",
            Self::Other(code) => code,
        }
    }
}

impl From<String> for CustomFieldKind {
    fn from(code: String) -> Self {
        Self::ALL
            .into_iter()
            .find(|k| k.code() == code)
            .unwrap_or(Self::Other(code))
    }
}

impl From<CustomFieldKind> for String {
    fn from(kind: CustomFieldKind) -> Self {
        kind.code().to_string()
    }
}

/// A field's definition.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CustomField {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub kind: CustomFieldKind,
    /// The choices of a [`CustomFieldKind::List`]. Kept when the type
    /// changes, so switching back finds them.
    #[serde(default)]
    pub options: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl CustomField {
    pub fn new(name: impl Into<String>, kind: CustomFieldKind) -> Self {
        let now = chrono::Utc::now();
        let name = name.into();
        Self {
            id: Self::shared_id(&name, &kind),
            name,
            kind,
            options: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }

    pub fn is_secret(&self) -> bool {
        self.kind == CustomFieldKind::Secret
    }

    /// The id two devices agree on without talking: "Datacenter" made on
    /// both before they sync is one field, not two of the same name.
    pub fn shared_id(name: &str, kind: &CustomFieldKind) -> Uuid {
        let digest = sha2::Sha256::digest(format!(
            "oryxis custom field\n{}\n{}",
            kind.code(),
            name.trim().to_lowercase()
        ));
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        uuid::Builder::from_custom_bytes(bytes).into_uuid()
    }
}

/// One field's value on one host. A secret's `value` is always empty
/// here: the entry says the host has the field, and the secret itself is
/// in the vault's encrypted storage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomFieldValue {
    pub field_id: Uuid,
    #[serde(default)]
    pub value: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_this_build_does_not_know_survives_a_round_trip() {
        let json = r#""checkbox""#;
        let kind: CustomFieldKind = serde_json::from_str(json).unwrap();
        assert_eq!(kind, CustomFieldKind::Other("checkbox".into()));
        assert_eq!(serde_json::to_string(&kind).unwrap(), json);
        for kind in CustomFieldKind::ALL {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(serde_json::from_str::<CustomFieldKind>(&json).unwrap(), kind);
        }
    }

    #[test]
    fn two_devices_making_the_same_field_get_one_id() {
        let a = CustomField::new("Datacenter", CustomFieldKind::List);
        let b = CustomField::new(" datacenter ", CustomFieldKind::List);
        assert_eq!(a.id, b.id);
        // Another type is another field: its values mean something else.
        assert_ne!(a.id, CustomField::new("Datacenter", CustomFieldKind::Secret).id);
        assert_ne!(a.id, CustomField::new("Rack", CustomFieldKind::List).id);
    }

    /// Synced and exported data depend on this value: it can never change.
    #[test]
    fn the_shared_id_is_pinned() {
        assert_eq!(
            CustomField::shared_id("Datacenter", &CustomFieldKind::List).to_string(),
            "40e4df31-9564-8cd4-b001-c66d31298a89"
        );
    }
}
