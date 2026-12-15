// The legacy packages_enabled flag and feature access level are independent in CE.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub(crate) enum Level {
    Disabled,
    Private,
    #[default]
    Enabled,
    Public,
}

impl Level {
    pub(crate) fn legacy(enabled: bool, visibility: &str) -> Self {
        if !enabled {
            Self::Disabled
        } else if visibility == "public" {
            Self::Public
        } else {
            Self::Private
        }
    }
    pub(crate) fn exported(value: i64) -> Option<Self> {
        match value {
            0 => Some(Self::Disabled),
            10 => Some(Self::Private),
            20 => Some(Self::Enabled),
            30 => Some(Self::Public),
            _ => None,
        }
    }
}
