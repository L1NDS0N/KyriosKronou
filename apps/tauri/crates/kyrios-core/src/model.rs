//! Tipos de domínio. Serializam em camelCase para o frontend (o Electron usava
//! PascalCase herdado do PowerShell; a migração de dados converte).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptKind {
    Ps1,
    Bat,
    Exe,
}

impl ScriptKind {
    /// Deduz pelo caminho quando a tarefa não diz o tipo.
    pub fn from_path(path: &str) -> Self {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".ps1") {
            ScriptKind::Ps1
        } else if lower.ends_with(".bat") || lower.ends_with(".cmd") {
            ScriptKind::Bat
        } else {
            ScriptKind::Exe
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ScriptKind::Ps1 => "ps1",
            ScriptKind::Bat => "bat",
            ScriptKind::Exe => "exe",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ps1" => Some(ScriptKind::Ps1),
            "bat" => Some(ScriptKind::Bat),
            "exe" => Some(ScriptKind::Exe),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub name: String,
    pub cron_expression: String,
    pub script_path: String,
    pub script_kind: ScriptKind,
    /// Lista, não string: cada argumento vai separado para o processo.
    pub arguments: Vec<String>,
    pub working_directory: Option<String>,
    pub description: String,
    pub enabled: bool,
    pub timeout_secs: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// O que a UI manda para criar ou editar. Validado antes de virar `Task`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInput {
    pub name: String,
    pub cron_expression: String,
    pub script_path: String,
    #[serde(default)]
    pub script_kind: Option<ScriptKind>,
    #[serde(default)]
    pub arguments: Vec<String>,
    #[serde(default)]
    pub working_directory: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub timeout_secs: Option<u32>,
}

fn yes() -> bool {
    true
}

pub const DEFAULT_TIMEOUT_SECS: u32 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Success,
    Error,
    Timeout,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Success => "success",
            RunStatus::Error => "error",
            RunStatus::Timeout => "timeout",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "success" => RunStatus::Success,
            "timeout" => RunStatus::Timeout,
            _ => RunStatus::Error,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub task_id: String,
    pub task_name: String,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub status: RunStatus,
    pub exit_code: Option<i32>,
    pub message: String,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardStats {
    pub total_tasks: u32,
    pub active_tasks: u32,
    pub success_today: u32,
    pub errors_today: u32,
}
