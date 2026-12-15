use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Position {
    pub base_sha: String,
    pub start_sha: String,
    pub head_sha: String,
    pub old_path: String,
    pub new_path: String,
    pub position_type: String,
    pub old_line: Option<i32>,
    pub new_line: Option<i32>,
}

impl Position {
    pub fn on_file(&self) -> bool {
        self.position_type == "file"
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.position_type == "text" || self.on_file(),
            "only text and file diff positions are supported"
        );
        for sha in [&self.base_sha, &self.start_sha, &self.head_sha] {
            ensure!(
                sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid diff revision"
            );
        }
        for path in [&self.old_path, &self.new_path] {
            ensure!(
                !path.contains('\0')
                    && path.len() <= 4096
                    && path.split('/').all(|p| !matches!(p, "" | "." | "..")),
                "invalid file path in diff position"
            );
        }
        let lines = [self.old_line, self.new_line];
        if self.on_file() {
            ensure!(
                lines.iter().all(Option::is_none),
                "file position cannot contain diff lines"
            );
        } else {
            ensure!(
                lines.iter().any(Option::is_some) && lines.into_iter().flatten().all(|n| n > 0),
                "invalid diff line"
            );
        }
        Ok(())
    }

    pub fn into_json(self) -> serde_json::Result<Value> {
        let file = self.on_file();
        let mut value = serde_json::to_value(self)?;
        if file {
            let fields = value.as_object_mut().expect("diff position object");
            fields.remove("old_line");
            fields.remove("new_line");
        }
        Ok(value)
    }
}

#[derive(Serialize)]
pub struct ExportedDiff {
    pub discussion_id: String,
    pub position: Position,
    pub original_position: Option<Position>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolved_by: Option<crate::import_export::records::Actor>,
}
