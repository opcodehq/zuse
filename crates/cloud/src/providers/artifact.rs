//! Operational provider version fence; this is not an atomic provider build selector.
use super::ProviderError;
use serde::{Deserialize, Serialize};
use zuse_protocol::cloud_computers::ProviderId;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactBinding {
    pub version: u32,
    pub mode: String,
    pub artifact_id: String,
    pub artifact_version: String,
    pub artifact_name: String,
    pub runtime_sha256: String,
    pub manifest_sha256: String,
}
impl ArtifactBinding {
    /// A well-formed binding for `artifact` on a provider whose manifest
    /// requires one, naming a build with that manifest's prefix.
    pub fn validate(&self, provider: ProviderId, artifact: &str) -> Result<(), ProviderError> {
        let super::manifest::ArtifactBinding::Required { name_prefix } =
            super::manifest::manifest(provider).artifact_binding
        else {
            return Err(ProviderError::Rejected);
        };
        let identifier = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        };
        let hash = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if self.version != 1
            || self.mode != "private-single-build"
            || self.artifact_id != artifact
            || !identifier(&self.artifact_id)
            || !identifier(&self.artifact_version)
            || !self.artifact_name.starts_with(name_prefix)
            || !identifier(&self.artifact_name)
            || !hash(&self.runtime_sha256)
            || !hash(&self.manifest_sha256)
        {
            return Err(ProviderError::Rejected);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(name: &str) -> ArtifactBinding {
        ArtifactBinding {
            version: 1,
            mode: "private-single-build".into(),
            artifact_id: "artifact-1".into(),
            artifact_version: "v1".into(),
            artifact_name: name.into(),
            runtime_sha256: "a".repeat(64),
            manifest_sha256: "b".repeat(64),
        }
    }

    /// The manifest decides which providers take a binding and how its build
    /// is named.
    #[test]
    fn validate_follows_the_manifest() {
        let bound = binding("zuse-e2b-stage-one");
        assert_eq!(bound.validate(ProviderId::E2b, "artifact-1"), Ok(()));
        assert_eq!(
            bound.validate(ProviderId::E2b, "artifact-2"),
            Err(ProviderError::Rejected)
        );
        assert_eq!(
            binding("zuse-stage-one").validate(ProviderId::E2b, "artifact-1"),
            Err(ProviderError::Rejected)
        );
        for id in ProviderId::ALL {
            if !super::super::manifest::manifest(id).requires_artifact_binding() {
                assert_eq!(
                    bound.validate(id, "artifact-1"),
                    Err(ProviderError::Rejected),
                    "{id:?}"
                );
            }
        }
    }
}
