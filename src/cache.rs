use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::AppConfig;

pub const MODEL_ID: &str = "laya-multilingual";
pub const MODEL_REVISION: &str = "6235959603bf3d316379404b9130a10b8a406446";
const MODEL_REPO: &str = "Weidows/laya-multilingual-GGUF";
pub const TYPED_MODEL_ID: &str = "laya-typed-decisions";
pub const TYPED_MODEL_REVISION: &str = "54ec2dbb58aad9e3c74782cb2feb5801f72b13d0";
const TYPED_MODEL_REPO: &str = "fr0stbit3/laya-typed-decisions-gguf";
pub const COREML_MULTILINGUAL_ID: &str = "laya-multilingual-coreml";
pub const COREML_MULTILINGUAL_REVISION: &str = "8139e9089273319512c730218903784074133187";
const COREML_MULTILINGUAL_REPO: &str = "aac6fef/laya-multilingual-coreml";
pub const GUTSY_CPU_ID: &str = "gutsy-0.8b-v04-gguf-q8-cpu";

pub fn is_native_decision(id: &str) -> bool {
    is_decider(id) || id == GUTSY_CPU_ID
}

pub const DECIDER_Q4_CPU_ID: &str = "decider-2b-v11-gguf-q4-cpu";
pub const DECIDER_Q4_REVISION: &str = "ff2e5e687327eda9ac34e9a3ca84d3f400672c87";
pub const VON_MPS_ID: &str = "von-1.2-mps";
pub const VON_REVISION: &str = "43bbca0fb17f424539416ee8eb3de33cfc3dacf3";
pub const DECIDER_SMALL_CPU_ID: &str = "decider-0.8b-gguf-q8-cpu";
pub const DECIDER_4B_CPU_ID: &str = "decider-4b-v2.1-gguf-q4-cpu";
pub const DECIDER_SMALL_Q4_ID: &str = "decider-0.8b-gguf-q4-cpu";
pub const DECIDER_2B_Q8_ID: &str = "decider-2b-v11-gguf-q8-cpu";
pub const DECIDER_4B_Q8_ID: &str = "decider-4b-v2.1-gguf-q8-cpu";
pub const DECIDER_CPU_IDS: &[&str] = &[
    DECIDER_Q4_CPU_ID,
    DECIDER_SMALL_CPU_ID,
    DECIDER_4B_CPU_ID,
    DECIDER_SMALL_Q4_ID,
    DECIDER_2B_Q8_ID,
    DECIDER_4B_Q8_ID,
];
#[cfg(not(windows))]
pub const DECIDER_MAC_CPU_IDS: &[&str] =
    &[DECIDER_Q4_CPU_ID, DECIDER_SMALL_CPU_ID, DECIDER_4B_CPU_ID];
pub const VISION_MPS_ID: &str = "decider-2b-vision-mps";
pub const KEV_CPU_ID: &str = "kev-0.8b-torch-fp32-cpu";
pub const VON_CPU_ID: &str = "von-1.2-torch-fp32-cpu";
pub fn is_linux_community(id: &str) -> bool {
    matches!(id, KEV_CPU_ID | VON_CPU_ID)
}
pub const KEV_MLX_ID: &str = "kev-0.8b-mlx";
pub const KEV_4B_MLX_ID: &str = "kev-4b-mlx";
pub const KEV_MLX_IDS: &[&str] = &[KEV_MLX_ID, KEV_4B_MLX_ID];

pub fn is_kev(id: &str) -> bool {
    KEV_MLX_IDS.contains(&id) || id == KEV_CPU_ID
}

pub const MINILM_ONNX_ID: &str = "minilm-l6-rerank-onnx-cpu";
pub const MINILM_INT8_ONNX_ID: &str = "minilm-l6-rerank-int8-onnx-cpu";
pub const MODERNBERT_ONNX_ID: &str = "modernbert-large-classify-onnx-cpu";
pub const BGE_ONNX_ID: &str = "bge-reranker-v2-m3-onnx-cpu";
pub const DECIMA_CLEAN_INT8_ID: &str = "decima-base-clean-int8-onnx-cpu";
pub const DECIMA_CLEAN_FP32_ID: &str = "decima-base-clean-fp32-onnx-cpu";
pub const COBA_CPU_ID: &str = "coba-150m-ternary-onnx-cpu";
pub fn is_coba(id: &str) -> bool {
    id == COBA_CPU_ID
}
pub const JULIA_CPU_ID: &str = "julia-1-gguf-q8-cpu";
pub const VELA_CPU_ID: &str = "vela-2.0-onnx-cpu";
pub fn is_vela(id: &str) -> bool {
    id == VELA_CPU_ID
}
pub fn is_native_server(id: &str) -> bool {
    id == JULIA_CPU_ID
}
pub fn is_decima(id: &str) -> bool {
    matches!(id, DECIMA_CLEAN_INT8_ID | DECIMA_CLEAN_FP32_ID)
}
pub fn is_onnx(id: &str) -> bool {
    crate::catalog::binding(id)
        .and_then(crate::catalog::BindingSpec::execution)
        .is_some_and(|execution| execution.runtime_owner == crate::catalog::RuntimeOwner::Onnx)
}

pub fn is_decider(id: &str) -> bool {
    DECIDER_CPU_IDS.contains(&id)
}

pub fn is_community(id: &str) -> bool {
    is_native_decision(id) || is_kev(id) || matches!(id, VON_MPS_ID | VISION_MPS_ID | VON_CPU_ID)
}

/// Small model assets ship as original fixed bytes, independent of the native archive.
/// Large weights continue through the bounded network/offline download path.
pub(crate) fn embedded_gutsy_asset(
    manifest: &ModelManifest,
    asset: &AssetSpec,
) -> Result<Option<&'static [u8]>> {
    if manifest.id != GUTSY_CPU_ID {
        return Ok(None);
    }
    let expected = ModelManifest::for_id(GUTSY_CPU_ID)?;
    if manifest.repo != expected.repo || manifest.revision != expected.revision {
        bail!("Gutsy embedded asset revision differs from the compiled model manifest")
    }
    let bytes: &[u8] = match asset.name.as_str() {
        "gutsy-0.8b-v04.calibration.json" => {
            include_bytes!("../assets/community/gutsy/gutsy-0.8b-v04.calibration.json")
        }
        "LICENSE" => include_bytes!("../assets/community/gutsy/LICENSE-APACHE-2.0"),
        _ => return Ok(None),
    };
    if bytes.len() as u64 != asset.size || hex::encode(Sha256::digest(bytes)) != asset.sha256 {
        bail!("embedded Gutsy model asset failed its pinned identity")
    }
    Ok(Some(bytes))
}
pub(crate) fn embedded_model_asset(
    manifest: &ModelManifest,
    asset: &AssetSpec,
) -> Result<Option<&'static [u8]>> {
    if is_decima(&manifest.id) {
        let expected = ModelManifest::for_id(&manifest.id)?;
        if manifest.repo != expected.repo || manifest.revision != expected.revision {
            bail!("Decima notice revision differs from the compiled manifest")
        }
        let bytes: &[u8] = match asset.name.as_str() {
            "notices/GEMMA_TERMS.html" => {
                include_bytes!("../assets/model-notices/julia/GEMMA_TERMS.html")
            }
            "notices/GEMMA_PROHIBITED_USE_POLICY.html" => {
                include_bytes!("../assets/model-notices/julia/GEMMA_PROHIBITED_USE_POLICY.html")
            }
            "notices/Gemma-Notice.txt" => {
                include_bytes!("../assets/model-notices/julia/Gemma-Notice.txt")
            }
            "notices/mmBERT-MIT.txt" => {
                include_bytes!("../assets/model-notices/julia/mmBERT-MIT.txt")
            }
            "notices/NOTICE.txt" => include_bytes!("../assets/model-notices/decima/NOTICE.txt"),
            "notices/DISTRIBUTION_TERMS.md" => {
                include_bytes!("../assets/model-notices/decima/DISTRIBUTION_TERMS.md")
            }
            "notices/SOURCE_PROVENANCE.json" => {
                include_bytes!("../assets/model-notices/decima/SOURCE_PROVENANCE.json")
            }
            "notices/mmBERT-base-README.md" => {
                include_bytes!("../assets/model-notices/decima/mmBERT-base-README.md")
            }
            _ => return Ok(None),
        };
        if bytes.len() as u64 != asset.size || hex::encode(Sha256::digest(bytes)) != asset.sha256 {
            bail!("embedded Decima notice differs from its fixed identity")
        }
        return Ok(Some(bytes));
    }
    if manifest.id != JULIA_CPU_ID {
        return embedded_gutsy_asset(manifest, asset);
    }
    let expected = ModelManifest::for_id(JULIA_CPU_ID)?;
    if manifest.repo != expected.repo || manifest.revision != expected.revision {
        bail!("Julia notice revision differs from the compiled manifest")
    }
    let bytes: &[u8] = match asset.name.as_str() {
        "notices/Apache-2.0.txt" => include_bytes!("../assets/model-notices/julia/Apache-2.0.txt"),
        "notices/DISTRIBUTION_TERMS.md" => {
            include_bytes!("../assets/model-notices/julia/DISTRIBUTION_TERMS.md")
        }
        "notices/GEMMA_TERMS.html" => {
            include_bytes!("../assets/model-notices/julia/GEMMA_TERMS.html")
        }
        "notices/GEMMA_PROHIBITED_USE_POLICY.html" => {
            include_bytes!("../assets/model-notices/julia/GEMMA_PROHIBITED_USE_POLICY.html")
        }
        "notices/Gemma-Notice.txt" => {
            include_bytes!("../assets/model-notices/julia/Gemma-Notice.txt")
        }
        "notices/NOTICE.txt" => include_bytes!("../assets/model-notices/julia/NOTICE.txt"),
        "notices/mmBERT-MIT.txt" => include_bytes!("../assets/model-notices/julia/mmBERT-MIT.txt"),
        "notices/mmBERT-small-README.md" => {
            include_bytes!("../assets/model-notices/julia/mmBERT-small-README.md")
        }
        "notices/SOURCE_PROVENANCE.json" => {
            include_bytes!("../assets/model-notices/julia/SOURCE_PROVENANCE.json")
        }
        _ => return Ok(None),
    };
    if bytes.len() as u64 != asset.size || hex::encode(Sha256::digest(bytes)) != asset.sha256 {
        bail!("embedded Julia notice differs from its fixed identity")
    }
    Ok(Some(bytes))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetSpec {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelManifest {
    pub id: String,
    pub repo: String,
    pub revision: String,
    pub assets: Vec<AssetSpec>,
}

impl ModelManifest {
    pub fn for_id(id: &str) -> Result<Self> {
        match id {
            COBA_CPU_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/coba-150m-ternary.json"
            ))?),
            VELA_CPU_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/vela-2.0.json"
            ))?),
            JULIA_CPU_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/julia-1.json"
            ))?),
            GUTSY_CPU_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/gutsy-0.8b.json"
            ))?),
            KEV_CPU_ID => {
                let mut m: Self =
                    serde_json::from_str(include_str!("../assets/models/kev-0.8b.json"))?;
                m.id = id.into();
                Ok(m)
            }
            VON_CPU_ID => {
                let mut m = Self::von_mps();
                m.id = id.into();
                Ok(m)
            }
            MODEL_ID => Ok(Self::laya_multilingual()),
            TYPED_MODEL_ID => Ok(Self::laya_typed_decisions()),
            COREML_MULTILINGUAL_ID => Ok(Self::laya_multilingual_coreml()),
            DECIDER_Q4_CPU_ID => Ok(Self::decider_q4_cpu()),
            VON_MPS_ID => Ok(Self::von_mps()),
            DECIDER_SMALL_CPU_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/decider-0.8b.json"
            ))?),
            DECIDER_4B_CPU_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/decider-4b.json"
            ))?),
            DECIDER_SMALL_Q4_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/decider-0.8b-q4-windows.json"
            ))?),
            DECIDER_2B_Q8_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/decider-2b-q8-windows.json"
            ))?),
            DECIDER_4B_Q8_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/decider-4b-q8-windows.json"
            ))?),
            KEV_MLX_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/kev-0.8b.json"
            ))?),
            KEV_4B_MLX_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/kev-4b.json"
            ))?),
            VISION_MPS_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/decider-vision.json"
            ))?),
            MINILM_ONNX_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/minilm-onnx.json"
            ))?),
            MINILM_INT8_ONNX_ID => {
                #[cfg(any(windows, all(target_os = "linux", target_arch = "x86_64")))]
                let manifest = include_str!("../assets/models/minilm-int8-windows-onnx.json");
                #[cfg(not(any(windows, all(target_os = "linux", target_arch = "x86_64"))))]
                let manifest = include_str!("../assets/models/minilm-int8-onnx.json");
                Ok(serde_json::from_str(manifest)?)
            }
            MODERNBERT_ONNX_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/modernbert-onnx.json"
            ))?),
            BGE_ONNX_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/bge-reranker-v2-m3-onnx.json"
            ))?),
            DECIMA_CLEAN_INT8_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/decima-base-clean-int8.json"
            ))?),
            DECIMA_CLEAN_FP32_ID => Ok(serde_json::from_str(include_str!(
                "../assets/models/decima-base-clean-fp32.json"
            ))?),
            _ => Err(crate::diagnostics::error(
                crate::diagnostics::Fault::UnsupportedBinding,
                format!("unknown model `{id}`"),
            )),
        }
    }

    pub fn laya_multilingual() -> Self {
        Self {
            id: MODEL_ID.to_owned(),
            repo: MODEL_REPO.to_owned(),
            revision: MODEL_REVISION.to_owned(),
            assets: vec![
                AssetSpec {
                    name: "laya-multilingual-Q8_0.gguf".to_owned(),
                    size: 341_095_616,
                    sha256: "f97fd6808375801535c42d792fe1db14967ad067eea9cac7d6901d405d5de43e"
                        .to_owned(),
                    kind: "gguf".to_owned(),
                    url: None,
                },
                AssetSpec {
                    name: "laya-multilingual-head.safetensors".to_owned(),
                    size: 29_942_522,
                    sha256: "b016634e9741448289e4b6786ab502e05056c57235e24d2e839adb2c218edf3f"
                        .to_owned(),
                    kind: "safetensors".to_owned(),
                    url: None,
                },
                AssetSpec {
                    name: "tokenizer.json".to_owned(),
                    size: 34_363_188,
                    sha256: "609d8f4c067cd3950f88594c5a802616cea245823836ef5848ee4fc40aab5b6f"
                        .to_owned(),
                    kind: "tokenizer".to_owned(),
                    url: None,
                },
            ],
        }
    }

    pub fn laya_typed_decisions() -> Self {
        Self {
            id: TYPED_MODEL_ID.to_owned(),
            repo: TYPED_MODEL_REPO.to_owned(),
            revision: TYPED_MODEL_REVISION.to_owned(),
            assets: vec![
                AssetSpec {
                    name: "laya-typed-decisions-Q8_0.gguf".to_owned(),
                    size: 421_407_968,
                    sha256: "84f16d7b0b0a07343e7a6f8d8bd7ae9633aa0372d55621e2242d0ed9a0aca28c"
                        .to_owned(),
                    kind: "gguf".to_owned(),
                    url: None,
                },
                AssetSpec {
                    name: "laya-typed-decisions-head.safetensors".to_owned(),
                    size: 106_052_952,
                    sha256: "f115a16370df62e24a88aded4ef10d6542d2cdec9439df86d3aea3689f13ca44"
                        .to_owned(),
                    kind: "safetensors".to_owned(),
                    url: None,
                },
                AssetSpec {
                    name: "tokenizer.json".to_owned(),
                    size: 3_583_228,
                    sha256: "6c8aaa9a542084f2457eab775d4eeb51f92a70c0fd9de28d5edb0ddec3c08d30"
                        .to_owned(),
                    kind: "tokenizer".to_owned(),
                    url: None,
                },
            ],
        }
    }

    pub fn laya_multilingual_coreml() -> Self {
        let asset = |name: &str, size: u64, sha256: &str, kind: &str| AssetSpec {
            name: name.to_owned(),
            size,
            sha256: sha256.to_owned(),
            kind: kind.to_owned(),
            url: None,
        };
        Self {
            id: COREML_MULTILINGUAL_ID.to_owned(),
            repo: COREML_MULTILINGUAL_REPO.to_owned(),
            revision: COREML_MULTILINGUAL_REVISION.to_owned(),
            assets: vec![
                asset(
                    "coreml_config.json",
                    2121,
                    "8131967fdb403243f2817d7eeb09721d1e822bd7301c244d25afb44bcc258352",
                    "json",
                ),
                asset(
                    "encoder/config.json",
                    1938,
                    "83f6916d13ef0f556ac461f28308dc2bffa7ebeadee8ec9e2db5812020ea5bb4",
                    "json",
                ),
                asset(
                    "model.mlpackage/Data/com.apple.CoreML/model.mlmodel",
                    1_536_512,
                    "d6ea5688f45c6afa3c041698d33337ac9c62de7b3f1077c9cb39be7c965fe0de",
                    "coreml",
                ),
                asset(
                    "model.mlpackage/Data/com.apple.CoreML/weights/weight.bin",
                    643_966_208,
                    "6b906ab7b6b8bbc0f11608425f6091b508bbe968788f27d8e81df25399c281ba",
                    "coreml",
                ),
                asset(
                    "model.mlpackage/Manifest.json",
                    617,
                    "9f5ae62247c9be221c7ced17157b1b5ec25ef70bdd3cb809d45ba698da579418",
                    "json",
                ),
                asset(
                    "rl_agent_config.json",
                    472,
                    "25061739243b617ad88d1219ba6f8a9c86c5881ca28df024fa2d9b3b2fcc30c6",
                    "json",
                ),
                asset(
                    "tokenizer/tokenizer.json",
                    34_363_188,
                    "609d8f4c067cd3950f88594c5a802616cea245823836ef5848ee4fc40aab5b6f",
                    "json",
                ),
                asset(
                    "tokenizer/tokenizer_config.json",
                    524,
                    "6c6b2d8e3c84ce0e671c129cd6b374b235d6f9863042a5836358d00a89bbb5a1",
                    "json",
                ),
            ],
        }
    }

    pub fn decider_q4_cpu() -> Self {
        let asset = |name: &str, size: u64, sha256: &str, kind: &str| AssetSpec {
            name: name.to_owned(),
            size,
            sha256: sha256.to_owned(),
            kind: kind.to_owned(),
            url: None,
        };
        Self {
            id: DECIDER_Q4_CPU_ID.to_owned(),
            repo: "Mapika/decider-2b-GGUF".to_owned(),
            revision: DECIDER_Q4_REVISION.to_owned(),
            assets: vec![
                asset(
                    "decider-2b-v11-Q4_K_M.gguf",
                    1_274_396_800,
                    "b7c132a67934d51c81abc96bb7724800f965ff5a288aed3e1ca7d8bc349c1386",
                    "gguf",
                ),
                asset(
                    "tokenizer.json",
                    19_989_325,
                    "06b9509352d2af50381ab2247e083b80d32d5c0aba91c272ca9ff729b6a0e523",
                    "tokenizer",
                ),
                asset(
                    "tokenizer_config.json",
                    1_127,
                    "171ecbe7ddae98d11840698f7df2b8d5b4722139db0f0620d3bbf429bd656250",
                    "json",
                ),
                asset(
                    "decider_config.json",
                    1_240,
                    "6e4891f2754a1c18a10f8dadb0c04e439e7f79fab0333d56641491bd4a05e722",
                    "json",
                ),
                asset(
                    "chat_template.jinja",
                    7_755,
                    "273d8e0e683b885071fb17e08d71e5f2a5ddfb5309756181681de4f5a1822d80",
                    "jinja",
                ),
            ],
        }
    }

    pub fn von_mps() -> Self {
        let asset = |name: &str, size: u64, sha256: &str, kind: &str| AssetSpec {
            name: name.to_owned(),
            size,
            sha256: sha256.to_owned(),
            kind: kind.to_owned(),
            url: None,
        };
        Self {
            id: VON_MPS_ID.to_owned(),
            repo: "wfzyx/von".to_owned(),
            revision: VON_REVISION.to_owned(),
            assets: vec![
                asset(
                    "model.safetensors",
                    1_579_143_688,
                    "af57d5d2ab15715a753a1eb4add4271d1aecce7e76f3365f629c082df329297a",
                    "safetensors",
                ),
                asset(
                    "option_marker.pt",
                    1_581_316_459,
                    "3faf27f88d30aaf9aa37860d4cdef99f1d05450cf40364f6236ac892d4d139ed",
                    "torch-weights",
                ),
                asset(
                    "marker_calibration.json",
                    1_456,
                    "9b32949dcd0cfd122db509c9bd5be67f0cfe35696153aa93d667caf0aae147c9",
                    "json",
                ),
                asset(
                    "config.json",
                    6_329,
                    "091b9a53c47e1cbc0b10b521a2d2f21dedf863851c07122cfa3d3e497e5e82ec",
                    "json",
                ),
                asset(
                    "tokenizer.json",
                    3_583_486,
                    "bb637767e8dfb8044597df6c58243bff2e592ae9e3b310c0bbdb8591f6ac543d",
                    "tokenizer",
                ),
                asset(
                    "tokenizer_config.json",
                    571,
                    "4d2a485d5fd1ee514db180744fc00807c11da34012ac3666744c0377f6c23731",
                    "json",
                ),
            ],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelPaths {
    pub root: PathBuf,
    pub manifest: ModelManifest,
    pub gguf: PathBuf,
    pub head: PathBuf,
    pub tokenizer: PathBuf,
}

impl ModelPaths {
    pub fn from_root(root: PathBuf, manifest: ModelManifest) -> Self {
        Self {
            gguf: root.join(&manifest.assets[0].name),
            head: root.join(&manifest.assets[1].name),
            tokenizer: root.join(&manifest.assets[2].name),
            root,
            manifest,
        }
    }
}

pub struct CacheManager {
    root: PathBuf,
    client: Client,
}

impl CacheManager {
    pub fn new(config: &AppConfig) -> Result<Self> {
        reject_symlink(&config.cache_dir)?;
        reject_symlink(&config.cache_dir.join("models"))?;
        crate::safe_fs::create_private_dir_all(&config.cache_dir)?;
        crate::safe_fs::create_private_dir_all(&config.cache_dir.join("models"))
            .with_context(|| format!("creating cache directory {}", config.cache_dir.display()))?;
        Ok(Self {
            root: config.cache_dir.clone(),
            client: crate::download::client()?,
        })
    }

    pub fn model_root(&self, id: &str) -> Result<PathBuf> {
        let manifest = ModelManifest::for_id(id)?;
        Ok(self.root.join("models").join(id).join(manifest.revision))
    }

    pub fn model_paths(&self, id: &str) -> Result<ModelPaths> {
        if id == COREML_MULTILINGUAL_ID {
            bail!("Core ML bundle has a directory layout; use ensure_coreml_model")
        }
        let manifest = ModelManifest::for_id(id)?;
        Ok(ModelPaths::from_root(self.model_root(id)?, manifest))
    }

    pub fn model_is_valid(&self, id: &str) -> Result<bool> {
        let manifest = ModelManifest::for_id(id)?;
        let root = self.model_root(id)?;
        for asset in &manifest.assets {
            let path = root.join(&asset.name);
            if validate_asset(&path, asset).is_err() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn list_models(&self) -> Result<Vec<ModelStatus>> {
        let mut result = Vec::new();
        for id in [MODEL_ID, TYPED_MODEL_ID] {
            let paths = self.model_paths(id)?;
            result.push(ModelStatus {
                id: id.to_owned(),
                revision: paths.manifest.revision.clone(),
                path: paths.root,
                valid: self.model_is_valid(id)?,
            });
        }
        Ok(result)
    }

    pub async fn ensure_model(&self, id: &str, offline: bool) -> Result<ModelPaths> {
        let manifest = ModelManifest::for_id(id)?;
        if id == COREML_MULTILINGUAL_ID {
            bail!("Core ML bundle has a directory layout; use ensure_coreml_model")
        }
        let root = self.ensure_manifest(manifest.clone(), offline).await?;
        Ok(ModelPaths::from_root(root, manifest))
    }

    pub async fn ensure_coreml_model(&self, offline: bool) -> Result<PathBuf> {
        self.ensure_manifest(ModelManifest::laya_multilingual_coreml(), offline)
            .await
    }

    pub async fn ensure_community_model(&self, id: &str, offline: bool) -> Result<PathBuf> {
        if !is_community(id) {
            bail!("unknown community model `{id}`")
        }
        self.ensure_manifest(ModelManifest::for_id(id)?, offline)
            .await
    }

    pub async fn ensure_manifest(&self, manifest: ModelManifest, offline: bool) -> Result<PathBuf> {
        let root = self
            .root
            .join("models")
            .join(&manifest.id)
            .join(&manifest.revision);
        reject_symlink(&self.root.join("models"))?;
        reject_symlink(&self.root.join("models").join(&manifest.id))?;
        reject_symlink(&root)?;
        crate::safe_fs::create_private_dir_all(&root)
            .with_context(|| format!("creating model cache {}", root.display()))?;

        let _lock = CacheLock::acquire(&root.join(".download.lock"))?;
        for asset in &manifest.assets {
            if !Path::new(&asset.name)
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
                || asset.name.is_empty()
            {
                bail!("unsafe model asset path: {}", asset.name)
            }
            let path = root.join(&asset.name);
            let mut parent = root.clone();
            for part in Path::new(&asset.name)
                .parent()
                .into_iter()
                .flat_map(Path::components)
            {
                parent.push(part);
                reject_symlink(&parent)?;
            }
            if manifest.id == GUTSY_CPU_ID {
                reject_symlink(&path)?;
            }
            if validate_asset_async(&path, asset).await.is_ok() {
                continue;
            }
            if let Some(bytes) = embedded_model_asset(&manifest, asset)? {
                crate::safe_fs::create_private_dir_all(
                    path.parent().context("embedded asset has no parent")?,
                )?;
                reject_symlink(&path)?;
                reject_symlink(&PathBuf::from(format!("{}.part", path.display())))?;
                atomic_write(&path, bytes)?;
                validate_asset_async(&path, asset).await?;
                continue;
            }
            crate::safe_fs::create_private_dir_all(
                path.parent().context("asset path has no parent")?,
            )?;
            if path.exists() {
                fs::remove_file(&path)
                    .with_context(|| format!("removing invalid cached asset {}", path.display()))?;
            }
            if offline {
                return Err(crate::diagnostics::error(
                    crate::diagnostics::Fault::CacheIncomplete,
                    format!(
                        "offline mode: required model asset is missing or invalid: {}",
                        path.display()
                    ),
                ));
            }
            crate::operation::stage("model_download", &format!("Downloading {}", asset.name));
            self.download_asset(&manifest, asset, &path).await?;
        }
        let manifest_path = root.join("manifest.json");
        let bytes = serde_json::to_vec_pretty(&manifest)?;
        atomic_write(&manifest_path, &bytes)?;
        Ok(root)
    }

    async fn download_asset(
        &self,
        manifest: &ModelManifest,
        asset: &AssetSpec,
        path: &Path,
    ) -> Result<()> {
        let url = format!(
            "https://huggingface.co/{}/resolve/{}/{}?download=true",
            manifest.repo, manifest.revision, asset.name
        );
        let url = asset.url.as_deref().unwrap_or(&url);
        crate::download::fetch(&self.client, url, path, asset.size, &asset.sha256, false).await?;
        crate::operation::stage(
            "verify",
            &format!("Checking {} format and hash", asset.name),
        );
        validate_asset_async(path, asset).await?;
        Ok(())
    }

    pub fn remove_model(&self, id: &str) -> Result<()> {
        let manifest = ModelManifest::for_id(id)?;
        let models = self.root.join("models");
        reject_symlink(&models)?;
        let path = self.root.join("models").join(id);
        reject_symlink(&path)?;
        let revision = path.join(&manifest.revision);
        reject_symlink(&revision)?;
        if revision.exists() && !revision.is_dir() {
            bail!(
                "managed model revision is not a directory: {}",
                revision.display()
            )
        }
        if revision.is_dir() {
            let _lock = CacheLock::acquire(&revision.join(".download.lock"))?;
            remove_owned_dir(&revision)?;
        }
        if path.exists() && !path.is_dir() {
            bail!("managed model path is not a directory: {}", path.display())
        }
        if path.is_dir() && path.read_dir()?.next().is_none() {
            fs::remove_dir(&path)?;
        }
        Ok(())
    }
}

pub(crate) fn reject_symlink(path: &Path) -> Result<()> {
    #[cfg(windows)]
    for ancestor in path.ancestors() {
        if let Ok(meta) = fs::symlink_metadata(ancestor) {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                != 0
            {
                bail!(
                    "refusing reparse point in managed cache: {}",
                    ancestor.display()
                )
            }
        }
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            bail!("refusing symlink in managed cache: {}", path.display())
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("inspecting {}", path.display())),
    }
}

pub(crate) fn remove_owned_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        crate::safe_fs::remove_owned_dir_all(path)
            .with_context(|| format!("removing managed directory {}", path.display()))
    }
    #[cfg(not(unix))]
    {
        reject_symlink(path)?;
        match fs::remove_dir_all(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => {
                Err(error).with_context(|| format!("removing managed directory {}", path.display()))
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelStatus {
    pub id: String,
    pub revision: String,
    pub path: PathBuf,
    pub valid: bool,
}

pub(crate) fn validate_asset(path: &Path, asset: &AssetSpec) -> Result<()> {
    let metadata = validate_asset_metadata(path, asset)?;
    let digest = crate::integrity::file_sha256(path)?;
    validate_asset_digest_and_format(path, asset, &metadata, &digest)
}

/// Deployment scans yield between hash reads. Drop cancels the scan itself.
pub(crate) async fn validate_asset_async(path: &Path, asset: &AssetSpec) -> Result<()> {
    let metadata = validate_asset_metadata(path, asset)?;
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    if asset.kind == "tokenizer"
        && asset.name == "onnx/fp32/tokenizer/tokenizer.json"
        && asset.size == 34_363_440
        && asset.sha256 == "d941237f7b665542273cd22102ae14fdacf54d3aaf0bd45da55022c46b4cc006"
    {
        return validate_decima_fp32_tokenizer_snapshot(path, asset).await;
    }

    let digest = crate::integrity::file_sha256_async(path).await?;
    validate_asset_digest_and_format(path, asset, &metadata, &digest)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
async fn validate_decima_fp32_tokenizer_snapshot(path: &Path, asset: &AssetSpec) -> Result<()> {
    // Verify the fixed, bounded bytes and parse the same snapshot without reopening the file.
    const CHUNK_BYTES: usize = 1024 * 1024;
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != asset.size {
        bail!("asset {} has unexpected size", path.display());
    }

    let length = usize::try_from(asset.size)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length)?;
    bytes.resize(length, 0);
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut completed = 0;
    while completed < bytes.len() {
        let end = (completed + CHUNK_BYTES).min(bytes.len());
        let count = file.read(&mut bytes[completed..end])?;
        if count == 0 {
            bail!("asset {} has unexpected size", path.display());
        }
        digest.update(&bytes[completed..completed + count]);
        completed += count;
        tokio::task::yield_now().await;
    }
    if file.read(&mut [0])? != 0 {
        bail!("asset {} has unexpected size", path.display());
    }

    validate_asset_digest(path, asset, &hex::encode(digest.finish().as_ref()))?;
    let _: serde_json::Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("parsing tokenizer {}", path.display()))?;
    Ok(())
}

fn validate_asset_metadata(path: &Path, asset: &AssetSpec) -> Result<fs::Metadata> {
    crate::security_policy::check_digest(&asset.sha256)?;
    let metadata =
        fs::metadata(path).with_context(|| format!("reading asset metadata {}", path.display()))?;
    if !metadata.is_file() || metadata.len() != asset.size {
        bail!("asset {} has unexpected size", path.display());
    }
    Ok(metadata)
}

fn validate_asset_digest_and_format(
    path: &Path,
    asset: &AssetSpec,
    metadata: &fs::Metadata,
    digest: &str,
) -> Result<()> {
    validate_asset_digest(path, asset, digest)?;
    match asset.kind.as_str() {
        "gguf" => {
            let mut file = File::open(path)?;
            let mut magic = [0_u8; 4];
            file.read_exact(&mut magic)?;
            if &magic != b"GGUF" {
                bail!("{} is not a GGUF file", path.display());
            }
        }
        "tokenizer" | "json" => {
            let file = File::open(path)?;
            let _: serde_json::Value = serde_json::from_reader(std::io::BufReader::new(file))
                .with_context(|| format!("parsing tokenizer {}", path.display()))?;
        }
        "safetensors" => {
            if metadata.len() > 64 * 1024 * 1024 {
                // The full SHA-256 above identifies this pinned asset. Avoid copying a
                // multi-GB checkpoint into heap memory solely to inspect its header.
                let mut prefix = [0_u8; 9];
                File::open(path)?.read_exact(&mut prefix)?;
                let header_len = u64::from_le_bytes(prefix[..8].try_into()?);
                if header_len == 0
                    || header_len > 100 * 1024 * 1024
                    || header_len + 8 >= metadata.len()
                    || prefix[8] != b'{'
                {
                    bail!("asset {} has an invalid safetensors header", path.display())
                }
            } else {
                let bytes = fs::read(path)?;
                safetensors::SafeTensors::deserialize(&bytes)
                    .map_err(|e| anyhow::anyhow!(e.to_string()))
                    .with_context(|| format!("parsing safetensors {}", path.display()))?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_asset_digest(path: &Path, asset: &AssetSpec, digest: &str) -> Result<()> {
    if digest != asset.sha256 {
        bail!(
            "asset {} has checksum {}, expected {}",
            path.display(),
            digest,
            asset.sha256
        );
    }
    Ok(())
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    crate::safe_fs::atomic_write(path, bytes)
}

struct CacheLock {
    path: PathBuf,
}

impl CacheLock {
    fn acquire(path: &Path) -> Result<Self> {
        reject_symlink(path)?;
        match crate::safe_fs::create_new_private(path) {
            Ok(mut file) => {
                let _ = writeln!(file, "pid={}", std::process::id());
                Ok(Self {
                    path: path.to_path_buf(),
                })
            }
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                if stale_lock(path) {
                    let _ = fs::remove_file(path);
                    return Self::acquire(path);
                }
                Err(crate::diagnostics::error(
                    crate::diagnostics::Fault::OperationBusy,
                    format!("another process is updating the cache: {}", path.display()),
                ))
            }
            Err(error) => {
                Err(error).with_context(|| format!("creating cache lock {}", path.display()))
            }
        }
    }
}

impl Drop for CacheLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn stale_lock(path: &Path) -> bool {
    let Ok(contents) = fs::read_to_string(path) else {
        return false;
    };
    let Some(pid) = contents
        .strip_prefix("pid=")
        .and_then(|value| value.trim().parse::<u32>().ok())
    else {
        return false;
    };
    #[cfg(unix)]
    {
        let result = unsafe { libc::kill(pid as i32, 0) };
        if result == 0 {
            return false;
        }
        std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        !crate::process_identity::is_active(pid)
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = pid;
        path.metadata()
            .and_then(|metadata| metadata.modified())
            .and_then(|modified| modified.elapsed().map_err(std::io::Error::other))
            .map(|age| age > std::time::Duration::from_secs(6 * 60 * 60))
            .unwrap_or(false)
    }
}
