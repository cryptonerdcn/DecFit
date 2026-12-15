use serde::Serialize;

use crate::cache::COREML_MULTILINGUAL_ID;
use crate::cache::{
    BGE_ONNX_ID, DECIDER_4B_CPU_ID, DECIDER_Q4_CPU_ID, DECIDER_SMALL_CPU_ID, KEV_4B_MLX_ID,
    KEV_MLX_ID, MINILM_INT8_ONNX_ID, MINILM_ONNX_ID, MODEL_ID, MODERNBERT_ONNX_ID, ModelManifest,
    TYPED_MODEL_ID, VON_MPS_ID, is_decider,
};
use crate::hardware::Hardware;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Profile {
    Balanced,
    Fastest,
    Quality,
}

impl Profile {
    pub fn next(self) -> Self {
        match self {
            Self::Balanced => Self::Fastest,
            Self::Fastest => Self::Quality,
            Self::Quality => Self::Balanced,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::Fastest => "Fastest",
            Self::Quality => "Quality",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BindingSpec {
    pub id: &'static str,
    pub family: &'static str,
    pub binding: &'static str,
    pub source: &'static str,
    pub license: &'static str,
    pub memory_floor_gib: u64,
    adapter: Option<Adapter>,
    pub note: &'static str,
    pub quality_evidence: &'static str,
    pub capabilities: crate::tasks::Capabilities,
    pub devices: DeviceScope,
    pub precision: &'static str,
    pub precision_by_arch: &'static [(&'static str, &'static str)],
}
impl BindingSpec {
    pub fn execution(&self) -> Option<ExecutionSpec> {
        use Adapter::*;
        let adapter = self.adapter?;
        let (runtime_owner, topology) = match adapter {
            Laya => (RuntimeOwner::LlamaLibrary, Topology::InProcess),
            Decider | Gutsy => (RuntimeOwner::LlamaLibrary, Topology::OwnedWorker),
            OnnxSpecialist | Decima | Coba | Vela => (RuntimeOwner::Onnx, Topology::InProcess),
            CoreMl => (RuntimeOwner::CoreMl, Topology::OwnedWorker),
            Python => (RuntimeOwner::PythonModel(self.id), Topology::OwnedWorker),
            NativeServer => (RuntimeOwner::NativeServer, Topology::NativeServer),
        };
        Some(ExecutionSpec {
            adapter,
            runtime_owner,
            topology,
        })
    }

    fn integrated(&self) -> bool {
        self.adapter.is_some()
    }

    pub fn precision_for_arch(&self, arch: &str) -> &'static str {
        if self.precision_by_arch.is_empty() {
            self.precision
        } else {
            self.precision_by_arch
                .iter()
                .find(|(name, _)| *name == arch)
                .map_or("unknown", |(_, precision)| *precision)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Adapter {
    Laya,
    Decider,
    Gutsy,
    OnnxSpecialist,
    Decima,
    Coba,
    Vela,
    CoreMl,
    Python,
    NativeServer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Topology {
    InProcess,
    OwnedWorker,
    NativeServer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeOwner {
    LlamaLibrary,
    Onnx,
    CoreMl,
    PythonModel(&'static str),
    NativeServer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ExecutionSpec {
    pub adapter: Adapter,
    pub runtime_owner: RuntimeOwner,
    pub topology: Topology,
}
#[derive(Debug, Clone, Copy)]
enum PlatformRoute {
    Integrated(&'static [&'static str]),
    Research(&'static [&'static str]),
}

const CPU: PlatformRoute = PlatformRoute::Integrated(&["cpu"]);
const CPU_METAL: PlatformRoute = PlatformRoute::Integrated(&["cpu", "metal"]);
const CPU_CUDA: PlatformRoute = PlatformRoute::Integrated(&["cpu", "cuda"]);
const METAL: PlatformRoute = PlatformRoute::Integrated(&["metal"]);
const NO_ROUTE: PlatformRoute = PlatformRoute::Research(&[]);

/// An upstream device can remain visible without admitting a deployment.
#[derive(Debug, Clone, Copy)]
pub struct DeviceScope {
    macos: PlatformRoute,
    windows: PlatformRoute,
    linux: PlatformRoute,
}

impl DeviceScope {
    const NONE: Self = Self::all(NO_ROUTE);

    const fn all(route: PlatformRoute) -> Self {
        Self {
            macos: route,
            windows: route,
            linux: route,
        }
    }

    const fn macos(route: PlatformRoute) -> Self {
        Self {
            macos: route,
            ..Self::NONE
        }
    }

    const fn windows(route: PlatformRoute) -> Self {
        Self {
            windows: route,
            ..Self::NONE
        }
    }

    const fn linux(route: PlatformRoute) -> Self {
        Self {
            linux: route,
            ..Self::NONE
        }
    }

    fn route(self, os: &str) -> PlatformRoute {
        match os {
            "macos" => self.macos,
            "windows" => self.windows,
            "linux" => self.linux,
            _ => NO_ROUTE,
        }
    }

    pub fn for_os(self, os: &str) -> &'static [&'static str] {
        match self.route(os) {
            PlatformRoute::Integrated(devices) | PlatformRoute::Research(devices) => devices,
        }
    }

    pub(crate) fn integrated_for_os(self, os: &str) -> &'static [&'static str] {
        match self.route(os) {
            PlatformRoute::Integrated(devices) => devices,
            PlatformRoute::Research(_) => &[],
        }
    }
}

// Source-backed bindings, not a claim that every row is installed or benchmarked.
pub const BINDINGS: &[BindingSpec] = &[
    BindingSpec {
        id: crate::cache::DECIMA_CLEAN_INT8_ID,
        family: "Decima",
        binding: "base-clean INT8 ONNX encoder + scorer / Rust CPU",
        source: "https://huggingface.co/amyrmahdy/decima-base-clean",
        license: "Apache-2.0 contributions; mmBERT MIT; inherited Gemma tokenizer terms",
        memory_floor_gib: 4,
        adapter: Some(Adapter::Decima),
        note: "Fixed clean checkpoint; native two-stage CPU graphs and ordinal head. 512 question+state tokens, 64 option tokens; overflow rejected. Model-card language scope, task quality unknown.",
        quality_evidence: "upstream clean training-data claim; local task quality and calibration unknown",
        capabilities: crate::tasks::Capabilities::decision(
            true,
            "https://huggingface.co/amyrmahdy/decima-base-clean",
            crate::tasks::DECIMA_LIMITS,
        ),
        devices: DeviceScope::all(CPU),
        precision: "INT8 graphs; native ordinal head",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: crate::cache::DECIMA_CLEAN_FP32_ID,
        family: "Decima",
        binding: "base-clean FP32 ONNX encoder + scorer / Rust CPU",
        source: "https://huggingface.co/amyrmahdy/decima-base-clean",
        license: "Apache-2.0 contributions; mmBERT MIT; inherited Gemma tokenizer terms",
        memory_floor_gib: 4,
        adapter: Some(Adapter::Decima),
        note: "Same source clean checkpoint as INT8, independent precision route. Native encoder/scorer and ordinal head; fixed complete option cache. 512 question+state tokens; overflow rejected.",
        quality_evidence: "independent precision binding; quality/calibration and INT8 equivalence need separate evidence",
        capabilities: crate::tasks::Capabilities::decision(
            true,
            "https://huggingface.co/amyrmahdy/decima-base-clean",
            crate::tasks::DECIMA_LIMITS,
        ),
        devices: DeviceScope::all(CPU),
        precision: "FP32 graphs; native ordinal head",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: MODEL_ID,
        family: "Laya",
        binding: "GGUF Q8_0 + Rust head / CPU, Metal",
        source: "https://huggingface.co/Weidows/laya-multilingual-GGUF",
        license: "see upstream model card",
        memory_floor_gib: 8,
        adapter: Some(Adapter::Laya),
        note: "Native DecFit path. General typed-decision quality is unvalidated.",
        quality_evidence: "general typed-decision quality unknown; multilingual base checkpoint",
        capabilities: crate::tasks::Capabilities::decision(
            true,
            "https://huggingface.co/Weidows/laya-multilingual-GGUF",
            crate::tasks::LAYA_LIMITS,
        ),
        devices: DeviceScope {
            macos: CPU_METAL,
            windows: CPU_CUDA,
            linux: PlatformRoute::Research(&["cpu"]),
        },
        precision: "Q8_0 base; FP32 Rust head",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: TYPED_MODEL_ID,
        family: "Laya",
        binding: "GGUF Q8_0 + Rust head / CPU, Metal",
        source: "https://huggingface.co/fr0stbit3/laya-typed-decisions-gguf",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: Some(Adapter::Laya),
        note: "Typed-decisions specialist checkpoint; English; generalization and calibration need evaluation.",
        quality_evidence: "specialist checkpoint; general task quality and calibration not independently measured",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/fr0stbit3/laya-typed-decisions-gguf",
            crate::tasks::LAYA_LIMITS,
        ),
        devices: DeviceScope {
            macos: CPU_METAL,
            windows: CPU_CUDA,
            linux: PlatformRoute::Research(&["cpu"]),
        },
        precision: "Q8_0 base; FP32 Rust head",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "laya-multilingual-mlx",
        family: "Laya",
        binding: "MLX FP16 / Metal",
        source: "https://huggingface.co/aac6fef/laya-multilingual-mlx",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "Apple Silicon route documented upstream; DecFit packaging and parity pending.",
        quality_evidence: "upstream parity report; not measured by DecFit",
        capabilities: crate::tasks::Capabilities::decision(
            true,
            "https://huggingface.co/aac6fef/laya-multilingual-mlx",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(PlatformRoute::Research(&["metal"])),
        precision: "FP16",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "laya-typed-decisions-mlx",
        family: "Laya",
        binding: "MLX FP16 / Metal",
        source: "https://huggingface.co/aac6fef/laya-typed-decisions-mlx",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "Specialized checkpoint upstream; DecFit MLX packaging is pending.",
        quality_evidence: "upstream parity report; not measured by DecFit",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/aac6fef/laya-typed-decisions-mlx",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(PlatformRoute::Research(&["metal"])),
        precision: "FP16",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: COREML_MULTILINGUAL_ID,
        family: "Laya",
        binding: "Core ML FP16 / CPU only",
        source: "https://huggingface.co/aac6fef/laya-multilingual-coreml",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: Some(Adapter::CoreMl),
        note: "General 1024-token Core ML path with managed Python worker. CPU-only policy; GPU placement remains unverified.",
        quality_evidence: "30-question runtime consistency probe; general task accuracy unknown",
        capabilities: crate::tasks::Capabilities::decision(
            true,
            "https://huggingface.co/aac6fef/laya-multilingual-coreml",
            crate::tasks::COREML_LIMITS,
        ),
        devices: DeviceScope::macos(CPU),
        precision: "FP16",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "laya-typed-decisions-coreml",
        family: "Laya",
        binding: "Core ML FP16 / CPU + GPU",
        source: "https://huggingface.co/aac6fef/laya-typed-decisions-coreml",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "Published 1024-token specialized bundle; not yet run or integrated by DecFit.",
        quality_evidence: "upstream conversion fixtures; general task accuracy not measured by DecFit",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/aac6fef/laya-typed-decisions-coreml",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(PlatformRoute::Research(&["cpu", "metal"])),
        precision: "FP16",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "laya-multilingual-coreml-ane-fp16",
        family: "Laya",
        binding: "Core ML ANE FP16 / CPU + ANE",
        source: "https://huggingface.co/aac6fef/laya-multilingual-coreml-ane",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "B1/L96 only. M4 Pro local inference observed; ANE placement and parity on this host unverified.",
        quality_evidence: "upstream 59/59 fitting parity; not a task-quality claim",
        capabilities: crate::tasks::Capabilities::decision(
            true,
            "https://huggingface.co/aac6fef/laya-multilingual-coreml-ane",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(PlatformRoute::Research(&["cpu", "ane"])),
        precision: "FP16",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "laya-multilingual-coreml-ane-w8",
        family: "Laya",
        binding: "Core ML ANE W8 palette / CPU + ANE",
        source: "https://huggingface.co/aac6fef/laya-multilingual-coreml-ane-w8",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "B1/L96 approximate W8 weights, FP16 compute; host placement/parity and warning audit pending.",
        quality_evidence: "unknown on a common task set",
        capabilities: crate::tasks::Capabilities::decision(
            true,
            "https://huggingface.co/aac6fef/laya-multilingual-coreml-ane-w8",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(PlatformRoute::Research(&["cpu", "ane"])),
        precision: "W8 palette; FP16 compute",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "laya-typed-decisions-apple",
        family: "Laya",
        binding: "laya-apple / MLX + gated ANE",
        source: "https://github.com/tc3oliver/laya-apple",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "MLX route; hybrid ANE needs local build and calibration on M4 Pro. Prebuilt artifact is M4 Max/macOS 26 only.",
        quality_evidence: "unknown on a common task set",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://github.com/tc3oliver/laya-apple",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(PlatformRoute::Research(&["metal", "ane"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-2b-mps",
        family: "Decider",
        binding: "v11 PyTorch / MPS",
        source: "https://huggingface.co/Mapika/decider-2b",
        license: "Apache-2.0",
        memory_floor_gib: 16,
        adapter: None,
        note: "Qwen3.5 2B; MPS eager path upstream. Model and protocol integration untested by DecFit.",
        quality_evidence: "upstream held-out results; not measured by DecFit",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/Mapika/decider-2b",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(PlatformRoute::Research(&["metal"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-2b-v11-gguf-q4-metal",
        family: "Decider",
        binding: "GGUF Q4_K_M / Metal",
        source: "https://huggingface.co/Mapika/decider-2b-GGUF",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "1.27 GB GGUF exists; custom option-logit readout required. Upstream HTTP server remains Torch-only.",
        quality_evidence: "unknown on a common task set",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/Mapika/decider-2b-GGUF",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(PlatformRoute::Research(&["metal"])),
        precision: "Q4_K_M",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: DECIDER_Q4_CPU_ID,
        family: "Decider",
        binding: "v11 GGUF Q4_K_M / CPU",
        source: "https://huggingface.co/Mapika/decider-2b-GGUF",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: Some(Adapter::Decider),
        note: "Managed Decider 1.6.0 GGUF option-logit path; bundled precompiled CPU runtime; no user compiler; English, 3072 state-token and 4096 row-token limits; quality unknown locally.",
        quality_evidence: "upstream Q4 regression only; DecFit task quality unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/Mapika/decider-2b-GGUF",
            crate::tasks::BRANCH_LIMITS,
        ),
        devices: DeviceScope {
            macos: CPU,
            windows: CPU,
            linux: PlatformRoute::Research(&["cpu"]),
        },
        precision: "Q4_K_M",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: VON_MPS_ID,
        family: "Von",
        binding: "1.2 weights, 1.3 runtime / MPS",
        source: "https://huggingface.co/wfzyx/von",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: Some(Adapter::Python),
        note: "395M English model; 1.2 weights with managed 1.3.1 SDK, chains off and overflow refused; local quality unknown.",
        quality_evidence: "unknown on a common task set",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/wfzyx/von",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(METAL),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: DECIDER_SMALL_CPU_ID,
        family: "Decider",
        binding: "0.8B GGUF Q8_0 / CPU",
        source: "https://huggingface.co/Mapika/decider-0.8b",
        license: "Apache-2.0",
        memory_floor_gib: 6,
        adapter: Some(Adapter::Decider),
        note: "Fixed 0.8B checkpoint and audited Q8 conversion; managed precompiled CPU runtime. English; 3072 state tokens, 4096 row tokens.",
        quality_evidence: "unknown on a common task set",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/Mapika/decider-0.8b",
            crate::tasks::BRANCH_LIMITS,
        ),
        devices: DeviceScope {
            macos: CPU,
            windows: CPU_CUDA,
            linux: PlatformRoute::Research(&["cpu"]),
        },
        precision: "Q8_0",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: DECIDER_4B_CPU_ID,
        family: "Decider",
        binding: "4B v2.1 GGUF Q4_K_M / CPU",
        source: "https://huggingface.co/Mapika/decider-4b-GGUF",
        license: "Apache-2.0",
        memory_floor_gib: 16,
        adapter: Some(Adapter::Decider),
        note: "Fixed official Q4 weights and per-type temperatures; shared native CPU runtime. English; 3072 state tokens, 4096 row tokens. General quality unknown.",
        quality_evidence: "32 fixed rule records: 25/32 choice; general quality and calibration unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/Mapika/decider-4b-GGUF",
            crate::tasks::BRANCH_LIMITS,
        ),
        devices: DeviceScope {
            macos: CPU,
            windows: CPU,
            linux: PlatformRoute::Research(&["cpu"]),
        },
        precision: "Q4_K_M",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: KEV_MLX_ID,
        family: "Kev",
        binding: "0.8B MLX backbone / CPU head",
        source: "https://huggingface.co/jaredpalmer/kev-0.8b",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: Some(Adapter::Python),
        note: "Fixed base, LoRA adapter and pointer head. MLX Metal backbone, Torch CPU head; one exact-state prefix cache and bounded batches that keep each request layout. English; 3072 state tokens, 4096 row tokens.",
        quality_evidence: "unknown on a common task set",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/jaredpalmer/kev-0.8b",
            crate::tasks::BRANCH_LIMITS,
        ),
        devices: DeviceScope::macos(METAL),
        precision: "BF16 backbone; FP32 CPU head",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: KEV_4B_MLX_ID,
        family: "Kev",
        binding: "4B MLX BF16 backbone / CPU head",
        source: "https://huggingface.co/jaredpalmer/kev-4b",
        license: "Apache-2.0",
        memory_floor_gib: 24,
        adapter: Some(Adapter::Python),
        note: "Fixed Qwen3.5 4B base, LoRA and 256-dimension pointer head; shared MLX adapter, exact-state cache and bounded independent request graphs. English; 3072 state tokens, 4096 row tokens. Tested on 48 GiB M4 Pro only.",
        quality_evidence: "32 fixed rule records: 23/32 choice; general quality and calibration unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/jaredpalmer/kev-4b",
            crate::tasks::BRANCH_LIMITS,
        ),
        devices: DeviceScope::macos(METAL),
        precision: "BF16 backbone; FP32 CPU head",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: MINILM_ONNX_ID,
        family: "MiniLM",
        binding: "L6 FP32 ONNX / Rust CPU session",
        source: "https://huggingface.co/cross-encoder/ms-marco-MiniLM-L6-v2",
        license: "Apache-2.0",
        memory_floor_gib: 4,
        adapter: Some(Adapter::OnnxSpecialist),
        note: "English query/document rerank; raw relevance logits. 512 tokens per pair, 32 pairs, 8192 request tokens; no truncation. CPU only.",
        quality_evidence: "general retrieval quality unknown on this host",
        capabilities: crate::tasks::Capabilities::specialist(
            false,
            false,
            "https://huggingface.co/cross-encoder/ms-marco-MiniLM-L6-v2",
        ),
        devices: DeviceScope::all(CPU),
        precision: "FP32",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: MODERNBERT_ONNX_ID,
        family: "ModernBERT",
        binding: "Large FP32 ONNX / Rust CPU session",
        source: "https://huggingface.co/MoritzLaurer/ModernBERT-large-zeroshot-v2.0",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: Some(Adapter::OnnxSpecialist),
        note: "English NLI classification: exclusive or independent labels. 512 tokens per pair, 32 labels, 8192 request tokens; no truncation. CPU only.",
        quality_evidence: "general classification quality and calibration unknown on this host",
        capabilities: crate::tasks::Capabilities::specialist(
            true,
            false,
            "https://huggingface.co/MoritzLaurer/ModernBERT-large-zeroshot-v2.0",
        ),
        devices: DeviceScope::all(CPU),
        precision: "FP32",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: BGE_ONNX_ID,
        family: "BGE",
        binding: "v2-m3 FP32 ONNX / Rust CPU session",
        source: "https://huggingface.co/BAAI/bge-reranker-v2-m3/tree/953dc6f6f85a1b2dbfca4c34a2796e7dde08d41e",
        license: "Apache-2.0",
        memory_floor_gib: 12,
        adapter: Some(Adapter::OnnxSpecialist),
        note: "Multilingual query/document rerank; fixed community FP32 graph with original tokenizer and independent Torch check. 512 tokens per pair, 32 pairs, 8192 request tokens; no truncation. CPU only; tested on 48 GiB M4 Pro only. Memory gate is preliminary.",
        quality_evidence: "40 synthetic language cases: Chinese/Japanese/mixed probe improved over MiniLM; general quality and calibration unknown",
        capabilities: crate::tasks::Capabilities::specialist(
            false,
            true,
            "https://huggingface.co/BAAI/bge-reranker-v2-m3/tree/953dc6f6f85a1b2dbfca4c34a2796e7dde08d41e",
        ),
        devices: DeviceScope {
            macos: CPU,
            windows: CPU,
            linux: PlatformRoute::Research(&["cpu"]),
        },
        precision: "FP32",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: MINILM_INT8_ONNX_ID,
        family: "MiniLM",
        binding: "L6 ARM64 INT8 ONNX / Rust CPU session",
        source: "https://huggingface.co/cross-encoder/ms-marco-MiniLM-L6-v2",
        license: "Apache-2.0",
        memory_floor_gib: 4,
        adapter: Some(Adapter::OnnxSpecialist),
        note: "Separate English rerank precision: 23.2 MB graph, lower measured process RSS, slower than FP32 on this M4 Pro. Raw scores differ from FP32. Same pair/request bounds; tested on 48 GiB only.",
        quality_evidence: "42 fixed short/long synthetic cases: MRR unchanged, nDCG slightly higher; general retrieval quality and calibration unknown",
        capabilities: crate::tasks::Capabilities::specialist(
            false,
            false,
            "https://huggingface.co/cross-encoder/ms-marco-MiniLM-L6-v2",
        ),
        devices: DeviceScope::all(CPU),
        precision: "INT8 on ARM64; UINT8 AVX2 on x86_64",
        precision_by_arch: &[("aarch64", "INT8"), ("x86_64", "UINT8 AVX2")],
    },
    BindingSpec {
        id: "modernbert-large-classify-int8-onnx-cpu",
        family: "ModernBERT",
        binding: "Large int8 ONNX / CPU candidate",
        source: "https://huggingface.co/MoritzLaurer/ModernBERT-large-zeroshot-v2.0",
        license: "Apache-2.0",
        memory_floor_gib: 4,
        adapter: None,
        note: "Fixed 398 MB graph ran on M4 Pro CPU; 6 small cases kept the top index with changed logits. Full managed lifecycle is pending.",
        quality_evidence: "6-case quantization probe; general classification quality unknown",
        capabilities: crate::tasks::Capabilities::specialist(
            true,
            false,
            "https://huggingface.co/MoritzLaurer/ModernBERT-large-zeroshot-v2.0",
        ),
        devices: DeviceScope::all(PlatformRoute::Research(&["cpu"])),
        precision: "INT8",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-2b-vision-mps",
        family: "Decider",
        binding: "v5 Vision FP16 / MPS",
        source: "https://huggingface.co/Mapika/decider-2b-vision",
        license: "Apache-2.0",
        memory_floor_gib: 16,
        adapter: Some(Adapter::Python),
        note: "Single PNG/JPEG and text choice. MPS model and logits, CPU processor. 512 context tokens, 1536 input tokens; 2 MiB/262144 pixels; 2..10 options. v5 text weights; no truncation or CPU operator fallback.",
        quality_evidence: "3 synthetic color cases only; general visual quality unknown",
        capabilities: crate::tasks::Capabilities::vision(
            "https://huggingface.co/Mapika/decider-2b-vision",
            true,
        ),
        devices: DeviceScope::macos(METAL),
        precision: "FP16",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "kev-4b-qwen3-mps",
        family: "Kev",
        binding: "Qwen3 4B LoRA + head / MPS",
        source: "https://huggingface.co/jaredpalmer/kev-4b/tree/qwen3",
        license: "Apache-2.0",
        memory_floor_gib: 32,
        adapter: None,
        note: "Archived Qwen3 tag; upstream M5 test reports faster than current Qwen3.5. Base, adapter and head need pinning.",
        quality_evidence: "unknown on a common task set",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/jaredpalmer/kev-4b/tree/qwen3",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::macos(PlatformRoute::Research(&["metal"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "semif-4b-mlx",
        family: "Qwen / SemIf",
        binding: "MLX / Metal",
        source: "https://github.com/TheoLeeCJ/SemIf-OpenJev/blob/master/docs/APPLE_SILICON.md",
        license: "MIT adapter; Apache-2.0 base",
        memory_floor_gib: 24,
        adapter: None,
        note: "Generic typed-logit adapter on frozen Qwen3.5-4B, not separately trained decision weights.",
        quality_evidence: "unknown on a common task set",
        capabilities: crate::tasks::Capabilities::unknown(),
        devices: DeviceScope::macos(PlatformRoute::Research(&["metal"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
];

pub(crate) fn bindings() -> impl Iterator<Item = &'static BindingSpec> {
    BINDINGS
        .iter()
        .chain(NEW_RESEARCH_BINDINGS)
        .chain(LINUX_BINDINGS)
        .chain(WINDOWS_BINDINGS)
}

pub fn binding(id: &str) -> Option<&'static BindingSpec> {
    bindings().find(|entry| entry.id == id)
}

// Additional source-reviewed routes. Integration and acceptance are binding-specific.
const NEW_RESEARCH_BINDINGS: &[BindingSpec] = &[
    BindingSpec {
        id: crate::cache::COBA_CPU_ID,
        family: "coba",
        binding: "150M ternary packed ONNX / Rust CPU",
        source: "https://huggingface.co/ollaya-dev/coba-150m-ternary/tree/b5f7c77b93bc83559b1549c32026ee834a23280f",
        license: "Apache-2.0; Ettin MIT; retained training-data attribution",
        memory_floor_gib: 4,
        adapter: Some(Adapter::Coba),
        note: "Fixed packed graph and shared ONNX Runtime CPU; English short-input C/N/S. Complete 512-token rows, 192-token head, 48-token options; truncation and special-token rewriting rejected. Publisher benchmark includes in-domain data; independent general quality and float-checkpoint parity unknown.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::COBA_CAPABILITIES,
        devices: DeviceScope {
            macos: CPU,
            windows: CPU,
            linux: CPU,
        },
        precision: "packed ternary encoder/head; 4-bit embeddings",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decision-2.0-kai-0.6b-gguf-q8-cpu",
        family: "Decision 2.0",
        binding: "Kai 0.6B GGUF Q8 CPU (research)",
        source: "https://huggingface.co/vllm-sr/Decision-2.0-Kai-0.6B-GGUF/tree/633669dbe862e28d6b11c24bf097ea47ac4bd841",
        license: "Apache-2.0",
        memory_floor_gib: 4,
        adapter: None,
        note: "Exact official Q8 failed to load in the fixed b11946 Mac CPU binary: expected 320 tensors, loaded 310. Server source contains Decision2 dispatch, but this artifact is not compatible. A verified precompiled compatible loader and independent numerical/input acceptance are required; no source-build fallback.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/vllm-sr/Decision-2.0-Kai-0.6B-GGUF/tree/633669dbe862e28d6b11c24bf097ea47ac4bd841",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::all(PlatformRoute::Research(&["cpu"])),
        precision: "Q8_0",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: crate::cache::JULIA_CPU_ID,
        family: "Julia",
        binding: "144M GGUF Q8_0 / native CPU",
        source: "https://huggingface.co/ggml-org/Julia-1-GGUF/tree/1e6b48a6983d7467f8eedc2cb0d21267b5fc052d",
        license: "Apache-2.0 contributions; mmBERT MIT; inherited Gemma tokenizer terms",
        memory_floor_gib: 2,
        adapter: Some(Adapter::NativeServer),
        note: "Fixed Julia Q8 and independent llama.cpp b11946 CPU server. Automatic native deployment; canonical text, strict 512 row/256 head/48 option limits; upstream architecture context8192 is separate research. Wrapper protocol reference is separate from author float parity and task quality; peak memory unknown.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::JULIA_CAPABILITIES,
        devices: DeviceScope::all(CPU),
        precision: "Q8_0",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: crate::cache::VELA_CPU_ID,
        family: "Vela",
        binding: "0.3B FP32 ONNX / Rust CPU decisions and extraction",
        source: "https://huggingface.co/vllm-sr/Vela-2.0-0.3B/tree/d6f03aa9baca4f9017fa8f8e9c2764d3bed3f409",
        license: "Apache-2.0 contributions; Gemma tokenizer terms",
        memory_floor_gib: 4,
        adapter: Some(Adapter::Vela),
        note: "Fixed FP32 graph, Rust schema/typed-part compiler and author type temperatures. 8192 complete tokens, 32 questions; overflow rejected. C/N/S plus raw-text Span/Set at /v1/extract; original Unicode codepoint offsets, explicit/default author thresholds and strict request bounds. Windows of long text are not integrated. Full third-party tokenizer terms remain in cache. Task quality unknown.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities {
            language: "17 publisher-listed languages; local task quality unknown",
            language_scope: &["en", "zh", "ja", "multi"],
            language_source: "https://huggingface.co/vllm-sr/Vela-2.0-0.3B/tree/d6f03aa9baca4f9017fa8f8e9c2764d3bed3f409",
            ..crate::tasks::VELA_CAPABILITIES
        },
        devices: DeviceScope::all(CPU),
        precision: "FP32",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "gliner2.5-multi-decide-torch-cpu",
        family: "GLiNER",
        binding: "287M multilingual Torch / CPU research",
        source: "https://huggingface.co/fastino/GLiNER2.5-multi-Decide/tree/e173bca1f0c4217d7a55b3b0c705d5ece8a0218d",
        license: "Apache-2.0",
        memory_floor_gib: 4,
        adapter: None,
        note: "Dynamic-label single/multi-label classification; not a complete C/N/S protocol. No published ONNX graph found in the checked snapshot. Precompiled runtime/adapter and Chinese/Japanese task evidence pending.",
        quality_evidence: "unknown; published displayed benchmark is English",
        capabilities: crate::tasks::Capabilities {
            tasks: &["classify"],
            input: "text",
            modalities: &["text"],
            language: "upstream scope; independent task quality unknown",
            language_scope: &["en", "zh", "ja", "multi"],
            language_source: "https://huggingface.co/fastino/GLiNER2.5-multi-Decide/tree/e173bca1f0c4217d7a55b3b0c705d5ece8a0218d",
            endpoint: "/v1/classify",
            score_semantics: "upstream decision contract; native adapter and probability contract pending",
            ..crate::tasks::Capabilities::unknown()
        },
        devices: DeviceScope::all(PlatformRoute::Research(&["cpu"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "cj-medical-torch-cpu",
        family: "CJ-Medical",
        binding: "322M Chinese medical / CPU research",
        source: "https://huggingface.co/bbldCVer-hf/CJ-Medical/tree/1ae360b3ec9927622dd82f1430f0111f292ee17f",
        license: "Apache-2.0",
        memory_floor_gib: 4,
        adapter: None,
        note: "Chinese medical decision weights and head/config are public. Compare tensor names, tokenizer, head and calibration with Laya before reuse. Domain evidence does not establish general or clinical reliability. No DecFit package or inference acceptance.",
        quality_evidence: "unknown on this host; domain-specific publisher evidence only",
        capabilities: crate::tasks::Capabilities {
            tasks: &["choice", "noul", "score"],
            input: "text",
            modalities: &["text"],
            language: "upstream scope; independent task quality unknown",
            language_scope: &["zh"],
            language_source: "https://huggingface.co/bbldCVer-hf/CJ-Medical/tree/1ae360b3ec9927622dd82f1430f0111f292ee17f",
            endpoint: "/v1/systemone",
            score_semantics: "upstream decision contract; native adapter and probability contract pending",
            ..crate::tasks::Capabilities::unknown()
        },
        devices: DeviceScope::all(PlatformRoute::Research(&["cpu"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "frida-decisions-int8-onnx-cpu",
        family: "FRIDA",
        binding: "823M INT8 ONNX / CPU research",
        source: "https://huggingface.co/ai-forever/FRIDA-Decisions/tree/e8fc105679af2ab44e4c2e52b65d29db58166083",
        license: "MIT",
        memory_floor_gib: 8,
        adapter: None,
        note: "Russian-first T5 encoder with packed rows and custom C/N/S/ranking head. Graph alone is 1257200228 bytes. Default state crop 384 tokens, trained range 512. Adapter, full package, crop policy and task evidence pending.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities {
            tasks: &["choice", "noul", "score"],
            input: "text",
            modalities: &["text"],
            language: "upstream scope; independent task quality unknown",
            language_scope: &["ru"],
            language_source: "https://huggingface.co/ai-forever/FRIDA-Decisions/tree/e8fc105679af2ab44e4c2e52b65d29db58166083",
            endpoint: "/v1/systemone",
            score_semantics: "upstream decision contract; native adapter and probability contract pending",
            ..crate::tasks::Capabilities::unknown()
        },
        devices: DeviceScope::all(PlatformRoute::Research(&["cpu"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "arc-decide-0.4b-onnx-cpu",
        family: "arc-decide",
        binding: "0.4B stateful ONNX / CPU research",
        source: "https://huggingface.co/Arc53/arc-decide-0.4b-v0.2/tree/cb32fe9190a78aed4291fd8e8f087628dc5053df",
        license: "MIT",
        memory_floor_gib: 4,
        adapter: None,
        note: "CPU-first routing/relevance/grounding controls, including English/Spanish/Chinese/Russian. Requires external graph data, state/cache reset, readout and question-specific temperatures. Choice 2–16; Score 3/4 levels. No DecFit lifecycle acceptance.",
        quality_evidence: "unknown; publisher reports task-specific regressions versus 0.6B",
        capabilities: crate::tasks::Capabilities {
            tasks: &["choice", "noul", "score"],
            input: "text",
            modalities: &["text"],
            language: "upstream scope; independent task quality unknown",
            language_scope: &["en", "es", "zh", "ru", "multi"],
            language_source: "https://huggingface.co/Arc53/arc-decide-0.4b-v0.2/tree/cb32fe9190a78aed4291fd8e8f087628dc5053df",
            endpoint: "/v1/systemone",
            score_semantics: "upstream decision contract; native adapter and probability contract pending",
            ..crate::tasks::Capabilities::unknown()
        },
        devices: DeviceScope::all(PlatformRoute::Research(&["cpu"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "clef-text-0.6b-coreml",
        family: "Clef",
        binding: "0.70B Core ML / Apple research",
        source: "https://huggingface.co/FluidInference/clef-text-0.6b-coreml/tree/3c61a60954478ef385aa42d67d5764642dcc9135",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "Joint schema head; Swift/Core ML host and fixed buckets, up to 16 questions/96 options. Selected assets exceed 1.4 GB. Helper distribution, actual CPU/GPU/ANE placement and numeric evidence pending; publisher M5 results are not this host.",
        quality_evidence: "unknown; publisher reports conversion answer flips",
        capabilities: crate::tasks::Capabilities {
            tasks: &["choice", "noul", "score"],
            input: "text",
            modalities: &["text"],
            language: "upstream scope; independent task quality unknown",
            language_scope: &[],
            language_source: "https://huggingface.co/FluidInference/clef-text-0.6b-coreml/tree/3c61a60954478ef385aa42d67d5764642dcc9135",
            endpoint: "/v1/systemone",
            score_semantics: "upstream decision contract; native adapter and probability contract pending",
            ..crate::tasks::Capabilities::unknown()
        },
        devices: DeviceScope::NONE,
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "intern-decision-0.8b-coreml",
        family: "Intern-Decision",
        binding: "0.8B text-only Core ML / Apple research",
        source: "https://huggingface.co/FluidInference/intern-decision-0.8b-coreml/tree/08239aad89500d02d91fdf34e38bf50777b4866b",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "Published conversion is text-only despite multimodal upstream weights. Joint head, up to 16 fields and fixed buckets. Swift helper, retained notices, package and actual device inference pending. No inherited vision support.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities {
            tasks: &["choice", "noul", "score"],
            input: "text",
            modalities: &["text"],
            language: "upstream scope; independent task quality unknown",
            language_scope: &[],
            language_source: "https://huggingface.co/FluidInference/intern-decision-0.8b-coreml/tree/08239aad89500d02d91fdf34e38bf50777b4866b",
            endpoint: "/v1/systemone",
            score_semantics: "upstream decision contract; native adapter and probability contract pending",
            ..crate::tasks::Capabilities::unknown()
        },
        devices: DeviceScope::NONE,
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "h2o-lightning-4b-gguf-q4-cpu",
        family: "H2O Lightning",
        binding: "4B GGUF Q4_K_M / CPU research",
        source: "https://huggingface.co/h2oai/h2o-lightning-4b-gguf/tree/ff38e4448f584d30c140799e6e3f150dace64e23",
        license: "Apache-2.0",
        memory_floor_gib: 12,
        adapter: None,
        note: "Fixed 2708808736-byte Q4 GGUF passed real Mac CPU C/N/S on the independent b11946 server. No DecFit install path: strict prompt/token budgets, NFC and native-versus-shim probability semantics need an adapter. Vision and Box are separate; other OS and quality unknown.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities {
            tasks: &["choice", "noul", "score"],
            input: "text",
            modalities: &["text"],
            language: "upstream scope; independent task quality unknown",
            language_scope: &[],
            language_source: "https://huggingface.co/h2oai/h2o-lightning-4b-gguf/tree/ff38e4448f584d30c140799e6e3f150dace64e23",
            endpoint: "/v1/systemone",
            score_semantics: "upstream decision contract; native adapter and probability contract pending",
            ..crate::tasks::Capabilities::unknown()
        },
        devices: DeviceScope::all(PlatformRoute::Research(&["cpu"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
];

const LINUX_BINDINGS: &[BindingSpec] = &[
    BindingSpec {
        id: "kev-4b-torch-fp32-cpu",
        family: "Kev",
        binding: "4B Torch FP32 / CPU (research)",
        source: "https://huggingface.co/jaredpalmer/kev-4b/tree/6cfce5c2fa4b4bd64026336ab649c5ca78857d52",
        license: "Apache-2.0",
        memory_floor_gib: 20,
        adapter: None,
        note: "Fixed tensor headers give an FP32 weight lower bound of 18,769,319,936 bytes, above N100 total RAM before graphs and reserve. Full weights and CPU inference unverified; quantization is a separate research path.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/jaredpalmer/kev-4b/tree/6cfce5c2fa4b4bd64026336ab649c5ca78857d52",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::linux(PlatformRoute::Research(&["cpu"])),
        precision: "FP32",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-2b-vision-torch-fp32-cpu",
        family: "Decider Vision",
        binding: "2B vision Torch FP32 / CPU (research)",
        source: "https://huggingface.co/Mapika/decider-2b-vision/tree/863e290863655f1d6b69324d77d09ac972d21609",
        license: "Apache-2.0",
        memory_floor_gib: 12,
        adapter: None,
        note: "Fixed tensor header gives 8,852,966,656 FP32 weight bytes; with 4 GiB reserve this exceeded available RAM during preparation. Owned partial download stopped; no CPU model load or vision inference. Other precisions unverified.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::vision(
            "https://huggingface.co/Mapika/decider-2b-vision/tree/863e290863655f1d6b69324d77d09ac972d21609",
            false,
        ),
        devices: DeviceScope::linux(PlatformRoute::Research(&["cpu"])),
        precision: "FP32",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: crate::cache::KEV_CPU_ID,
        family: "Kev",
        binding: "0.8B Torch FP32 / CPU",
        source: "https://huggingface.co/jaredpalmer/kev-0.8b/tree/9a45d25eb2ab761841196625383fa1dff0e56c1e",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: Some(Adapter::Python),
        note: "Fixed upstream Torch CPU, merged LoRA, eager attention, fused=false, cuda_graphs=false; bounded independent request graphs. Linux precision differs from Mac MLX BF16; no interchangeable-backend claim.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/jaredpalmer/kev-0.8b/tree/9a45d25eb2ab761841196625383fa1dff0e56c1e",
            crate::tasks::BRANCH_LIMITS,
        ),
        devices: DeviceScope::linux(CPU),
        precision: "FP32",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: crate::cache::VON_CPU_ID,
        family: "Von",
        binding: "1.2 weights / 1.3.1 SDK / Torch FP32 CPU",
        source: "https://huggingface.co/wfzyx/von/tree/43bbca0fb17f424539416ee8eb3de33cfc3dacf3",
        license: "Apache-2.0",
        memory_floor_gib: 6,
        adapter: Some(Adapter::Python),
        note: "Fixed upstream OptionMarkerBackend CPU FP32; chains disabled. N100 process swap observed; swap-free capacity unverified, manual selection available. Private precompiled Python and CPU wheels; no user development tools. General quality and calibration unknown.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/wfzyx/von/tree/43bbca0fb17f424539416ee8eb3de33cfc3dacf3",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::linux(CPU),
        precision: "FP32",
        precision_by_arch: &[],
    },
];

const WINDOWS_BINDINGS: &[BindingSpec] = &[
    BindingSpec {
        id: crate::cache::GUTSY_CPU_ID,
        family: "Gutsy",
        binding: "0.8B v0.4 GGUF Q8_0 / CPU",
        source: "https://huggingface.co/kouhxp/gutsy/tree/f9995fe26a337f1a4ea3f1a5ed38c9799e5a8f63",
        license: "Apache-2.0",
        memory_floor_gib: 6,
        adapter: Some(Adapter::Gutsy),
        note: "Windows x86_64 CPU only; fixed shared native runtime; new runtime and OS isolation need their own acceptance; no user Python. English-only, 8192 row tokens, 64 questions, 16 options; no shortlist or prefix reuse. Author reject/calibration semantics preserved. Quality and calibration quality unknown.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::GUTSY_CAPABILITIES,
        devices: DeviceScope::windows(CPU),
        precision: "Q8_0",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-0.8b-gguf-q4-cuda",
        family: "Decider",
        binding: "0.8B GGUF Q4_K_M / CUDA (research)",
        source: "https://huggingface.co/mradermacher/decider-0.8b-GGUF/tree/001df41ddc126176cab96c8aec9ada45008fbe62",
        license: "Apache-2.0",
        memory_floor_gib: 6,
        adapter: None,
        note: "RTX 4090 inference observed, but maximum public probability delta from CPU was 0.0508 on four packets, above the declared 0.01 gate. Choices matched on this small set; raw-logit/upstream correctness and general quality unknown. CPU binding remains available.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/mradermacher/decider-0.8b-GGUF/tree/001df41ddc126176cab96c8aec9ada45008fbe62",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cuda"])),
        precision: "Q4_K_M",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-2b-v11-gguf-q4-cuda",
        family: "Decider",
        binding: "2B v11 GGUF Q4_K_M / CUDA (research)",
        source: "https://huggingface.co/Mapika/decider-2b-GGUF/tree/ff2e5e687327eda9ac34e9a3ca84d3f400672c87",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "RTX 4090 inference observed, but maximum public probability delta from CPU was 0.0155 on four packets, above the declared 0.01 gate. Choices matched; official numerical reference and wider acceptance pending. CPU binding remains available.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/Mapika/decider-2b-GGUF/tree/ff2e5e687327eda9ac34e9a3ca84d3f400672c87",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cuda"])),
        precision: "Q4_K_M",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-4b-v2.1-gguf-q4-cuda",
        family: "Decider",
        binding: "4B v2.1 GGUF Q4_K_M / CUDA (research)",
        source: "https://huggingface.co/Mapika/decider-4b-GGUF/tree/b79f09d9ba7837f1b744295ea267b55d08e958ec",
        license: "Apache-2.0",
        memory_floor_gib: 16,
        adapter: None,
        note: "RTX 4090 inference observed, but maximum public probability delta from CPU was 0.0215 on four packets, above the declared 0.01 gate. Choices matched; official numerical reference and wider acceptance pending. CPU binding remains available.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/Mapika/decider-4b-GGUF/tree/b79f09d9ba7837f1b744295ea267b55d08e958ec",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cuda"])),
        precision: "Q4_K_M",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-0.8b-gguf-q4-cpu",
        family: "Decider",
        binding: "0.8B GGUF Q4_K_M / CPU",
        source: "https://huggingface.co/mradermacher/decider-0.8b-GGUF/tree/001df41ddc126176cab96c8aec9ada45008fbe62",
        license: "Apache-2.0",
        memory_floor_gib: 6,
        adapter: Some(Adapter::Decider),
        note: "Windows resource option: 529 MB weights, fixed community conversion of the existing 0.8B checkpoint. English. Quantization can change decisions; local task quality and calibration unknown.",
        quality_evidence: "unknown on this Windows host",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/mradermacher/decider-0.8b-GGUF/tree/001df41ddc126176cab96c8aec9ada45008fbe62",
            crate::tasks::BRANCH_LIMITS,
        ),
        devices: DeviceScope::windows(CPU),
        precision: "Q4_K_M",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-2b-v11-gguf-q8-cpu",
        family: "Decider",
        binding: "2B v11 GGUF Q8_0 / CPU or CUDA",
        source: "https://huggingface.co/Mapika/decider-2b-GGUF/tree/ff2e5e687327eda9ac34e9a3ca84d3f400672c87",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: Some(Adapter::Decider),
        note: "Windows higher-precision quantization option: official 2.01 GB Q8 weights, same v11 checkpoint and calibration as Q4. English; local task quality unknown. CPU remains the default.",
        quality_evidence: "unknown on this Windows host",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/Mapika/decider-2b-GGUF/tree/ff2e5e687327eda9ac34e9a3ca84d3f400672c87",
            crate::tasks::BRANCH_LIMITS,
        ),
        devices: DeviceScope::windows(CPU_CUDA),
        precision: "Q8_0",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-4b-v2.1-gguf-q8-cpu",
        family: "Decider",
        binding: "4B v2.1 GGUF Q8_0 / CPU or CUDA",
        source: "https://huggingface.co/Mapika/decider-4b-GGUF/tree/b79f09d9ba7837f1b744295ea267b55d08e958ec",
        license: "Apache-2.0",
        memory_floor_gib: 16,
        adapter: Some(Adapter::Decider),
        note: "Windows higher-precision quantization option: official 4.48 GB Q8 weights and matching per-type temperatures. English. Increased download and memory; local quality advantage unknown.",
        quality_evidence: "unknown on this Windows host",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/Mapika/decider-4b-GGUF/tree/b79f09d9ba7837f1b744295ea267b55d08e958ec",
            crate::tasks::BRANCH_LIMITS,
        ),
        devices: DeviceScope::windows(CPU_CUDA),
        precision: "Q8_0",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "jevk5-4b-v0.3-gguf-q4",
        family: "JevK5",
        binding: "GGUF Q4_K_M / CPU, CUDA (research)",
        source: "https://huggingface.co/alibiserikbay/JevK5-GGUF/tree/ec67b0bfce5119a8b11a2cdb430bb43e3fa3e82a",
        license: "Apache-2.0",
        memory_floor_gib: 16,
        adapter: None,
        note: "Published 2.71 GB GGUF for llama.cpp. SemIf prompts, answer readout, 1.22 temperature and knockout handling need a separate Rust adapter. Decider protocol must not be reused as if equivalent.",
        quality_evidence: "unknown on this Windows host",
        capabilities: crate::tasks::Capabilities::unknown(),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cpu", "cuda"])),
        precision: "Q4_K_M",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "jevk5-9b-v0.3.3-gguf-q5",
        family: "JevK5",
        binding: "GGUF Q5_K_M / CPU, CUDA (research)",
        source: "https://huggingface.co/alibiserikbay/JevK5-GGUF/tree/ec67b0bfce5119a8b11a2cdb430bb43e3fa3e82a",
        license: "Apache-2.0",
        memory_floor_gib: 24,
        adapter: None,
        note: "Published 6.47 GB weights; potential larger NVIDIA/CPU route. Matching v0.3.3 configuration, SemIf protocol, calibration and full Windows acceptance pending.",
        quality_evidence: "unknown on this Windows host",
        capabilities: crate::tasks::Capabilities::unknown(),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cpu", "cuda"])),
        precision: "Q5_K_M",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "startlux-0.8b-gguf-q8",
        family: "StartLux",
        binding: "GGUF Q8_0 / CPU, CUDA (research)",
        source: "https://huggingface.co/startlux-models/StartLux-Decision-0.8B-Q8_0-GGUF/tree/50adbd33032110de2454d01328cfb26a2ba4f113",
        license: "CC-BY-NC-4.0 weights; Apache-2.0 code",
        memory_floor_gib: 6,
        adapter: None,
        note: "Published 812 MB GGUF. Weights permit non-commercial use with attribution; commercial use needs a separate upstream license. Matching Rust prompt/readout adapter and Windows acceptance pending.",
        quality_evidence: "unknown on this Windows host",
        capabilities: crate::tasks::Capabilities::unknown(),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cpu", "cuda"])),
        precision: "Q8_0",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-12b-v2-cuda",
        family: "Decider",
        binding: "BF16 / Torch CUDA (research)",
        source: "https://huggingface.co/Mapika/decider-12b/tree/8ac1efa708b71b86ae33b01d2a8d7a3ddcb48e66",
        license: "upstream card: Apache-2.0; Gemma base terms require review",
        memory_floor_gib: 32,
        adapter: None,
        note: "About 24 GB BF16 weights before runtime/state overhead; RTX 4090 24 GiB has no verified capacity margin. Gemma chat layout differs from the integrated plain Qwen protocol. Windows wheel distribution and device/quality checks pending.",
        quality_evidence: "unknown on this Windows host",
        capabilities: crate::tasks::Capabilities::unknown(),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cuda"])),
        precision: "BF16",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-35b-a3b-nvfp4",
        family: "Decider",
        binding: "NVFP4 / Blackwell (research)",
        source: "https://huggingface.co/Mapika/decider-35b-a3b-nvfp4/tree/798555c06e419c4638c9ebd06c78ed8b5e92c868",
        license: "Apache-2.0",
        memory_floor_gib: 32,
        adapter: None,
        note: "Upstream NVFP4 route targets Blackwell, with about 19.6 GB weights. RTX 4090 is Ada, not a validated native NVFP4 device. A complete precompiled Windows runtime and DecFit integration are absent.",
        quality_evidence: "unknown on this Windows host",
        capabilities: crate::tasks::Capabilities::unknown(),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cuda"])),
        precision: "NVFP4",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "kev-0.8b-cuda",
        family: "Kev",
        binding: "Torch / CUDA (research)",
        source: "https://github.com/jaredpalmer/kev/tree/84847f0a883d900f7de5b7a57eaa341ca7f9a6b4",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "Upstream Torch model exists. Windows Python/Torch wheel distribution, CUDA state cache, head device and protocol parity are not verified. Mac MLX evidence does not apply.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://github.com/jaredpalmer/kev/tree/84847f0a883d900f7de5b7a57eaa341ca7f9a6b4",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cuda"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "kev-4b-cuda",
        family: "Kev",
        binding: "Torch / CUDA (research)",
        source: "https://huggingface.co/jaredpalmer/kev-4b/tree/6cfce5c2fa4b4bd64026336ab649c5ca78857d52",
        license: "Apache-2.0",
        memory_floor_gib: 16,
        adapter: None,
        note: "Fixed 4B adapter exists. Windows runtime, bounded batch transport, full VRAM peak and numeric parity are not verified.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/jaredpalmer/kev-4b/tree/6cfce5c2fa4b4bd64026336ab649c5ca78857d52",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cuda"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "von-1.2-cuda",
        family: "Von",
        binding: "SDK / Torch CUDA (research)",
        source: "https://huggingface.co/wfzyx/von/tree/43bbca0fb17f424539416ee8eb3de33cfc3dacf3",
        license: "Apache-2.0",
        memory_floor_gib: 8,
        adapter: None,
        note: "Mac adapter forces MPS. Windows SDK/wheel bundle, CUDA tensors, offline install and typed API acceptance are pending.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::decision(
            false,
            "https://huggingface.co/wfzyx/von/tree/43bbca0fb17f424539416ee8eb3de33cfc3dacf3",
            crate::tasks::UNKNOWN_DECISION_LIMITS,
        ),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cuda"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
    BindingSpec {
        id: "decider-2b-vision-cuda",
        family: "Decider",
        binding: "Torch CUDA vision (research)",
        source: "https://huggingface.co/Mapika/decider-2b-vision/tree/863e290863655f1d6b69324d77d09ac972d21609",
        license: "Apache-2.0",
        memory_floor_gib: 16,
        adapter: None,
        note: "Windows processor and precompiled Torch bundle are pending. All model parameters and logits must be CUDA; image/API and numeric acceptance are not verified.",
        quality_evidence: "unknown",
        capabilities: crate::tasks::Capabilities::vision(
            "https://huggingface.co/Mapika/decider-2b-vision/tree/863e290863655f1d6b69324d77d09ac972d21609",
            false,
        ),
        devices: DeviceScope::windows(PlatformRoute::Research(&["cuda"])),
        precision: "unknown",
        precision_by_arch: &[],
    },
];

// Immutable model repository revisions for research rows. They are evidence,
// not a DecFit-managed install manifest; research rows remain non-installable.
fn research_revision(id: &str) -> Option<&'static str> {
    match id {
        "decision-2.0-kai-0.6b-gguf-q8-cpu" => Some("633669dbe862e28d6b11c24bf097ea47ac4bd841"),
        "julia-1-gguf-q8-cpu" => Some("1e6b48a6983d7467f8eedc2cb0d21267b5fc052d"),
        "vela-2.0-onnx-cpu" => Some("d6f03aa9baca4f9017fa8f8e9c2764d3bed3f409"),
        "gliner2.5-multi-decide-torch-cpu" => Some("e173bca1f0c4217d7a55b3b0c705d5ece8a0218d"),
        "cj-medical-torch-cpu" => Some("1ae360b3ec9927622dd82f1430f0111f292ee17f"),
        "frida-decisions-int8-onnx-cpu" => Some("e8fc105679af2ab44e4c2e52b65d29db58166083"),
        "arc-decide-0.4b-onnx-cpu" => Some("cb32fe9190a78aed4291fd8e8f087628dc5053df"),
        "clef-text-0.6b-coreml" => Some("3c61a60954478ef385aa42d67d5764642dcc9135"),
        "intern-decision-0.8b-coreml" => Some("08239aad89500d02d91fdf34e38bf50777b4866b"),
        "h2o-lightning-4b-gguf-q4-cpu" => Some("ff38e4448f584d30c140799e6e3f150dace64e23"),
        "kev-4b-torch-fp32-cpu" => Some("6cfce5c2fa4b4bd64026336ab649c5ca78857d52"),
        "decider-2b-vision-torch-fp32-cpu" => Some("863e290863655f1d6b69324d77d09ac972d21609"),
        "decider-0.8b-gguf-q4-cuda" => Some("001df41ddc126176cab96c8aec9ada45008fbe62"),
        "decider-2b-v11-gguf-q4-cuda" => Some("ff2e5e687327eda9ac34e9a3ca84d3f400672c87"),
        "decider-4b-v2.1-gguf-q4-cuda" => Some("b79f09d9ba7837f1b744295ea267b55d08e958ec"),
        "jevk5-4b-v0.3-gguf-q4" | "jevk5-9b-v0.3.3-gguf-q5" => {
            Some("ec67b0bfce5119a8b11a2cdb430bb43e3fa3e82a")
        }
        "startlux-0.8b-gguf-q8" => Some("50adbd33032110de2454d01328cfb26a2ba4f113"),
        "decider-12b-v2-cuda" => Some("8ac1efa708b71b86ae33b01d2a8d7a3ddcb48e66"),
        "decider-35b-a3b-nvfp4" => Some("798555c06e419c4638c9ebd06c78ed8b5e92c868"),
        "minilm-l6-rerank-int8-onnx-cpu" => Some("233902d25c440f23af6f7d6e94d2946bac0bee0a"),
        "modernbert-large-classify-int8-onnx-cpu" => {
            Some("a51e07b524299e309dd2b88d48b0cfa2bd9ec598")
        }
        "decider-2b-vision-mps" => Some("863e290863655f1d6b69324d77d09ac972d21609"),
        "laya-multilingual-mlx" => Some("ba40c87fcb357f1643d04d71323af9cdc3b9e591"),
        "laya-typed-decisions-mlx" => Some("28416e78cb26a239a4eabaa2e084904ec5e6cacb"),
        "laya-multilingual-coreml" => Some("8139e9089273319512c730218903784074133187"),
        "laya-typed-decisions-coreml" => Some("28d24fa8d67a3264556b23391ec6c3fd98573056"),
        "laya-multilingual-coreml-ane-fp16" => Some("39d6a9b3d0f67f06da74fbade6121ea134cbdb21"),
        "laya-multilingual-coreml-ane-w8" => Some("7503714810747a879b1e310074a9398bc573e739"),
        "decider-2b-mps" => Some("533964dae8be954c5b5e19fa4948e48408094c1e"),
        "decider-2b-v11-gguf-q4-metal" => Some("ff2e5e687327eda9ac34e9a3ca84d3f400672c87"),
        "von-1.2-mps" => Some("43bbca0fb17f424539416ee8eb3de33cfc3dacf3"),
        "kev-4b-qwen3-mps" => Some("c4bfa11b0dc07691884f2d97f1c4c4c05c92e416"),
        "semif-4b-mlx" => Some("851bf6e806efd8d0a36b00ddf55e13ccb7b8cd0a"),
        _ => None,
    }
}

#[derive(Debug, Serialize)]
pub struct Candidate {
    pub selection: Option<crate::recommendation::SelectionFit>,
    pub resource_budget: ResourceBudget,
    pub verification: Verification,
    pub id: &'static str,
    pub family: &'static str,
    pub binding: &'static str,
    pub source: &'static str,
    pub license: &'static str,
    pub revision: Option<String>,
    pub status: &'static str,
    pub hardware_fit: &'static str,
    pub integration: &'static str,
    pub compatible: bool,
    pub download_bytes: Option<u64>,
    pub minimum_memory_gib: Option<u64>,
    pub minimum_disk_gib: u64,
    pub quality_evidence: &'static str,
    pub latency_evidence: &'static str,
    pub limitation: String,
    pub reason: String,
    pub capabilities: crate::tasks::Capabilities,
    pub devices: &'static [&'static str],
    pub precision: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ResourceBudget {
    pub policy: &'static str,
    pub host_ram_gate_gib: u64,
    pub system_reserve_gib: u64,
    pub model_download_bytes: Option<u64>,
    pub unified_memory_peak_bytes: Option<u64>,
    pub body_asset_bytes: Option<u64>,
    pub head_asset_bytes: Option<u64>,
    pub kv_state_peak_bytes: Option<u64>,
    pub temporary_graph_peak_bytes: Option<u64>,
    pub queued_requests_peak_bytes: Option<u64>,
    pub runtime_service_peak_bytes: Option<u64>,
    pub components: &'static str,
    pub limitation: &'static str,
}
#[derive(Debug, Serialize)]
pub struct Verification {
    pub tested_host: &'static str,
    pub tested_os: &'static str,
    pub minimum_os_status: &'static str,
    pub numeric_parity: &'static str,
    pub quality: &'static str,
    pub calibration: &'static str,
}

fn disk_floor_gib(spec: &BindingSpec, download: Option<u64>) -> u64 {
    let policy_floor = disk_policy_gib(spec);
    // Allow temporary model copies, runtime extraction/cache, and disk reserve.
    // Runtime allocation is a policy allowance; current space is rechecked during deployment.
    download.map_or(policy_floor, |n| {
        policy_floor.max((2 * n).div_ceil(1024 * 1024 * 1024) + 4)
    })
}

fn disk_policy_gib(spec: &BindingSpec) -> u64 {
    if spec.id == KEV_4B_MLX_ID {
        26
    } else if matches!(
        spec.id,
        VON_MPS_ID
            | KEV_MLX_ID
            | crate::cache::KEV_CPU_ID
            | crate::cache::VON_CPU_ID
            | "decider-2b-vision-mps"
    ) {
        14
    } else if spec.id == DECIDER_4B_CPU_ID {
        12
    } else if is_decider(spec.id) {
        9
    } else if spec.id == COREML_MULTILINGUAL_ID {
        6
    } else {
        2
    }
}

fn linux_research_reason(id: &str) -> Option<&'static str> {
    match id {
        MODEL_ID | TYPED_MODEL_ID | DECIDER_SMALL_CPU_ID | DECIDER_Q4_CPU_ID => Some(
            "Linux CPU inference and lifecycle passed; Mac CPU comparison exceeds the fixed 1e-3 numeric gate. Research only; backend interchangeability is unverified",
        ),
        BGE_ONNX_ID => Some(
            "Linux adapter implemented; N100 has 15.37 GiB RAM, below the unchanged 16 GiB admission gate. Real Linux inference and larger hosts remain unverified",
        ),
        DECIDER_4B_CPU_ID => Some(
            "Linux adapter implemented; N100 has 15.37 GiB RAM, below the unchanged 20 GiB admission gate. Real Linux inference and larger hosts remain unverified",
        ),
        "kev-4b-torch-fp32-cpu" => Some(
            "CPU FP32 weight lower bound exceeds N100 total RAM; full weights and inference unverified. Research only",
        ),
        "decider-2b-vision-torch-fp32-cpu" => Some(
            "CPU FP32 weights plus 4 GiB reserve exceed available RAM observed during preparation; no CPU inference. Research only",
        ),
        _ => None,
    }
}

fn linux_tested(spec: &BindingSpec) -> bool {
    !spec.devices.integrated_for_os("linux").is_empty()
        || matches!(
            spec.id,
            MODEL_ID | TYPED_MODEL_ID | DECIDER_SMALL_CPU_ID | DECIDER_Q4_CPU_ID
        )
}

fn linux_numeric_evidence(id: &str) -> &'static str {
    match id {
        MINILM_ONNX_ID | MODERNBERT_ONNX_ID => {
            "fixed Linux x86_64 / Mac CPU cases passed 1e-4; limited task inputs, not upstream truth"
        }
        MINILM_INT8_ONNX_ID => {
            "fixed x86_64 UINT8 AVX2 graph; Mac ARM64 uses a different graph. Cross-graph scores differ; no interchangeable-backend claim"
        }
        MODEL_ID | TYPED_MODEL_ID | DECIDER_SMALL_CPU_ID | DECIDER_Q4_CPU_ID => {
            "fixed Mac CPU comparison exceeded 1e-3; remains research"
        }
        crate::cache::KEV_CPU_ID | crate::cache::VON_CPU_ID => {
            "3 fixed three-type packets matched independent upstream CPU FP32 references exactly on N100; quality/calibration unknown; Mac precision is separate"
        }
        _ => "see Linux binding evidence; no parity claim",
    }
}

fn windows_cuda_experiment(id: &str) -> bool {
    matches!(
        id,
        "decider-0.8b-gguf-q4-cuda"
            | "decider-2b-v11-gguf-q4-cuda"
            | "decider-4b-v2.1-gguf-q4-cuda"
    )
}

/// Binding compatibility is separate from OS-policy qualification and host fit.
pub fn enhanced_binding_runtime_review_reason(os: &str, id: &str) -> Option<&'static str> {
    if os != "macos" {
        return None;
    }
    match id {
        KEV_MLX_ID | KEV_4B_MLX_ID => Some(
            "The fixed MLX package exits with SIGTRAP during normal import under the current worker policy on the recorded Mac. The cause is unknown. Kev MLX deployment is blocked; hardware suitability is separate.",
        ),
        VON_MPS_ID => Some(
            "The fixed Von MPS binding exits with SIGTRAP at torch.backends.mps.is_available() before model loading under the current worker policy on the recorded Mac. The internal cause is unknown. Deployment is blocked pending compatibility review; hardware suitability is separate.",
        ),
        crate::cache::VISION_MPS_ID => Some(
            "The fixed Vision MPS binding exits with SIGTRAP during its SDK import block under the current worker policy on the recorded Mac, before its main MPS check or model loading. The internal cause is unknown. Deployment is blocked pending compatibility review; hardware suitability is separate.",
        ),
        COREML_MULTILINGUAL_ID => Some(
            "The fixed Core ML CPU binding exits with SIGTRAP during native model startup under the current worker policy on the recorded Mac, inside the _MLModelProxy constructor. Readiness and prediction are not reached. The internal cause is unknown. Deployment is blocked pending compatibility review; ONNX and native CPU routes are separate.",
        ),
        _ => None,
    }
}

/// Current compatibility of an exact binding and requested execution device.
/// CPU admission is independent of the historical Metal route in BindingSpec.
pub fn enhanced_binding_device_runtime_review_reason(
    os: &str,
    id: &str,
    device: &str,
) -> Option<&'static str> {
    enhanced_binding_runtime_review_reason(os, id).or_else(|| {
        (os == "macos" && matches!(id, MODEL_ID | TYPED_MODEL_ID) && device == "metal")
            .then_some("Laya Metal is REVIEW: MTLCreateSystemDefaultDevice exits with SIGTRAP before model loading under the current worker policy on the recorded Mac. The internal cause is unknown. Select CPU before deployment; no automatic retry or permission change is used.")
    })
}

/// Compatibility losses recorded under confinement do not block managed mode.
pub fn binding_runtime_review_reason_for(
    os: &str,
    id: &str,
    mode: crate::config::IsolationMode,
) -> Option<&'static str> {
    if mode == crate::config::IsolationMode::Require {
        enhanced_binding_runtime_review_reason(os, id)
    } else {
        None
    }
}
pub fn binding_device_runtime_review_reason_for(
    os: &str,
    id: &str,
    device: &str,
    mode: crate::config::IsolationMode,
) -> Option<&'static str> {
    if mode == crate::config::IsolationMode::Require {
        enhanced_binding_device_runtime_review_reason(os, id, device)
    } else {
        None
    }
}
/// Devices offered by the selected policy, independent of historical evidence.
pub fn deployment_devices_for(
    spec: &BindingSpec,
    os: &str,
    mode: crate::config::IsolationMode,
) -> &'static [&'static str] {
    if binding_runtime_review_reason_for(os, spec.id, mode).is_some() {
        &[]
    } else if mode == crate::config::IsolationMode::Require
        && os == "macos"
        && matches!(spec.id, MODEL_ID | TYPED_MODEL_ID)
    {
        &["cpu"]
    } else {
        spec.devices.for_os(os)
    }
}

fn fit_for(
    spec: &BindingSpec,
    hardware: &Hardware,
    mode: crate::config::IsolationMode,
    integrated: bool,
    disk_floor: u64,
    runtime_unavailable: bool,
) -> &'static str {
    if !hardware.is_apple_silicon() && !hardware.is_windows_x64() && !hardware.is_linux_x64() {
        "MOCK"
    } else if !integrated && !hardware.is_apple_silicon() {
        "CANDIDATE"
    } else if hardware.memory_gib.unwrap_or(0) < spec.memory_floor_gib + 4
        || runtime_unavailable
        || hardware.disk_free_gib.unwrap_or(0) < disk_floor
        || (is_decider(spec.id) && hardware.decider_bundle_error.is_some())
    {
        "REVIEW"
    } else if integrated
        && (binding_runtime_review_reason_for(hardware.os, spec.id, mode).is_some()
            || isolation_review_reason(hardware.os, mode).is_some())
    {
        "REVIEW"
    } else if integrated {
        "READY"
    } else {
        "CANDIDATE"
    }
}

fn isolation_review_reason(os: &str, mode: crate::config::IsolationMode) -> Option<&'static str> {
    (mode == crate::config::IsolationMode::Require)
        .then(|| crate::worker_sandbox::review_reason_for_platform(os))
        .flatten()
}
pub fn candidates(hardware: &Hardware) -> Vec<Candidate> {
    candidates_for(hardware, crate::config::IsolationMode::Managed)
}
fn bindings_for(hardware: &Hardware) -> impl Iterator<Item = &'static BindingSpec> {
    BINDINGS
        .iter()
        .chain(NEW_RESEARCH_BINDINGS.iter())
        .chain(if hardware.is_windows_x64() {
            WINDOWS_BINDINGS.iter()
        } else {
            [].iter()
        })
        .chain(if hardware.is_linux_x64() {
            LINUX_BINDINGS.iter()
        } else {
            [].iter()
        })
}

pub fn candidates_for(hardware: &Hardware, mode: crate::config::IsolationMode) -> Vec<Candidate> {
    bindings_for(hardware)
        .map(|spec| candidate(spec, hardware, mode).0)
        .collect()
}

pub(crate) fn candidate_for(
    id: &str,
    hardware: &Hardware,
    mode: crate::config::IsolationMode,
) -> Option<(Candidate, Option<ModelManifest>)> {
    bindings_for(hardware)
        .find(|spec| spec.id == id)
        .map(|spec| candidate(spec, hardware, mode))
}

pub(crate) fn candidate(
    spec: &BindingSpec,
    hardware: &Hardware,
    mode: crate::config::IsolationMode,
) -> (Candidate, Option<ModelManifest>) {
    let manifest = spec
        .adapter
        .and_then(|_| ModelManifest::for_id(spec.id).ok());
    let download_bytes = manifest
        .as_ref()
        .map(|m| m.assets.iter().map(|a| a.size).sum());
    let disk_floor = disk_floor_gib(spec, download_bytes);
    let integrated = if hardware.is_windows_x64() || hardware.is_linux_x64() {
        !spec.devices.integrated_for_os(hardware.os).is_empty()
    } else {
        spec.integrated()
    };
    let owner = spec.execution().map(|execution| execution.runtime_owner);
    let native_runtime_error = hardware.native_runtime_error.as_ref().filter(|_| {
        hardware.is_windows_x64()
            || (hardware.is_linux_x64()
                && !matches!(owner, Some(RuntimeOwner::Onnx | RuntimeOwner::NativeServer)))
    });
    let onnx_runtime_error = hardware
        .onnx_runtime_error
        .as_ref()
        .filter(|_| owner == Some(RuntimeOwner::Onnx));
    let hardware_fit = fit_for(
        spec,
        hardware,
        mode,
        integrated,
        disk_floor,
        native_runtime_error.is_some() || onnx_runtime_error.is_some(),
    );
    let compatible = hardware_fit == "READY";
    let reason = match hardware_fit {
        _ if hardware.is_apple_silicon() && spec.id == "decision-2.0-kai-0.6b-gguf-q8-cpu" => "Fixed Mac CPU b11946 rejected the official Kai Q8: expected 320 tensors, loaded 310; compatible precompiled runtime pending".to_owned(),
        _ if hardware.is_linux_x64() && linux_research_reason(spec.id).is_some() => linux_research_reason(spec.id).unwrap().to_owned(),
        "REVIEW" if native_runtime_error.is_some() => native_runtime_error.unwrap().clone(),
        "MOCK" => "inference is not implemented on this platform".to_owned(),
        "REVIEW" if is_decider(spec.id) && hardware.decider_bundle_error.is_some() => {
            hardware
                .decider_bundle_error
                .clone()
                .unwrap_or_else(|| "Decider precompiled bundle is unavailable".into())
        }
        "REVIEW" if onnx_runtime_error.is_some() => onnx_runtime_error.unwrap().clone(),
        "REVIEW" if binding_runtime_review_reason_for(hardware.os, spec.id, mode).is_some() => binding_runtime_review_reason_for(hardware.os, spec.id, mode).unwrap().to_owned(),
        "REVIEW" if isolation_review_reason(hardware.os, mode).is_some() => isolation_review_reason(hardware.os, mode).unwrap().to_owned(),
        "REVIEW" => format!(
            "requires at least {} GiB RAM and {} GiB known free disk",
            spec.memory_floor_gib + 4, disk_floor
        ),
        "READY" => "integrated fixed assets and managed runtime; local inference and device are checked during deployment"
            .to_owned(),
        _ if hardware.is_linux_x64() => "Linux native integration and host validation pending; hardware suitability is separate".to_owned(),
        _ if hardware.is_windows_x64() => "this runtime binding is not integrated on Windows; model hardware suitability and alternative Windows backends require separate review".to_owned(),
        _ => "upstream Mac route exists; DecFit installation and smoke tests are pending"
            .to_owned(),
    };
    let row = Candidate {
        selection: None,
        resource_budget: ResourceBudget {
            policy: "conservative admission budget, not measured peak; one model service at a time",
            host_ram_gate_gib: spec.memory_floor_gib + 4,
            system_reserve_gib: 4,
            model_download_bytes: download_bytes,
            unified_memory_peak_bytes: None,
            body_asset_bytes: manifest.as_ref().and_then(|m| {
                let bytes = m
                    .assets
                    .iter()
                    .filter(|a| {
                        matches!(a.kind.as_str(), "gguf" | "onnx" | "safetensors" | "coreml")
                            && !a.name.contains("head")
                    })
                    .map(|a| a.size)
                    .sum::<u64>();
                (bytes > 0).then_some(bytes)
            }),
            head_asset_bytes: manifest.as_ref().map(|m| {
                m.assets
                    .iter()
                    .filter(|a| a.name.contains("head"))
                    .map(|a| a.size)
                    .sum()
            }),
            kv_state_peak_bytes: None,
            temporary_graph_peak_bytes: None,
            queued_requests_peak_bytes: None,
            runtime_service_peak_bytes: None,
            components: "model body + head + KV/state + temporary graphs + bounded queue + service + 4 GiB system reserve",
            limitation: "component peaks and worst-case combined unified peak unknown; gate does not guarantee maximum-size requests or concurrent external workloads",
        },
        verification: Verification {
            tested_host: if hardware.is_linux_x64() {
                if linux_tested(spec) {
                    "Intel N100, 15.37 GiB; binding-specific Linux evidence"
                } else {
                    "not tested as an integrated Linux binding"
                }
            } else if hardware.is_windows_x64() {
                if integrated {
                    "Intel i9-13900K, 64 GiB; binding-specific Windows evidence"
                } else if windows_cuda_experiment(spec.id) {
                    "Intel i9-13900K, 64 GiB, RTX 4090; experimental CUDA inference; consistency gate failed"
                } else {
                    "not tested as an integrated Windows binding"
                }
            } else if spec.integrated() {
                "Apple M4 Pro, 48 GiB; binding-specific evidence in docs/evidence"
            } else {
                "not tested by DecFit as an integrated binding"
            },
            tested_os: if hardware.is_linux_x64() {
                if linux_tested(spec) {
                    "Ubuntu 24.04.3 x86_64"
                } else {
                    "unknown"
                }
            } else if hardware.is_windows_x64() {
                if integrated || windows_cuda_experiment(spec.id) {
                    "Windows 11 10.0.26200"
                } else {
                    "unknown"
                }
            } else if spec.integrated() {
                "macOS 27.0"
            } else {
                "unknown"
            },
            minimum_os_status: if hardware.is_linux_x64() {
                "Ubuntu 24.04.3/N100 evidence only; other distributions, minimum ABI and CPUs unverified"
            } else if hardware.is_windows_x64() {
                "actual Windows evidence is limited to Windows 11 / i9-13900K; other systems and CPUs unverified"
            } else {
                "macOS 14 build target only; minimum system and other Apple chips unverified"
            },
            numeric_parity: if hardware.is_linux_x64() {
                linux_numeric_evidence(spec.id)
            } else {
                "see binding-specific evidence; READY is not a numeric parity claim"
            },
            quality: "unknown",
            calibration: "unknown",
        },
        capabilities: spec.capabilities,
        devices: deployment_devices_for(spec, hardware.os, mode),
        precision: spec.precision_for_arch(hardware.arch),
        id: spec.id,
        family: spec.family,
        binding: if mode == crate::config::IsolationMode::Require
            && hardware.os == "macos"
            && matches!(spec.id, MODEL_ID | TYPED_MODEL_ID)
        {
            "GGUF Q8_0 + Rust head / CPU (Metal REVIEW)"
        } else if hardware.is_linux_x64() && spec.id == MINILM_INT8_ONNX_ID {
            "ONNX UINT8 AVX2 / CPU"
        } else if hardware.is_linux_x64() && matches!(spec.id, MODEL_ID | TYPED_MODEL_ID) {
            "GGUF Q8_0 + Rust head / CPU"
        } else if hardware.is_windows_x64() && matches!(spec.id, MODEL_ID | TYPED_MODEL_ID) {
            "GGUF Q8_0 + Rust head / CPU or CUDA"
        } else if hardware.is_windows_x64() && spec.id == DECIDER_SMALL_CPU_ID {
            "0.8B GGUF Q8_0 / CPU or CUDA"
        } else if hardware.is_windows_x64() && spec.id == MINILM_INT8_ONNX_ID {
            "ONNX UINT8 AVX2 / CPU"
        } else {
            spec.binding
        },
        source: spec.source,
        license: spec.license,
        revision: manifest
            .as_ref()
            .map(|item| item.revision.clone())
            .or_else(|| research_revision(spec.id).map(str::to_owned)),
        status: hardware_fit,
        hardware_fit,
        integration: if compatible {
            "ONE-CLICK"
        } else if integrated {
            "BLOCKED"
        } else {
            "RESEARCH"
        },
        compatible,
        download_bytes,
        minimum_memory_gib: Some(spec.memory_floor_gib + 4),
        minimum_disk_gib: disk_floor,
        quality_evidence: if hardware.is_linux_x64() {
            "Linux task quality and calibration unknown; Mac results are separate evidence"
        } else if hardware.is_windows_x64() {
            "Windows task quality and calibration unknown; Mac results are separate evidence"
        } else {
            spec.quality_evidence
        },
        latency_evidence: if hardware.is_windows_x64() && windows_cuda_experiment(spec.id) {
            "measured experiment; CPU/CUDA consistency gate failed; see docs/evidence/windows-decider-options-2026-10-05.md"
        } else if integrated {
            "run decfit bench for this machine"
        } else {
            "not measured by DecFit"
        },
        limitation: match binding_device_runtime_review_reason_for(
            hardware.os,
            spec.id,
            "metal",
            mode,
        ) {
            Some(reason) if matches!(spec.id, MODEL_ID | TYPED_MODEL_ID) => {
                format!("{} {reason}", spec.note)
            }
            _ => spec.note.to_owned(),
        },
        reason,
    };
    (row, manifest)
}
