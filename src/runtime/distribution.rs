//! Read-only fixed archive facts supplied by each runtime owner.
use anyhow::Result;

pub(crate) struct RuntimeDistribution {
    pub kind: &'static str,
    pub archive: super::offline::Asset,
    pub extracted_file_bytes: u64,
    pub shared_dependency_file_bytes: u64,
    pub metadata_reserve_bytes: u64,
    pub additional_temporary_payload_bytes: Option<u64>,
}

impl RuntimeDistribution {
    pub(crate) fn archive(
        kind: &'static str,
        archive: super::offline::Asset,
        extracted_file_bytes: u64,
        additional_temporary_payload_bytes: Option<u64>,
    ) -> Result<Self> {
        #[cfg(windows)]
        let shared_dependency_file_bytes = super::windows::installed_file_bytes()?;
        #[cfg(not(windows))]
        let shared_dependency_file_bytes = 0;
        Ok(Self {
            kind,
            archive,
            extracted_file_bytes,
            shared_dependency_file_bytes,
            metadata_reserve_bytes: 1024 * 1024,
            additional_temporary_payload_bytes,
        })
    }
}
