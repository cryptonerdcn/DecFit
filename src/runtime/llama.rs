use std::ffi::{CStr, CString, c_char, c_float, c_int, c_void};
use std::fs;
use std::io::{Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use libloading::Library;

use crate::config::Device;

pub(crate) const ABI_VERSION: &str = "0.8.0-dev";

#[repr(C)]
struct LlamaModel;
#[repr(C)]
struct LlamaContext;

type ProgressCallback = Option<unsafe extern "C" fn(c_float, *mut c_void) -> bool>;
type EvalCallback = Option<unsafe extern "C" fn(*mut c_void, bool, *mut c_void) -> bool>;
type AbortCallback = Option<unsafe extern "C" fn(*mut c_void) -> bool>;

#[repr(C)]
struct LlamaModelParams {
    devices: *mut *mut c_void,
    tensor_buft_overrides: *const c_void,
    n_gpu_layers: c_int,
    split_mode: c_int,
    load_mode: c_int,
    lazy_mode: c_int,
    main_gpu: c_int,
    tensor_split: *const f32,
    progress_callback: ProgressCallback,
    progress_callback_user_data: *mut c_void,
    kv_overrides: *const c_void,
    vocab_only: bool,
    check_tensors: bool,
    use_extra_bufts: bool,
    no_host: bool,
    no_alloc: bool,
    load_mtp: bool,
}

#[repr(C)]
struct LlamaContextParams {
    n_ctx: u32,
    n_batch: u32,
    n_ubatch: u32,
    n_seq_max: u32,
    n_rs_seq: u32,
    n_outputs_max: u32,
    n_outputs_max_per_seq: u32,
    n_threads: c_int,
    n_threads_batch: c_int,
    ctx_type: c_int,
    rope_scaling_type: c_int,
    pooling_type: c_int,
    attention_type: c_int,
    flash_attn_type: c_int,
    rope_freq_base: f32,
    rope_freq_scale: f32,
    yarn_ext_factor: f32,
    yarn_attn_factor: f32,
    yarn_beta_fast: f32,
    yarn_beta_slow: f32,
    yarn_orig_ctx: u32,
    defrag_thold: f32,
    cb_eval: EvalCallback,
    cb_eval_user_data: *mut c_void,
    type_k: c_int,
    type_v: c_int,
    moe_cache_size: usize,
    abort_callback: AbortCallback,
    abort_callback_data: *mut c_void,
    embeddings: bool,
    offload_kqv: bool,
    no_perf: bool,
    op_offload: bool,
    swa_full: bool,
    kv_unified: bool,
    samplers: *mut c_void,
    n_samplers: usize,
    ctx_other: *mut LlamaContext,
}

#[cfg(feature = "research-container")]
fn research_threads(params: &mut LlamaContextParams) -> Result<()> {
    if let Ok(value) = std::env::var("DECFIT_RESEARCH_THREADS") {
        let threads: i32 = value.parse()?;
        if !(1..=32).contains(&threads) {
            bail!("research thread count must be between 1 and 32")
        }
        params.n_threads = threads;
        params.n_threads_batch = threads;
    }
    tracing::info!(
        threads = params.n_threads,
        batch_threads = params.n_threads_batch,
        "research context threads"
    );
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct LlamaBatch {
    n_tokens: c_int,
    token: *mut c_int,
    embd: *mut f32,
    pos: *mut c_int,
    n_seq_id: *mut c_int,
    seq_id: *mut *mut c_int,
    logits: *mut i8,
}

type VersionFn = unsafe extern "C" fn() -> *const c_char;
type ModelDefaultParamsFn = unsafe extern "C" fn() -> LlamaModelParams;
type ContextDefaultParamsFn = unsafe extern "C" fn() -> LlamaContextParams;
type BackendLoadAllFn = unsafe extern "C" fn();
type BackendLoadAllFromPathFn = unsafe extern "C" fn(*const c_char);
type BackendInitFn = unsafe extern "C" fn();
type BackendFreeFn = unsafe extern "C" fn();
type ModelLoadFn = unsafe extern "C" fn(*const c_char, LlamaModelParams) -> *mut LlamaModel;
type ModelFreeFn = unsafe extern "C" fn(*mut LlamaModel);
type InitContextFn = unsafe extern "C" fn(*mut LlamaModel, LlamaContextParams) -> *mut LlamaContext;
type ContextU32Fn = unsafe extern "C" fn(*const LlamaContext) -> u32;
type ContextThreadsFn = unsafe extern "C" fn(*mut LlamaContext) -> i32;
type ContextFreeFn = unsafe extern "C" fn(*mut LlamaContext);
type BatchInitFn = unsafe extern "C" fn(c_int, c_int, c_int) -> LlamaBatch;
type BatchFreeFn = unsafe extern "C" fn(LlamaBatch);
type EncodeFn = unsafe extern "C" fn(*mut LlamaContext, LlamaBatch) -> c_int;
type DecodeFn = unsafe extern "C" fn(*mut LlamaContext, LlamaBatch) -> c_int;
type ModelVocabFn = unsafe extern "C" fn(*const LlamaModel) -> *const c_void;
type TokenizeFn = unsafe extern "C" fn(
    *const c_void,
    *const c_char,
    c_int,
    *mut c_int,
    c_int,
    bool,
    bool,
) -> c_int;
type VocabCountFn = unsafe extern "C" fn(*const c_void) -> c_int;
type GetMemoryFn = unsafe extern "C" fn(*const LlamaContext) -> *mut c_void;
type ClearMemoryFn = unsafe extern "C" fn(*mut c_void, bool);
type GetLogitsFn = unsafe extern "C" fn(*mut LlamaContext, c_int) -> *mut f32;
type SetEmbeddingsFn = unsafe extern "C" fn(*mut LlamaContext, bool);
type SetCausalFn = unsafe extern "C" fn(*mut LlamaContext, bool);
type SynchronizeFn = unsafe extern "C" fn(*mut LlamaContext);
type GetEmbeddingFn = unsafe extern "C" fn(*mut LlamaContext, c_int) -> *mut f32;
type ModelNEmbdOutFn = unsafe extern "C" fn(*const LlamaModel) -> c_int;
type ModelNParamsFn = unsafe extern "C" fn(*const LlamaModel) -> u64;
type LogCallback = Option<unsafe extern "C" fn(c_int, *const c_char, *mut c_void)>;
type LogSetFn = unsafe extern "C" fn(LogCallback, *mut c_void);

static LOAD_LOG: OnceLock<Mutex<String>> = OnceLock::new();

unsafe extern "C" fn capture_llama_log(
    _level: c_int,
    text: *const c_char,
    _user_data: *mut c_void,
) {
    if text.is_null() {
        return;
    }
    let message = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let _ = std::io::stderr().write_all(message.as_bytes());
    if let Ok(mut log) = LOAD_LOG.get_or_init(|| Mutex::new(String::new())).lock() {
        if log.len() < 1_000_000 {
            log.push_str(&message);
        }
    }
}

fn parse_offloaded_layers(log: &str) -> Option<(usize, usize)> {
    let (_, line) = log.rsplit_once("load_tensors: offloaded ")?;
    let pair = line.split_whitespace().next()?;
    let (offloaded, total) = pair.split_once('/')?;
    Some((offloaded.parse().ok()?, total.parse().ok()?))
}

struct Api {
    version: VersionFn,
    model: ModelApi,
    context_default_params: ContextDefaultParamsFn,
    backend_load_all: Option<BackendLoadAllFn>,
    backend_load_all_from_path: Option<BackendLoadAllFromPathFn>,
    backend_init: BackendInitFn,
    backend_free: BackendFreeFn,
    model_free: ModelFreeFn,
    init_context: InitContextFn,
    context_free: ContextFreeFn,
    actual_n_ctx: Option<ContextU32Fn>,
    actual_n_batch: Option<ContextU32Fn>,
    actual_n_ubatch: Option<ContextU32Fn>,
    actual_n_seq_max: Option<ContextU32Fn>,
    actual_n_threads: Option<ContextThreadsFn>,
    actual_n_threads_batch: Option<ContextThreadsFn>,
    batch_init: BatchInitFn,
    batch_free: BatchFreeFn,
    encode: EncodeFn,
    decode: DecodeFn,
    model_vocab: ModelVocabFn,
    vocab_count: VocabCountFn,
    tokenize: Option<TokenizeFn>,
    get_memory: GetMemoryFn,
    clear_memory: ClearMemoryFn,
    get_logits: GetLogitsFn,
    set_embeddings: SetEmbeddingsFn,
    set_causal: SetCausalFn,
    synchronize: SynchronizeFn,
    get_embedding: GetEmbeddingFn,
    model_n_embd_out: ModelNEmbdOutFn,
    model_n_params: ModelNParamsFn,
    log_set: Option<LogSetFn>,
}

enum ModelApi {
    B12020 {
        defaults: ModelDefaultParamsFn,
        load: ModelLoadFn,
    },
}

pub struct LlamaLibrary {
    _library: std::sync::Arc<Library>,
    api: Api,
    path: PathBuf,
    version: String,
    sha256: String,
}

// The C library owns the model/context and all access is serialized by the service mutex.
unsafe impl Send for LlamaLibrary {}
unsafe impl Sync for LlamaLibrary {}

impl LlamaLibrary {
    pub const CPU_PROBE_SCOPE: &'static str =
        "CPU backend discovery/init only; no model or Metal qualification";

    pub fn load(path: &Path) -> Result<Self> {
        Self::load_abi(path)
    }

    /// Compatibility entry for the Rust Decider adapter. All managed bindings
    /// now use the same fixed b12020 distribution and C ABI.
    #[allow(dead_code)]
    pub fn load_portable_decider(path: &Path) -> Result<Self> {
        super::native_decider::validate_libraries(
            path.parent().context("native library has no directory")?,
        )?;
        Self::load(path)
    }

    pub fn load_gutsy_windows(path: &Path) -> Result<Self> {
        if !cfg!(all(windows, target_arch = "x86_64")) {
            bail!("Gutsy requires Windows x86_64")
        }
        super::native_gutsy::validate_library_path(path)?;
        Self::load(path)
    }

    fn load_abi(path: &Path) -> Result<Self> {
        let sha256 = crate::integrity::file_sha256(path)?;
        // Loading a dynamic library is inherently unsafe. All symbols are resolved here and
        // the resulting function table remains valid for the lifetime of `_library`.
        #[cfg(windows)]
        let library = retained_windows_library(path)
            .with_context(|| format!("loading llama.cpp library {}", path.display()))?;
        #[cfg(not(windows))]
        let library = std::sync::Arc::new(
            unsafe { Library::new(path) }
                .with_context(|| format!("loading llama.cpp library {}", path.display()))?,
        );
        #[cfg(windows)]
        let backend_library = retained_windows_library(
            &path.parent().context("DLL has no parent")?.join("ggml.dll"),
        )?;
        #[cfg(not(windows))]
        let backend_library = library.clone();
        unsafe fn symbol<T: Copy>(library: &Library, name: &[u8]) -> Result<T> {
            let symbol = unsafe { library.get::<T>(name) }
                .map_err(|e| anyhow::anyhow!(e.to_string()))
                .with_context(|| format!("missing llama.cpp symbol {:?}", name))?;
            Ok(*symbol)
        }
        unsafe fn optional_symbol<T: Copy>(library: &Library, name: &[u8]) -> Option<T> {
            unsafe { library.get::<T>(name).ok().map(|symbol| *symbol) }
        }
        let api = unsafe {
            Api {
                version: symbol(&library, b"llama_version\0")?,
                model: ModelApi::B12020 {
                    defaults: symbol(&library, b"llama_model_default_params\0")?,
                    load: symbol(&library, b"llama_model_load_from_file\0")?,
                },
                context_default_params: symbol(&library, b"llama_context_default_params\0")?,
                backend_load_all: optional_symbol(&backend_library, b"ggml_backend_load_all\0"),
                backend_load_all_from_path: optional_symbol(
                    &backend_library,
                    b"ggml_backend_load_all_from_path\0",
                ),
                backend_init: symbol(&library, b"llama_backend_init\0")?,
                backend_free: symbol(&library, b"llama_backend_free\0")?,
                model_free: symbol(&library, b"llama_model_free\0")?,
                init_context: symbol(&library, b"llama_init_from_model\0")?,
                context_free: symbol(&library, b"llama_free\0")?,
                actual_n_ctx: optional_symbol(&library, b"llama_n_ctx\0"),
                actual_n_batch: optional_symbol(&library, b"llama_n_batch\0"),
                actual_n_ubatch: optional_symbol(&library, b"llama_n_ubatch\0"),
                actual_n_seq_max: optional_symbol(&library, b"llama_n_seq_max\0"),
                actual_n_threads: optional_symbol(&library, b"llama_n_threads\0"),
                actual_n_threads_batch: optional_symbol(&library, b"llama_n_threads_batch\0"),
                batch_init: symbol(&library, b"llama_batch_init\0")?,
                batch_free: symbol(&library, b"llama_batch_free\0")?,
                encode: symbol(&library, b"llama_encode\0")?,
                decode: symbol(&library, b"llama_decode\0")?,
                model_vocab: symbol(&library, b"llama_model_get_vocab\0")?,
                vocab_count: symbol(&library, b"llama_vocab_n_tokens\0")?,
                tokenize: optional_symbol(&library, b"llama_tokenize\0"),
                get_memory: symbol(&library, b"llama_get_memory\0")?,
                clear_memory: symbol(&library, b"llama_memory_clear\0")?,
                get_logits: symbol(&library, b"llama_get_logits_ith\0")?,
                set_embeddings: symbol(&library, b"llama_set_embeddings\0")?,
                set_causal: symbol(&library, b"llama_set_causal_attn\0")?,
                synchronize: symbol(&library, b"llama_synchronize\0")?,
                get_embedding: symbol(&library, b"llama_get_embeddings_ith\0")?,
                model_n_embd_out: symbol(&library, b"llama_model_n_embd_out\0")?,
                model_n_params: symbol(&library, b"llama_model_n_params\0")?,
                log_set: optional_symbol(&library, b"llama_log_set\0"),
            }
        };
        let version = unsafe {
            let ptr = (api.version)();
            if ptr.is_null() {
                "unknown".to_owned()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        };
        // Reject older by-value layouts before invoking a parameter-returning
        // function. A successful dlopen alone does not prove C ABI compatibility.
        if version != ABI_VERSION {
            bail!("fixed llama.cpp b12020 (0.8.0-dev) C ABI is required; found {version}")
        }
        Ok(Self {
            _library: library,
            api,
            path: path.to_path_buf(),
            version,
            sha256,
        })
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    fn loaded_identity(&self) -> serde_json::Value {
        let fixed = super::runtime_asset(crate::config::Device::Cpu).ok();
        serde_json::json!({"release":fixed.as_ref().map(|asset|asset.version),"source_commit":fixed.as_ref().map(|asset|asset.source_commit),
            "api_version":self.version,"library_sha256":self.sha256,"path":self.path,
            "evidence":"file identity captured before this process loaded the admitted library"})
    }

    pub fn runtime_info(&self, source: String, device: Device) -> super::RuntimeInfo {
        super::RuntimeInfo {
            runtime: "llama.cpp".to_owned(),
            source,
            version: Some(self.version.clone()),
            path: Some(self.path.clone()),
            platform: std::env::consts::OS.to_owned(),
            architecture: std::env::consts::ARCH.to_owned(),
            backend: device.as_str().to_owned(),
            compatible: true,
            error: None,
        }
    }

    /// Exercise native backend startup under the probe's CPU access policy.
    /// This does not load a model or qualify Metal execution.
    pub fn probe_cpu_backend(&self) -> Result<()> {
        initialize_backend(self)?;
        unsafe { (self.api.backend_free)() };
        Ok(())
    }
}
fn verified_cuda(log: &str) -> Result<()> {
    if !log.contains("CUDA0")
        || !parse_offloaded_layers(log).is_some_and(|(count, total)| total > 0 && count == total)
    {
        bail!("CUDA was requested but complete CUDA layer offload was not verified")
    }
    Ok(())
}

#[cfg(windows)]
fn retained_windows_library(path: &Path) -> Result<std::sync::Arc<Library>> {
    // GGML installs a C++ terminate handler without restoring it on unload.
    // Keep the pinned DLL and its dependencies loaded for this process lifetime.
    static LOADED: OnceLock<Mutex<std::collections::BTreeMap<PathBuf, std::sync::Arc<Library>>>> =
        OnceLock::new();
    let path = path.canonicalize()?;
    crate::platform::windows::backend_search_directory(
        path.parent().context("DLL has no parent")?,
    )?;
    let mut loaded = LOADED
        .get_or_init(|| Mutex::new(Default::default()))
        .lock()
        .map_err(|_| anyhow::anyhow!("DLL loader lock failed"))?;
    if let Some(library) = loaded.get(&path) {
        return Ok(library.clone());
    }
    let library = std::sync::Arc::new(crate::platform::windows::load_library(&path)?);
    loaded.insert(path, library.clone());
    Ok(library)
}

// The probe and model loader use the same discovery/init sequence. A successful
// symbol/ABI lookup alone does not establish backend startup compatibility.
fn initialize_backend(library: &LlamaLibrary) -> Result<()> {
    let api = &library.api;
    if let Some(log_set) = api.log_set {
        if let Ok(mut log) = LOAD_LOG.get_or_init(|| Mutex::new(String::new())).lock() {
            log.clear();
        }
        unsafe { log_set(Some(capture_llama_log), std::ptr::null_mut()) };
    }
    let runtime_dir = library
        .path
        .parent()
        .map(Path::to_path_buf)
        .context("llama.cpp library has no parent directory")?;
    let runtime_dir_c = CString::new(runtime_dir.to_string_lossy().as_bytes())?;
    #[cfg(windows)]
    crate::platform::windows::backend_search_directory(&runtime_dir)?;
    if let Some(load_all_from_path) = api.backend_load_all_from_path {
        unsafe { load_all_from_path(runtime_dir_c.as_ptr()) };
    } else if let Some(load_all) = api.backend_load_all {
        unsafe { load_all() };
    }
    unsafe { (api.backend_init)() };
    Ok(())
}

// Encoder and decoder share the fixed b12020 parameter layout and backend loader.
fn load_model(
    library: &LlamaLibrary,
    model_path: &Path,
    device: Device,
) -> Result<(*mut LlamaModel, &'static str)> {
    let api = &library.api;
    if matches!(device, Device::Metal | Device::Cuda) && api.log_set.is_none() {
        bail!("GPU execution cannot be verified: llama.cpp lacks llama_log_set")
    }
    initialize_backend(library)?;
    let model_path_c = CString::new(model_path.to_string_lossy().as_bytes())?;
    let n_gpu_layers = match device {
        Device::Cpu => 0,
        Device::Auto | Device::Metal | Device::Vulkan | Device::Cuda => -1,
    };
    // An explicit empty device list also prevents CPU contexts from retaining
    // discovered GPU backends for operator offload in newer llama.cpp builds.
    let mut cpu_devices = [std::ptr::null_mut()];
    let model = unsafe {
        match &api.model {
            ModelApi::B12020 { defaults, load } => {
                let mut params = defaults();
                params.n_gpu_layers = n_gpu_layers;
                if device == Device::Cpu {
                    params.devices = cpu_devices.as_mut_ptr();
                }
                load(model_path_c.as_ptr(), params)
            }
        }
    };
    if model.is_null() {
        unsafe { (api.backend_free)() };
        bail!(
            "llama.cpp could not load GGUF model {}",
            model_path.display()
        );
    }
    let offloaded = LOAD_LOG
        .get()
        .and_then(|log| log.lock().ok())
        .and_then(|log| parse_offloaded_layers(&log));
    let actual_device = match device {
        Device::Cpu => {
            if offloaded.is_some_and(|(count, _)| count != 0) {
                unsafe { (api.model_free)(model) };
                unsafe { (api.backend_free)() };
                bail!("CPU policy was violated: llama.cpp offloaded GPU layers")
            }
            "cpu"
        }
        Device::Metal => {
            if !offloaded.is_some_and(|(count, _)| count > 0) {
                unsafe { (api.model_free)(model) };
                unsafe { (api.backend_free)() };
                bail!("Metal was requested but llama.cpp did not report GPU layer offload")
            }
            "metal"
        }
        Device::Cuda => {
            let log = LOAD_LOG
                .get()
                .and_then(|l| l.lock().ok())
                .map(|l| l.clone())
                .unwrap_or_default();
            if let Err(error) = verified_cuda(&log) {
                unsafe {
                    (api.model_free)(model);
                    (api.backend_free)();
                }
                return Err(error);
            }
            "cuda"
        }
        _ => "unverified",
    };
    tracing::info!(
        ?offloaded,
        actual_device,
        "verified llama.cpp layer placement"
    );
    Ok((model, actual_device))
}

fn context_settings(
    api: &Api,
    context: *mut LlamaContext,
    cache_policy: &str,
) -> serde_json::Value {
    let count =
        |function: Option<ContextU32Fn>| function.map(|f| unsafe { f(context) }).filter(|n| *n > 0);
    let threads = |function: Option<ContextThreadsFn>| {
        function.map(|f| unsafe { f(context) }).filter(|n| *n > 0)
    };
    serde_json::json!({
        "evidence":"live_llama_context_getters", "environment":crate::config::execution_environment(), "n_ctx":count(api.actual_n_ctx),
        "n_batch":count(api.actual_n_batch), "n_ubatch":count(api.actual_n_ubatch),
        "n_seq_max":count(api.actual_n_seq_max), "n_threads":threads(api.actual_n_threads),
        "n_threads_batch":threads(api.actual_n_threads_batch),
        "cache_policy":cache_policy, "request_batch_policy":"one HTTP request; adapter serializes context access",
    })
}

pub struct LlamaEncoder {
    library: LlamaLibrary,
    model: *mut LlamaModel,
    context: *mut LlamaContext,
    embd: usize,
    micro_batch_tokens: usize,
    max_sequences: usize,
    actual_device: &'static str,
}

unsafe impl Send for LlamaEncoder {}
unsafe impl Sync for LlamaEncoder {}

#[derive(Debug, Clone)]
pub struct EncoderOutput {
    pub hidden: Vec<f32>,
    pub tokens: usize,
    pub width: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EncodeBatch {
    sequence_range: Range<usize>,
    token_count: usize,
}

struct PackedBatch {
    tokens: Vec<i32>,
    positions: Vec<i32>,
    sequence_ids: Vec<i32>,
}

fn plan_encode_batches(
    sequence_lengths: &[usize],
    max_tokens: usize,
    max_sequences: usize,
) -> Result<Vec<EncodeBatch>> {
    if max_tokens == 0 || max_sequences == 0 {
        bail!("llama context dimensions must be positive")
    }
    if sequence_lengths.len() > max_sequences {
        bail!(
            "request contains {} questions; maximum is {}",
            sequence_lengths.len(),
            max_sequences
        )
    }
    let total_tokens = sequence_lengths
        .iter()
        .try_fold(0usize, |total, length| total.checked_add(*length))
        .context("request token count overflowed")?;
    if total_tokens == 0 || total_tokens > max_tokens.saturating_mul(max_sequences) {
        bail!("request contains too many tokens: {total_tokens}")
    }
    for length in sequence_lengths {
        if *length > max_tokens {
            bail!("one question contains {length} tokens; maximum is {max_tokens}")
        }
    }

    let mut batches = Vec::new();
    let mut batch_start = 0usize;
    let mut batch_tokens = 0usize;
    for (sequence_id, length) in sequence_lengths.iter().copied().enumerate() {
        if length > 0 && batch_tokens > 0 && batch_tokens + length > max_tokens {
            batches.push(EncodeBatch {
                sequence_range: batch_start..sequence_id,
                token_count: batch_tokens,
            });
            batch_start = sequence_id;
            batch_tokens = 0;
        }
        batch_tokens += length;
    }
    if batch_tokens > 0 {
        batches.push(EncodeBatch {
            sequence_range: batch_start..sequence_lengths.len(),
            token_count: batch_tokens,
        });
    }
    Ok(batches)
}

fn pack_batch(sequences: &[Vec<i32>], sequence_range: Range<usize>) -> PackedBatch {
    let token_count = sequence_range
        .clone()
        .map(|sequence_id| sequences[sequence_id].len())
        .sum();
    let mut packed = PackedBatch {
        tokens: Vec::with_capacity(token_count),
        positions: Vec::with_capacity(token_count),
        sequence_ids: Vec::with_capacity(token_count),
    };
    for sequence_id in sequence_range {
        for (position, token) in sequences[sequence_id].iter().copied().enumerate() {
            packed.tokens.push(token);
            packed.positions.push(position as c_int);
            packed.sequence_ids.push(sequence_id as c_int);
        }
    }
    packed
}

impl LlamaEncoder {
    pub fn load(
        library: LlamaLibrary,
        model_path: &Path,
        device: Device,
        max_tokens: usize,
        max_sequences: usize,
    ) -> Result<Self> {
        // This encoder is shared by both Laya GGUF bindings. Reject the current
        // Mac Metal route before backend discovery, model I/O or any native call.
        crate::diagnostics::binding_device_runtime_admission(
            std::env::consts::OS,
            crate::cache::MODEL_ID,
            device.as_str(),
        )?;
        if max_tokens == 0 || max_sequences == 0 {
            bail!("llama context dimensions must be positive")
        }
        let (model, actual_device) = load_model(&library, model_path, device)?;
        let api = &library.api;
        let embd = unsafe { (api.model_n_embd_out)(model) };
        if embd <= 0 {
            unsafe { (api.model_free)(model) };
            unsafe { (api.backend_free)() };
            bail!("llama.cpp reported an invalid output embedding dimension")
        }
        let mut context_params = unsafe { (api.context_default_params)() };
        let context_tokens = max_tokens.saturating_mul(max_sequences);
        context_params.n_ctx = context_tokens as u32;
        context_params.n_batch = context_tokens as u32;
        context_params.n_ubatch = max_tokens as u32;
        context_params.n_seq_max = max_sequences as u32;
        context_params.pooling_type = 0; // LLAMA_POOLING_TYPE_NONE
        context_params.attention_type = 1; // LLAMA_ATTENTION_TYPE_NON_CAUSAL
        context_params.embeddings = true;
        if device == Device::Cpu {
            context_params.offload_kqv = false;
            context_params.op_offload = false;
        }
        #[cfg(target_os = "linux")]
        {
            let n = crate::platform::linux::threads()? as i32;
            context_params.n_threads = n;
            context_params.n_threads_batch = n;
        }
        #[cfg(feature = "research-container")]
        research_threads(&mut context_params)?;
        let context = unsafe { (api.init_context)(model, context_params) };
        if context.is_null() {
            unsafe { (api.model_free)(model) };
            unsafe { (api.backend_free)() };
            bail!("llama.cpp could not create an encoder context")
        }
        unsafe {
            (api.set_embeddings)(context, true);
            (api.set_causal)(context, false);
        }
        let params = unsafe { (api.model_n_params)(model) };
        tracing::info!(
            model_params = params,
            embedding_dim = embd,
            max_tokens,
            max_sequences,
            device = device.as_str(),
            llama_version = %library.version,
            "llama.cpp encoder loaded"
        );
        Ok(Self {
            library,
            model,
            context,
            embd: embd as usize,
            micro_batch_tokens: max_tokens,
            max_sequences,
            actual_device,
        })
    }

    pub fn actual_device(&self) -> &'static str {
        self.actual_device
    }
    pub fn execution_settings(&self) -> serde_json::Value {
        let mut settings = context_settings(
            &self.library.api,
            self.context,
            "encoder has no cross-request output or KV cache",
        );
        settings["native_runtime"] = self.library.loaded_identity();
        settings["native_device_policy"] = serde_json::json!({"selected_device":self.actual_device,
            "context_offload_disabled":self.actual_device=="cpu",
            "evidence":"fixed context configuration; OS device access is restricted separately"});
        settings
    }

    pub fn embedding_dim(&self) -> usize {
        self.embd
    }

    pub fn encode(&mut self, sequences: &[Vec<i32>]) -> Result<Vec<EncoderOutput>> {
        if sequences.is_empty() {
            return Ok(Vec::new());
        }
        let sequence_lengths = sequences.iter().map(Vec::len).collect::<Vec<_>>();
        let batches = plan_encode_batches(
            &sequence_lengths,
            self.micro_batch_tokens,
            self.max_sequences,
        )?;
        let mut outputs = (0..sequences.len())
            .map(|_| None)
            .collect::<Vec<Option<EncoderOutput>>>();

        for batch_plan in batches {
            let packed = pack_batch(sequences, batch_plan.sequence_range.clone());
            debug_assert_eq!(packed.tokens.len(), batch_plan.token_count);
            let token_capacity = c_int::try_from(batch_plan.token_count)
                .context("micro-batch token count does not fit in llama.cpp's integer range")?;
            let sequence_capacity = c_int::try_from(batch_plan.sequence_range.len())
                .context("micro-batch sequence count does not fit in llama.cpp's integer range")?;
            let mut batch =
                unsafe { (self.library.api.batch_init)(token_capacity, 0, sequence_capacity) };
            batch.n_tokens = token_capacity;
            if batch.token.is_null()
                || batch.pos.is_null()
                || batch.n_seq_id.is_null()
                || batch.seq_id.is_null()
                || batch.logits.is_null()
            {
                unsafe { (self.library.api.batch_free)(batch) };
                bail!("llama.cpp returned an incomplete batch")
            }
            for index in 0..batch_plan.token_count {
                unsafe {
                    *batch.token.add(index) = packed.tokens[index];
                    *batch.pos.add(index) = packed.positions[index];
                    *batch.n_seq_id.add(index) = 1;
                    **batch.seq_id.add(index) = packed.sequence_ids[index];
                    *batch.logits.add(index) = 1;
                }
            }
            debug_assert!(batch.n_tokens as usize <= self.micro_batch_tokens);
            let result = unsafe { (self.library.api.encode)(self.context, batch) };
            if result != 0 {
                unsafe { (self.library.api.batch_free)(batch) };
                bail!("llama_encode failed with status {result}")
            }
            unsafe { (self.library.api.synchronize)(self.context) };

            // Embeddings are owned by the llama context and can be overwritten by the next
            // llama_encode call, so copy every output before submitting another micro-batch.
            let mut output_index = 0i32;
            for sequence_id in batch_plan.sequence_range.clone() {
                let sequence = &sequences[sequence_id];
                let mut hidden = Vec::with_capacity(sequence.len() * self.embd);
                for _ in sequence {
                    let ptr =
                        unsafe { (self.library.api.get_embedding)(self.context, output_index) };
                    if ptr.is_null() {
                        unsafe { (self.library.api.batch_free)(batch) };
                        bail!("llama.cpp returned a null token embedding at output {output_index}")
                    }
                    let values = unsafe { std::slice::from_raw_parts(ptr, self.embd) };
                    hidden.extend_from_slice(values);
                    output_index += 1;
                }
                outputs[sequence_id] = Some(EncoderOutput {
                    hidden,
                    tokens: sequence.len(),
                    width: self.embd,
                });
            }
            unsafe { (self.library.api.batch_free)(batch) };
        }

        outputs
            .into_iter()
            .enumerate()
            .map(|(sequence_id, output)| {
                output.with_context(|| {
                    format!("llama.cpp did not return an embedding for question {sequence_id}")
                })
            })
            .collect()
    }
}

impl Drop for LlamaEncoder {
    fn drop(&mut self) {
        unsafe {
            if !self.context.is_null() {
                (self.library.api.context_free)(self.context);
            }
            if !self.model.is_null() {
                (self.library.api.model_free)(self.model);
            }
            (self.library.api.backend_free)();
        }
    }
}

/// Single-row decoder for the fixed Decider GGUF protocol. The worker process
/// must bound load and decode time: llama.cpp's abort callback cannot stop Metal.
/// This adapter is under comparison; it is not a catalog installation route yet.
#[allow(dead_code)]
pub struct LlamaDecoder {
    library: LlamaLibrary,
    model: *mut LlamaModel,
    context: *mut LlamaContext,
    batch: LlamaBatch,
    vocab: usize,
    max_tokens: usize,
    actual_device: &'static str,
    failed: bool,
}

#[allow(dead_code)]
impl LlamaDecoder {
    pub fn load(
        library: LlamaLibrary,
        model_path: &Path,
        device: Device,
        max_tokens: usize,
    ) -> Result<Self> {
        Self::load_with_probe_settings(library, model_path, device, max_tokens, None, None, false)
    }

    /// Maintainer-only numerical experiments. Product callers keep pinned defaults.
    pub fn load_with_probe_settings(
        library: LlamaLibrary,
        model_path: &Path,
        device: Device,
        max_tokens: usize,
        micro_batch: Option<u32>,
        flash_attention: Option<c_int>,
        f32_kv: bool,
    ) -> Result<Self> {
        Self::load_decoder(
            library,
            model_path,
            device,
            max_tokens,
            micro_batch,
            flash_attention,
            f32_kv,
            false,
        )
    }

    pub fn load_gutsy(library: LlamaLibrary, model_path: &Path) -> Result<Self> {
        Self::load_decoder(
            library,
            model_path,
            Device::Cpu,
            8192,
            Some(512),
            Some(0),
            false,
            true,
        )
    }

    fn load_decoder(
        library: LlamaLibrary,
        model_path: &Path,
        device: Device,
        max_tokens: usize,
        micro_batch: Option<u32>,
        flash_attention: Option<c_int>,
        f32_kv: bool,
        gutsy: bool,
    ) -> Result<Self> {
        if !matches!(device, Device::Cpu | Device::Metal | Device::Cuda) {
            bail!("decoder requires an explicit CPU, Metal or CUDA device")
        }
        if max_tokens == 0 || max_tokens > if gutsy { 8192 } else { 4096 } {
            bail!("decoder context must contain 1 to 4096 tokens")
        }
        if micro_batch.is_some_and(|n| n == 0 || n as usize > max_tokens)
            || flash_attention.is_some_and(|n| !(-1..=1).contains(&n))
        {
            bail!("invalid decoder probe settings")
        }
        let (model, actual_device) = load_model(&library, model_path, device)?;
        let api = &library.api;
        let vocab_ptr = unsafe { (api.model_vocab)(model) };
        let vocab = if vocab_ptr.is_null() {
            0
        } else {
            unsafe { (api.vocab_count)(vocab_ptr) }
        };
        if vocab <= 0 {
            unsafe {
                (api.model_free)(model);
                (api.backend_free)();
            }
            bail!("llama.cpp returned an invalid decoder vocabulary")
        }
        // Match Decider's existing one-sequence reference. Keep other context
        // defaults from the pinned library; record its identity in the audit.
        let mut params = unsafe { (api.context_default_params)() };
        params.n_ctx = max_tokens as u32;
        params.n_batch = if gutsy { 512 } else { max_tokens as u32 };
        params.n_ubatch = micro_batch.unwrap_or(max_tokens.min(2048) as u32);
        if let Some(value) = flash_attention {
            params.flash_attn_type = value;
        }
        if f32_kv {
            params.type_k = 0; // GGML_TYPE_F32 in the pinned ABI.
            params.type_v = 0;
        }
        params.n_seq_max = 1;
        params.kv_unified = !gutsy;
        if device == Device::Cpu {
            params.offload_kqv = false;
            params.op_offload = false;
        }
        if gutsy {
            params.n_threads = 4;
            params.n_threads_batch = 4;
            params.offload_kqv = false;
            params.op_offload = false;
        }
        #[cfg(target_os = "linux")]
        {
            let n = crate::platform::linux::threads()? as i32;
            params.n_threads = n;
            params.n_threads_batch = n;
        }
        #[cfg(feature = "research-container")]
        research_threads(&mut params)?;
        let context = unsafe { (api.init_context)(model, params) };
        if context.is_null() {
            unsafe {
                (api.model_free)(model);
                (api.backend_free)();
            }
            bail!("llama.cpp could not create a decoder context")
        }
        let batch = unsafe { (api.batch_init)(max_tokens as c_int, 0, 1) };
        if batch.token.is_null()
            || batch.pos.is_null()
            || batch.n_seq_id.is_null()
            || batch.seq_id.is_null()
            || batch.logits.is_null()
            || (0..max_tokens).any(|i| unsafe { (*batch.seq_id.add(i)).is_null() })
        {
            unsafe {
                (api.batch_free)(batch);
                (api.context_free)(context);
                (api.model_free)(model);
                (api.backend_free)();
            }
            bail!("llama.cpp returned an incomplete decoder batch")
        }
        Ok(Self {
            library,
            model,
            context,
            batch,
            vocab: vocab as usize,
            max_tokens,
            actual_device,
            failed: false,
        })
    }

    pub fn actual_device(&self) -> &'static str {
        self.actual_device
    }
    pub fn execution_settings(&self) -> serde_json::Value {
        let mut settings = context_settings(
            &self.library.api,
            self.context,
            "decoder memory cleared for each row",
        );
        settings["native_runtime"] = self.library.loaded_identity();
        settings["native_device_policy"] = serde_json::json!({"selected_device":self.actual_device,
            "context_offload_disabled":self.actual_device=="cpu",
            "evidence":"fixed context configuration; OS device access is restricted separately"});
        settings
    }

    /// Native GGUF tokenizer; input bytes and special-token policy match the author SDK.
    pub fn tokenize(&self, text: &str, special: bool) -> Result<Vec<i32>> {
        let tokenize = self
            .library
            .api
            .tokenize
            .context("fixed runtime has no tokenizer")?;
        let vocab = unsafe { (self.library.api.model_vocab)(self.model) };
        let len = c_int::try_from(text.len()).context("text is too large")?;
        let count = unsafe {
            tokenize(
                vocab,
                text.as_ptr().cast(),
                len,
                std::ptr::null_mut(),
                0,
                special,
                special,
            )
        };
        if count == i32::MIN || count > 0 {
            bail!("invalid tokenizer size response")
        }
        let mut ids = vec![0; (-count) as usize];
        let got = unsafe {
            tokenize(
                vocab,
                text.as_ptr().cast(),
                len,
                ids.as_mut_ptr(),
                -count,
                special,
                special,
            )
        };
        if got < 0 || got > -count {
            bail!("native tokenization failed")
        }
        ids.truncate(got as usize);
        Ok(ids)
    }

    /// Gutsy cache is disabled: clear both recurrent and KV memory, then recompute every row.
    /// The fixed author reference uses 512-token decode chunks and reads the last output.
    pub fn gutsy_logits(&mut self, ids: &[i32], letters: &[i32]) -> Result<Vec<f32>> {
        validate_decoder_row(
            ids,
            &[ids.len().saturating_sub(1)],
            letters,
            self.max_tokens,
            self.vocab,
        )?;
        if self.failed {
            bail!("decoder failed; start a new worker")
        }
        let api = &self.library.api;
        let memory = unsafe { (api.get_memory)(self.context) };
        if memory.is_null() {
            self.failed = true;
            bail!("decoder memory is unavailable")
        }
        unsafe { (api.clear_memory)(memory, true) };
        for (chunk_index, chunk) in ids.chunks(512).enumerate() {
            self.batch.n_tokens = chunk.len() as c_int;
            for (i, token) in chunk.iter().enumerate() {
                unsafe {
                    *self.batch.token.add(i) = *token;
                    *self.batch.pos.add(i) = (chunk_index * 512 + i) as c_int;
                    *self.batch.n_seq_id.add(i) = 1;
                    **self.batch.seq_id.add(i) = 0;
                    *self.batch.logits.add(i) = i8::from(chunk_index * 512 + i + 1 == ids.len());
                }
            }
            let rc = unsafe { (api.decode)(self.context, self.batch) };
            if rc != 0 {
                self.failed = true;
                bail!("llama_decode failed with status {rc}")
            }
        }
        unsafe { (api.synchronize)(self.context) };
        let ptr = unsafe { (api.get_logits)(self.context, -1) };
        if ptr.is_null() {
            self.failed = true;
            bail!("decoder returned no final logits")
        }
        let values = unsafe { std::slice::from_raw_parts(ptr, self.vocab) };
        let logits = letters
            .iter()
            .map(|id| values[*id as usize])
            .collect::<Vec<_>>();
        if logits.iter().any(|x| !x.is_finite()) {
            self.failed = true;
            bail!("non-finite decision logits")
        }
        Ok(logits)
    }

    pub fn option_logits(
        &mut self,
        ids: &[i32],
        slots: &[usize],
        letters: &[i32],
    ) -> Result<Vec<Vec<f32>>> {
        if self.failed {
            bail!("decoder failed; start a new worker")
        }
        validate_decoder_row(ids, slots, letters, self.max_tokens, self.vocab)?;
        let api = &self.library.api;
        let memory = unsafe { (api.get_memory)(self.context) };
        if memory.is_null() {
            self.failed = true;
            bail!("llama.cpp returned no decoder memory")
        }
        // Clear recurrent and KV state between rows. Combining rows or keeping
        // their prefixes can change Qwen3.5 results and needs a separate gate.
        unsafe { (api.clear_memory)(memory, true) };
        self.batch.n_tokens = ids.len() as c_int;
        for (i, token) in ids.iter().copied().enumerate() {
            unsafe {
                *self.batch.token.add(i) = token;
                *self.batch.pos.add(i) = i as c_int;
                *self.batch.n_seq_id.add(i) = 1;
                **self.batch.seq_id.add(i) = 0;
                *self.batch.logits.add(i) = i8::from(slots.contains(&i));
            }
        }
        let rc = unsafe { (api.decode)(self.context, self.batch) };
        if rc != 0 {
            self.failed = true;
            bail!("llama_decode failed with status {rc}")
        }
        unsafe { (api.synchronize)(self.context) };
        let mut outputs = Vec::with_capacity(slots.len());
        for &slot in slots {
            // The API takes the original input position, not the compressed
            // output index. Only requested logits rows exist in the context.
            let ptr = unsafe { (api.get_logits)(self.context, slot as c_int) };
            if ptr.is_null() {
                self.failed = true;
                bail!("llama.cpp returned no logits at token {slot}")
            }
            let values = unsafe { std::slice::from_raw_parts(ptr, self.vocab) };
            let output = letters
                .iter()
                .map(|id| values[*id as usize])
                .collect::<Vec<_>>();
            if output.iter().any(|value| !value.is_finite()) {
                self.failed = true;
                bail!("llama.cpp returned non-finite option logits")
            }
            outputs.push(output);
        }
        Ok(outputs)
    }
}

fn validate_decoder_row(
    ids: &[i32],
    slots: &[usize],
    letters: &[i32],
    max_tokens: usize,
    vocab: usize,
) -> Result<()> {
    if ids.is_empty() || ids.len() > max_tokens {
        bail!("decoder row must contain 1 to {max_tokens} tokens")
    }
    if ids.iter().any(|id| *id < 0 || *id as usize >= vocab) {
        bail!("decoder input contains a token outside the vocabulary")
    }
    if slots.is_empty()
        || slots.iter().any(|slot| *slot >= ids.len())
        || slots
            .iter()
            .enumerate()
            .any(|(i, slot)| slots[..i].contains(slot))
    {
        bail!("decoder logits positions must be unique and inside the row")
    }
    if !(2..=255).contains(&letters.len())
        || letters.iter().any(|id| *id < 0 || *id as usize >= vocab)
        || letters
            .iter()
            .enumerate()
            .any(|(i, id)| letters[..i].contains(id))
    {
        bail!("decoder requires 2 to 255 distinct option tokens inside the vocabulary")
    }
    Ok(())
}

impl Drop for LlamaDecoder {
    fn drop(&mut self) {
        unsafe {
            (self.library.api.batch_free)(self.batch);
            (self.library.api.context_free)(self.context);
            (self.library.api.model_free)(self.model);
            (self.library.api.backend_free)();
        }
    }
}

pub fn find_library(home: &Path) -> Result<PathBuf> {
    if home.is_file() {
        return Ok(home.to_path_buf());
    }
    if !home.is_dir() {
        bail!("llama.cpp home does not exist: {}", home.display())
    }
    let mut candidates = Vec::new();
    for directory in [home.to_path_buf(), home.join("lib"), home.join("bin")] {
        for name in library_names() {
            candidates.push(directory.join(name));
        }
        if let Some(path) = find_library_in_directory(&directory)? {
            return Ok(path);
        }
    }
    if let Some(path) = find_cached_library(home)? {
        return Ok(path);
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .context("no libllama library found")
}

pub fn find_cached_library(root: &Path) -> Result<Option<PathBuf>> {
    if !root.is_dir() {
        return Ok(None);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in fs::read_dir(&directory)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() && is_library_name(&path) {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

pub fn find_path_library() -> Result<Option<PathBuf>> {
    let Some(path_value) = std::env::var_os("PATH") else {
        return Ok(None);
    };
    for directory in std::env::split_paths(&path_value) {
        if let Some(path) = find_library_in_directory(&directory)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn library_names() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["llama.dll", "libllama.dll"]
    }
    #[cfg(target_os = "macos")]
    {
        &["libllama.dylib", "libllama.0.dylib"]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        &["libllama.so", "libllama.so.0"]
    }
}

fn is_library_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if library_names().contains(&name) {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        name.starts_with("libllama.") && name.ends_with(".dylib")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        return name.starts_with("libllama.so.");
    }
    #[cfg(target_os = "windows")]
    {
        return false;
    }
}

fn find_library_in_directory(directory: &Path) -> Result<Option<PathBuf>> {
    if !directory.is_dir() {
        return Ok(None);
    }
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_file() && is_library_name(&path) {
            return Ok(Some(path));
        }
    }
    Ok(None)
}
