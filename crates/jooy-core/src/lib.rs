//! Core domain engine for Jooy (apps, manifests, runner, git2 versions, settings).
//! Expanded in M1 (`M1-T03`..`M1-T08`, `M1-T11`).

use std::path::PathBuf;

use anyhow::Result;
use jooy_types::AppSummary;

/// Workspace-level application registry state (backed by SQLite + `.jooy/app.toml` in M1).
#[derive(Debug, Clone)]
pub struct WorkspaceStore {
    root: PathBuf,
}

impl WorkspaceStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &PathBuf {
        &self.root
    }

    pub fn list_apps(&self) -> Result<Vec<AppSummary>> {
        Ok(Vec::new())
    }
}
