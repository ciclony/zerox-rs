use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TargetId {
    Codex,
    Claude,
    OpenCode,
    Cursor,
    ZCode,
    Dsh,
    WorkBuddy,
    WorkBuddyCn,
    Doubao,
}

pub const TARGET_IDS: [TargetId; 9] = [
    TargetId::Codex,
    TargetId::Claude,
    TargetId::OpenCode,
    TargetId::Cursor,
    TargetId::ZCode,
    TargetId::Dsh,
    TargetId::WorkBuddy,
    TargetId::WorkBuddyCn,
    TargetId::Doubao,
];

impl TargetId {
    pub fn as_str(self) -> &'static str {
        match self {
            TargetId::Codex => "codex",
            TargetId::Claude => "claude",
            TargetId::OpenCode => "opencode",
            TargetId::Cursor => "cursor",
            TargetId::ZCode => "zcode",
            TargetId::Dsh => "dsh",
            TargetId::WorkBuddy => "workbuddy",
            TargetId::WorkBuddyCn => "workbuddy-cn",
            TargetId::Doubao => "doubao",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TargetId::Codex => "Codex",
            TargetId::Claude => "Claude",
            TargetId::OpenCode => "OpenCode",
            TargetId::Cursor => "Cursor",
            TargetId::ZCode => "ZCode",
            TargetId::Dsh => "DeepSeek Harness",
            TargetId::WorkBuddy => "WorkBuddy (intl)",
            TargetId::WorkBuddyCn => "WorkBuddy (CN)",
            TargetId::Doubao => "Doubao",
        }
    }

    /// Alvos que possuem um arquivo de memória/instrução local.
    pub fn is_file_target(self) -> bool {
        self != TargetId::Doubao
    }

    /// Diretório de dados do WorkBuddy, quando aplicável.
    pub fn workbuddy_data_dir(self) -> Option<&'static str> {
        match self {
            TargetId::WorkBuddy => Some(".workbuddy-ai"),
            TargetId::WorkBuddyCn => Some(".workbuddy"),
            _ => None,
        }
    }
}

impl fmt::Display for TargetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TargetId {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "codex" => Ok(TargetId::Codex),
            "claude" => Ok(TargetId::Claude),
            "opencode" | "open-code" => Ok(TargetId::OpenCode),
            "cursor" => Ok(TargetId::Cursor),
            "zcode" => Ok(TargetId::ZCode),
            "dsh" | "deepseek-harness" | "deepseek" => Ok(TargetId::Dsh),
            "workbuddy" | "workbuddy-intl" => Ok(TargetId::WorkBuddy),
            "workbuddy-cn" | "workbuddy-cn-intl" => Ok(TargetId::WorkBuddyCn),
            "doubao" => Ok(TargetId::Doubao),
            other => Err(Error::UnknownTarget(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InjectMode {
    /// Prompt completo de `memory/`.
    Full,
    /// Prompt curto de `memory/针对/`.
    Targeted,
}

impl InjectMode {
    pub fn as_str(self) -> &'static str {
        match self {
            InjectMode::Full => "full",
            InjectMode::Targeted => "targeted",
        }
    }
}
