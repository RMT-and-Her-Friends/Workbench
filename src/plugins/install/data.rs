//! Data ownership is stable for verified updates from one authority. A
//! self-declared publisher, package name, version, approval or activation
//! cannot establish that relationship. Unverified installs get an isolated
//! copy. Only a checked rollback can recover a previous copy's identity.
use super::{Receipt, ensure_dir, hash, package_digest};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::plugins) enum Lineage {
    Distribution,
    Copy(String),
}

impl Lineage {
    fn key(&self, name: &str, tree: &str) -> String {
        let (binding, content) = match self {
            Self::Distribution => (("release", ""), ""),
            Self::Copy(seed) => (("copy", seed.as_str()), tree),
        };
        package_digest(&serde_json::to_vec(&("plugin-data/v1", name, binding, content)).unwrap())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::plugins) struct Owner {
    pub(in crate::plugins) lineage: Lineage,
    location: PathBuf,
}

impl Receipt {
    pub(super) fn matches_tree(&self, root: &Path, tree: &str) -> bool {
        self.current == tree && root.file_name().and_then(|v| v.to_str()) == Some(&self.folder)
    }
    fn verified(&self) -> bool {
        matches!(self.source.as_str(), "default" | "optional" | "rollback")
    }

    pub(super) fn validate_ownership(&self) -> bool {
        let valid = |proof: &Lineage| match proof {
            Lineage::Distribution => true,
            Lineage::Copy(anchor) => hash(anchor),
        };
        self.data.as_ref().is_none_or(valid)
            && self
                .previous_data
                .as_ref()
                .is_none_or(|proof| self.backup.is_some() && valid(proof))
    }
}

impl Owner {
    pub(in crate::plugins) fn resolve(
        name: &str,
        root: &Path,
        receipt: Option<&Receipt>,
        tree: &str,
        stamp: &str,
        home: &Path,
    ) -> Self {
        let proof = receipt.filter(|r| r.name == name && r.matches_tree(root, tree));
        let lineage = if proof.is_some_and(Receipt::verified) {
            Lineage::Distribution
        } else {
            proof
                .and_then(|r| r.data.clone())
                .unwrap_or_else(|| Lineage::Copy(stamp.to_owned()))
        };
        let key = lineage.key(name, tree);
        let location = home
            .join("plugin-data")
            .join(format!("v1-{name}"))
            .join(key);
        Self { lineage, location }
    }

    // 卸载后只核对发行资料的固定归属键，不推测其他副本的原始来源。
    pub(in crate::plugins) fn is_distribution(name: &str, key: &str) -> bool {
        Lineage::Distribution.key(name, "") == key
    }

    pub(in crate::plugins) fn tools(&self) -> PathBuf {
        self.location.join("tools")
    }

    pub(in crate::plugins) fn location(&self) -> &Path {
        &self.location
    }

    pub(in crate::plugins) fn key(&self) -> &str {
        self.location
            .file_name()
            .and_then(|part| part.to_str())
            .expect("owner digest")
    }

    /// The last permanent retirement separates stores with the same owner.
    pub(in crate::plugins) fn prepare(&self) -> Result<Option<String>, String> {
        // Validate the directory before creating any children. Both location
        // components are derived from the validated installation above.
        let bucket = self.location.parent().expect("package bucket");
        ensure_dir(bucket.parent().expect("data directory"))?;
        ensure_dir(bucket)?;
        let generation = crate::plugins::erasure::last_clear(&self.location)?;
        ensure_dir(&self.location)?;
        Ok(generation)
    }

    pub(in crate::plugins) fn prepare_tools(&self) -> Result<(), String> {
        self.prepare()?;
        ensure_dir(&self.tools())
    }
}
