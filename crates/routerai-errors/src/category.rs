use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    Runtime,
    Tool,
    Filesystem,
    Execution,
    Git,
    Network,
    Provider,
    Storage,
    Security,
    Budget,
    Configuration,
    Plugin,
    Skill,
    Internal,
}
