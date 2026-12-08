#![forbid(unsafe_code)]
//! ALPM package management interface for SigmaOS.
//!
//! Provides package database operations: sync, install, remove, query.
//! SigmaOS-native component's pyalpm but implemented as a standalone Rust crate.

use std::collections::HashMap;
use std::fmt;

/// Errors for ALPM operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlpmError {
    DatabaseNotInitialized,
    PackageNotFound(String),
    AlreadyInstalled(String),
    DependencyConflict(String),
    TransactionFailed(String),
    DependencyCycle(String),
    Io(String),
}

impl fmt::Display for AlpmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DatabaseNotInitialized => write!(f, "database not initialized"),
            Self::PackageNotFound(p) => write!(f, "package not found: {p}"),
            Self::AlreadyInstalled(p) => write!(f, "package already installed: {p}"),
            Self::DependencyConflict(d) => write!(f, "dependency conflict: {d}"),
            Self::TransactionFailed(t) => write!(f, "transaction failed: {t}"),
            Self::DependencyCycle(p) => write!(f, "dependency cycle at {p}"),
            Self::Io(e) => write!(f, "io error: {e}"),
        }
    }
}

impl std::error::Error for AlpmError {}

/// Package information.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub description: String,
    pub dependencies: Vec<String>,
    pub installed: bool,
}

impl Package {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            description: String::new(),
            dependencies: Vec::new(),
            installed: false,
        }
    }

    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = desc.into();
        self
    }

    pub fn with_dependencies(mut self, deps: Vec<String>) -> Self {
        self.dependencies = deps;
        self
    }
}

/// Transaction type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionType {
    Install,
    Remove,
    Upgrade,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DbState {
    packages: HashMap<String, Package>,
    synced: bool,
}

/// ALPM database.
#[derive(Debug, Clone, Default)]
pub struct AlpmDatabase {
    packages: HashMap<String, Package>,
    synced: bool,
}

impl AlpmDatabase {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync(&mut self) -> Result<(), AlpmError> {
        self.synced = true;
        Ok(())
    }

    pub fn is_synced(&self) -> bool {
        self.synced
    }

    pub fn add_package(&mut self, pkg: Package) {
        self.packages.insert(pkg.name.clone(), pkg);
    }

    pub fn get_package(&self, name: &str) -> Result<&Package, AlpmError> {
        if !self.synced {
            return Err(AlpmError::DatabaseNotInitialized);
        }
        self.packages
            .get(name)
            .ok_or_else(|| AlpmError::PackageNotFound(name.to_string()))
    }

    pub fn install(&mut self, name: &str) -> Result<(), AlpmError> {
        if !self.synced {
            return Err(AlpmError::DatabaseNotInitialized);
        }
        let pkg = self
            .packages
            .get_mut(name)
            .ok_or_else(|| AlpmError::PackageNotFound(name.to_string()))?;
        if pkg.installed {
            return Err(AlpmError::AlreadyInstalled(name.to_string()));
        }
        pkg.installed = true;
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Result<(), AlpmError> {
        if !self.synced {
            return Err(AlpmError::DatabaseNotInitialized);
        }
        let pkg = self
            .packages
            .get_mut(name)
            .ok_or_else(|| AlpmError::PackageNotFound(name.to_string()))?;
        pkg.installed = false;
        Ok(())
    }

    pub fn list_installed(&self) -> Vec<&Package> {
        self.packages.values().filter(|p| p.installed).collect()
    }

    pub fn list_available(&self) -> Vec<&Package> {
        self.packages.values().filter(|p| !p.installed).collect()
    }

    /// Iterate all packages.
    pub fn packages(&self) -> impl Iterator<Item = &Package> {
        self.packages.values()
    }

    /// Number of packages in the db.
    pub fn len(&self) -> usize {
        self.packages.len()
    }

    /// Whether the db is empty.
    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }

    /// Parse a pacman sync-db `desc` file into a Package.
    ///
    /// Real desc files use `%KEY%` records separated by blank lines:
    /// `%NAME%`, `%VERSION%`, `%DESC%`, `%DEPENDS%` (one per line).
    pub fn parse_desc(text: &str) -> Option<Package> {
        let mut name = String::new();
        let mut version = String::new();
        let mut desc = String::new();
        let mut deps = Vec::new();
        let mut key: Option<String> = None;
        for line in text.lines() {
            let line = line.trim();
            if let Some(k) = line.strip_prefix('%').and_then(|s| s.strip_suffix('%')) {
                key = Some(k.to_string());
                continue;
            }
            if line.is_empty() {
                continue;
            }
            match key.as_deref() {
                Some("NAME") => name = line.to_string(),
                Some("VERSION") => version = line.to_string(),
                Some("DESC") => desc = line.to_string(),
                Some("DEPENDS") => {
                    // dep specs may carry version constraints; keep the
                    // package name (before any space/constraint).
                    let dep = line
                        .split(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '=')
                        .next()
                        .unwrap_or("")
                        .to_string();
                    if !dep.is_empty() {
                        deps.push(dep);
                    }
                }
                _ => {}
            }
        }
        if name.is_empty() || version.is_empty() {
            return None;
        }
        Some(
            Package::new(name, version)
                .with_description(desc)
                .with_dependencies(deps),
        )
    }

    /// Load every `desc` file under a sync db directory (e.g.
    /// `/var/lib/pacman/sync/core/desc` is one file; a directory of
    /// per-package dirs also works).
    pub fn load_sync_dir(&mut self, dir: &std::path::Path) -> usize {
        let mut loaded = 0;
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                let desc = p.join("desc");
                if let Ok(text) = std::fs::read_to_string(&desc) {
                    if let Some(pkg) = Self::parse_desc(&text) {
                        self.packages.insert(pkg.name.clone(), pkg);
                        loaded += 1;
                    }
                }
            } else if p.file_name().map(|n| n == "desc").unwrap_or(false) {
                if let Ok(text) = std::fs::read_to_string(&p) {
                    // multi-package desc files: split on blank-line records
                    for chunk in text.split("\n\n") {
                        if let Some(pkg) = Self::parse_desc(chunk) {
                            self.packages.insert(pkg.name.clone(), pkg);
                            loaded += 1;
                        }
                    }
                }
            }
        }
        loaded
    }

    /// Install `name` plus any missing dependencies, in dependency order.
    /// Returns the ordered list of packages installed.
    pub fn install_with_deps(&mut self, name: &str) -> Result<Vec<String>, AlpmError> {
        if !self.synced {
            return Err(AlpmError::DatabaseNotInitialized);
        }
        if !self.packages.contains_key(name) {
            return Err(AlpmError::PackageNotFound(name.to_string()));
        }
        let mut order = Vec::new();
        let mut visiting = std::collections::HashSet::new();
        self.visit_deps(name, &mut visiting, &mut order)?;
        let mut installed = Vec::new();
        for pkg_name in order {
            let already = self
                .packages
                .get(&pkg_name)
                .map(|p| p.installed)
                .unwrap_or(false);
            if !already {
                self.install(&pkg_name)?;
                installed.push(pkg_name);
            }
        }
        Ok(installed)
    }

    fn visit_deps(
        &self,
        name: &str,
        visiting: &mut std::collections::HashSet<String>,
        order: &mut Vec<String>,
    ) -> Result<(), AlpmError> {
        if order.contains(&name.to_string()) {
            return Ok(());
        }
        if !visiting.insert(name.to_string()) {
            return Err(AlpmError::DependencyCycle(name.to_string()));
        }
        let deps = self
            .packages
            .get(name)
            .map(|p| p.dependencies.clone())
            .unwrap_or_default();
        for dep in deps {
            if self.packages.contains_key(&dep) {
                self.visit_deps(&dep, visiting, order)?;
            }
        }
        visiting.remove(name);
        order.push(name.to_string());
        Ok(())
    }

    /// Persist database to JSON.
    pub fn save_to(&self, path: &std::path::Path) -> Result<(), AlpmError> {
        let state = DbState {
            packages: self.packages.clone(),
            synced: self.synced,
        };
        let json =
            serde_json::to_string_pretty(&state).map_err(|e| AlpmError::Io(e.to_string()))?;
        std::fs::write(path, json).map_err(|e| AlpmError::Io(e.to_string()))
    }

    /// Load database from JSON.
    pub fn load_from(path: &std::path::Path) -> Result<Self, AlpmError> {
        let text = std::fs::read_to_string(path).map_err(|e| AlpmError::Io(e.to_string()))?;
        let state: DbState =
            serde_json::from_str(&text).map_err(|e| AlpmError::Io(e.to_string()))?;
        Ok(Self {
            packages: state.packages,
            synced: state.synced,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sync_required_aaa() {
        // Arrange
        let db = AlpmDatabase::new();

        // Act
        let res = db.get_package("bash");

        // Assert
        assert!(res.is_err());
    }

    #[test]
    fn test_install_package_aaa() {
        // Arrange
        let mut db = AlpmDatabase::new();
        db.sync().unwrap();
        db.add_package(Package::new("bash", "5.2").with_description("GNU Bourne Again Shell"));

        // Act
        let res = db.install("bash");

        // Assert
        assert!(res.is_ok());
        assert!(db.get_package("bash").unwrap().installed);
    }

    #[test]
    fn test_double_install_fails_aaa() {
        // Arrange
        let mut db = AlpmDatabase::new();
        db.sync().unwrap();
        db.add_package(Package::new("bash", "5.2"));
        db.install("bash").unwrap();

        // Act
        let res = db.install("bash");

        // Assert
        assert!(res.is_err());
    }
}
