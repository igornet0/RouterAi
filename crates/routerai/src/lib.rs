//! RouterAi — agent runtime platform on top of `universal-ai`.
//!
//! Events → Handlers → Agents → Tools → Results → Events.
//! Models are invoked only through `universal_ai::AiClient`.

#![deny(missing_docs)]
#![forbid(unsafe_code)]

/// Unified error taxonomy shared across RouterAi crates.
pub use routerai_errors::{ErrorCategory, ErrorCode, ErrorContext, ErrorId, ErrorSeverity, Result};
pub use routerai_errors::{RetryPolicy, UnifiedError};

/// Shared permission vocabulary, operator policy and execution sandbox.
pub use routerai_security::{Permission as SecurityPermission, SecurityPolicy};

/// Plugin extension contracts and lifecycle registry.
pub use routerai_plugin::{
    Plugin, PluginCallContext, PluginContext, PluginFactory, PluginManifest, PluginRegistry,
    PluginState, PluginToolContribution, PluginToolHandler,
};

/// Skill discovery, selection and activation contracts.
pub use routerai_skill::{
    SkillActivation, SkillEntry, SkillLoadLimits, SkillManifest, SkillQuery, SkillRegistry,
    SkillSelection,
};

pub mod adapter;
pub mod agent;
pub mod audit;
pub mod config;
pub mod control;
pub mod eval;
pub mod event;
pub mod handler;
pub mod ide;
pub mod ids;
pub mod lifecycle;
pub mod memory;
pub mod rtools_adapter;
pub mod runtime;
pub mod scheduler;
pub mod state;
pub mod store;
pub mod tool;

mod plugin_host;

pub use adapter::{EventSink, EventSource, SinkRegistry, SinkTarget};
pub use agent::{
    Agent, AgentBudget, AgentLimits, AgentModelPolicy, AgentStatus, AgentStore, RunMode,
};
pub use audit::{AuditEntry, AuditLog};
pub use config::RuntimeConfig;
pub use control::{ControlPlane, PublishOptions, PublishResult};

pub use eval::{
    text_case, Assertion, Dataset, EvaluationReport, RegressionReport, TestCase, TestCaseStore,
    TestLab,
};
pub use event::{Event, EventBus, EventMetadata};
pub use handler::{
    Action, Condition, ConditionOp, ErrorPolicy, Handler, HandlerEngine, HandlerTrigger,
};
pub use ids::{
    AgentId, EventId, HandlerId, MessageId, ProjectId, RunId, ScheduleId, SessionId, ToolId,
};
pub use lifecycle::{PublishValidationReport, ValidationCheck};
pub use memory::{AgentMemoryStore, MemoryItem};
pub use runtime::{
    published_agent, AgentDashRow, DashboardSnapshot, DoctorReport, RouterRuntime, RuntimeBuilder,
};
pub use scheduler::{Schedule, ScheduleKind, Scheduler};
pub use state::{AgentState, StateStore};
pub use store::{MemoryStore, Store};
pub use tool::{
    BuiltinTools, CancelSignal, Permission, Permissions, ProgressReporter, ToolCallContext,
    ToolDefinition, ToolExecutor, ToolHandler, ToolRegistry,
};

#[cfg(feature = "sqlite")]
pub use store::{SqliteStore, SCHEMA_VERSION};

pub use run::{AgentRun, RunStatus, RunStep, RunStepKind};
pub use usage_bridge::{RunCost, RunUsage};

/// README code blocks are compiled (and the offline ones run) as doctests.
#[cfg(doctest)]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;

mod agent_tools;
mod run;
mod usage_bridge;
