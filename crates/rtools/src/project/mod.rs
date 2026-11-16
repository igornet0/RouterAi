pub mod agent;
pub mod anomalies;
pub mod dependencies;
pub mod detect;
pub mod error;
pub mod scan;
pub mod stats;
pub mod structure;
pub mod symbols;

pub use anomalies::{
    anomalies, DuplicateGroup, LongLine, ProjectAnomaliesOptions, ProjectAnomaliesReport,
    TodoComment,
};
pub use dependencies::{
    dependencies, DepGraph, DepGraphEdge, DepKind, Dependency, ProjectDependenciesOptions,
    ProjectDependenciesReport,
};
pub use detect::{
    detect, FrameworkInfo, ProjectDetectOptions, ProjectDetectReport, ProjectKind,
};
pub use error::ProjectError;
pub use scan::{scan as project_scan, ProjectScanOptions};
pub use stats::{
    stats, HighLocFile, LanguageStat, LargeFile, ProjectStatsOptions, ProjectStatsReport,
};
pub use structure::{
    structure, ProjectStructureBuckets, ProjectStructureCounts, ProjectStructureOptions,
    ProjectStructureReport, RustModDecl, RustModuleFile,
};