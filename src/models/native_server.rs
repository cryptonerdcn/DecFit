//! Julia's native systemone head, with strict token budgets and owned processes.
use crate::process_identity::connection_owner;
use crate::{
    cache::{self, CacheManager},
    config::{AppConfig, Device, IsolationMode},
    diagnostics::Fault,
    domain::{NormalizedQuestion, QuestionKind, SystemOneRequest, SystemOneResponse},
    runtime::{RuntimeInfo, native_server::NativeServerRuntimeManager},
    service::{DecisionModel, ModelCard, RuntimeUnavailable},
};
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokenizers::Tokenizer;
mod transport;

#[derive(Serialize, Deserialize)]
struct WorkerSpec {
    #[serde(default)]
    isolation: IsolationMode,
    cache_dir: PathBuf,
    model: String,
    port: u16,
    threads: usize,
    key_file: PathBuf,
}
impl WorkerSpec {
    fn config(&self) -> AppConfig {
        AppConfig {
            isolation: self.isolation,
            cache_dir: self.cache_dir.clone(),
            model: self.model.clone(),
            offline: true,
            llama_cpp_home: None,
            device: Device::Cpu,
            host: "127.0.0.1".into(),
            port: self.port,
        }
    }
}
pub fn valid_key_file(cache: &Path, port: u16, path: &Path) -> bool {
    path.parent() == Some(cache.join("auth").as_path())
        && path
            .file_name()
            .and_then(|v| v.to_str())
            .and_then(|v| v.strip_prefix(&format!("native-{port}-")))
            .and_then(|v| v.strip_suffix(".key"))
            .is_some_and(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn expected_server_args(
    model_path: &Path,
    model: &str,
    port: u16,
    threads: usize,
    key_file: &Path,
) -> Vec<String> {
    vec![
        "-m".into(),
        model_path.to_string_lossy().into_owned(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "-lv".into(),
        "4".into(),
        "--device".into(),
        "none".into(),
        "-ngl".into(),
        "0".into(),
        "--no-op-offload".into(),
        "--fit".into(),
        "off".into(),
        "-t".into(),
        threads.to_string(),
        "-c".into(),
        crate::tasks::JULIA_ROW_TOKENS.to_string(),
        "-b".into(),
        crate::tasks::JULIA_ROW_TOKENS.to_string(),
        "-ub".into(),
        crate::tasks::JULIA_ROW_TOKENS.to_string(),
        "-np".into(),
        "1".into(),
        "--api-key-file".into(),
        key_file.to_string_lossy().into_owned(),
        "--no-webui".into(),
        "--no-warmup".into(),
        "--timeout".into(),
        "35".into(),
        "--alias".into(),
        model.into(),
    ]
}
/// Only bounded diagnostics leave the native child; its inherited log file is
/// held by this trusted supervisor, not by the inference executable.
struct NativeChild {
    child: Child,
    readers: Vec<std::thread::JoinHandle<()>>,
}
impl std::ops::Deref for NativeChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}
impl std::ops::DerefMut for NativeChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}
impl NativeChild {
    fn new(mut child: Child) -> Self {
        let mut pipes: Vec<Box<dyn std::io::Read + Send>> = Vec::new();
        if let Some(pipe) = child.stdout.take() {
            pipes.push(Box::new(pipe));
        }
        if let Some(pipe) = child.stderr.take() {
            pipes.push(Box::new(pipe));
        }
        let readers = pipes
            .into_iter()
            .map(|mut pipe| {
                std::thread::spawn(move || {
                    let mut budget = 64usize * 1024;
                    let mut bytes = [0u8; 4096];
                    loop {
                        let n = match pipe.read(&mut bytes) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        let kept = n.min(budget);
                        budget -= kept;
                        if kept > 0 {
                            let text = String::from_utf8_lossy(&bytes[..kept]);
                            let text = text
                                .chars()
                                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                                .collect::<String>();
                            let _ = std::io::stderr().lock().write_all(text.as_bytes());
                        }
                    }
                })
            })
            .collect();
        Self { child, readers }
    }
}
impl Drop for NativeChild {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}

/// The pipe is held by the owning service. EOF also cleans up after an abrupt parent exit.
pub fn run_worker() -> Result<()> {
    let mut input = BufReader::new(std::io::stdin());
    let mut line = String::new();
    input.read_line(&mut line)?;
    if line.len() > 16384 {
        bail!("invalid native worker specification")
    }
    let spec: WorkerSpec = serde_json::from_str(&line)?;
    if !cache::is_native_server(&spec.model)
        || spec.port == 0
        || spec.threads == 0
        || spec.threads > 32
    {
        bail!("invalid native worker specification")
    }
    crate::worker_sandbox::require_confined_for(spec.isolation)?;
    let config = spec.config();
    if !valid_key_file(&config.cache_dir, spec.port, &spec.key_file) {
        bail!("invalid native API key path")
    }
    let token = crate::safe_fs::read_private(&spec.key_file)?;
    let token = std::str::from_utf8(&token)?.trim();
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid native API key")
    }
    let manager = NativeServerRuntimeManager::new(&config);
    let cache = CacheManager::new(&config)?;
    if !cache.model_is_valid(&spec.model)? {
        bail!("native worker model failed its fixed identity")
    }
    let executable = manager.executable()?;
    let model = cache.model_root(&spec.model)?.join("Julia-1-Q8_0.gguf");
    let mut command = Command::new(&executable);
    crate::process_env::apply(&mut command);
    command
        .args(expected_server_args(
            &model,
            &spec.model,
            spec.port,
            spec.threads,
            &spec.key_file,
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .current_dir(executable.parent().context("server has no directory")?);
    // A native binary must not resolve user supplied acceleration libraries.
    for key in [
        "DYLD_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "GGML_BACKEND_PATH",
    ] {
        command.env_remove(key);
    }
    // Julia is CPU-only. In the fixed upstream server, device selection happens
    // after Metal registration; zero devices avoids compiling unused kernels.
    #[cfg(target_os = "macos")]
    command.env("GGML_METAL_DEVICES", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let (mut command, _scope) = crate::worker_sandbox::wrap_for(
        spec.isolation,
        command,
        &[
            model
                .parent()
                .context("native model has no parent")?
                .to_owned(),
            executable
                .parent()
                .context("native runtime has no parent")?
                .to_owned(),
            spec.key_file.clone(),
        ],
        Some(spec.port),
    )?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command
        .spawn()
        .context("starting OS-isolated native systemone server")?;
    let mut child = NativeChild::new(child);
    eprintln!("DecFit-owned-native-pid: {}", child.id());
    let closed = Arc::new(AtomicBool::new(false));
    let signal = closed.clone();
    std::thread::spawn(move || {
        let mut discard = String::new();
        loop {
            match input.read_line(&mut discard) {
                Ok(0) | Err(_) => break,
                Ok(_) => discard.clear(),
            }
        }
        signal.store(true, Ordering::Release);
    });
    loop {
        if closed.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            bail!("native server exited: {status}")
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[derive(Debug)]
struct Plan {
    body: Value,
    rows: Vec<Vec<u32>>,
    prompts: Vec<String>,
}
fn tokenizer(root: &Path) -> Result<Tokenizer> {
    let mut tokenizer =
        Tokenizer::from_file(root.join("tokenizer.json")).map_err(|e| anyhow::anyhow!("{e}"))?;
    tokenizer
        .with_truncation(None)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    tokenizer.with_padding(None);
    Ok(tokenizer)
}
fn encode(tokenizer: &Tokenizer, text: &str) -> Result<Vec<u32>> {
    Ok(tokenizer
        .encode(text, false)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .get_ids()
        .to_vec())
}
fn text(value: &Value) -> Result<String> {
    let text = crate::domain::render_state(value)?;
    if [
        "<bos>", "<eos>", "<mask>", "<pad>", "<unk>", "[CLS]", "[SEP]", "[MASK]",
    ]
    .iter()
    .any(|v| text.contains(v))
    {
        bail!("Julia input contains a reserved special token")
    }
    Ok(text)
}
fn prepare(tokenizer: &Tokenizer, request: &SystemOneRequest) -> Result<Plan> {
    request.validate()?;
    if request
        .model
        .as_deref()
        .is_some_and(|id| id != cache::JULIA_CPU_ID)
    {
        bail!("request model differs from the loaded model")
    }
    if request.questions.len() > 32 {
        bail!("Julia supports at most 32 questions per request")
    }
    let state = text(&request.state)?;
    let mut questions = serde_json::Map::new();
    let mut rows = Vec::new();
    let mut prompts = Vec::new();
    let mut total = 0;
    for (id, q) in &request.questions {
        let normalized = NormalizedQuestion::from_api(id, q)?;
        let instruction = text(&q.instructions)?;
        if instruction.is_empty() {
            bail!("Julia instructions must not be empty")
        }
        let mut options: Vec<(String, String)> = Vec::new();
        let criteria = match normalized.kind {
            QuestionKind::Choice => {
                if normalized.labels.len() < 2 {
                    bail!("Julia choice requires at least two options")
                }
                let mut map = serde_json::Map::new();
                for key in &normalized.labels {
                    let value = q
                        .criteria
                        .as_ref()
                        .and_then(Value::as_object)
                        .and_then(|m| m.get(key));
                    let description = match value {
                        Some(v) if !v.is_null() => text(v)?,
                        _ => text(&json!(key))?,
                    };
                    let description = if description.is_empty() {
                        text(&json!(key))?
                    } else {
                        description
                    };
                    map.insert(key.clone(), json!(description));
                    options.push((key.clone(), description));
                }
                json!(map)
            }
            QuestionKind::Score => {
                let levels = q
                    .criteria
                    .as_ref()
                    .and_then(Value::as_array)
                    .context("score criteria must be an array")?;
                if !(2..=10).contains(&levels.len()) {
                    bail!("Julia score requires 2 to 10 levels")
                }
                let mut values = Vec::new();
                for (i, v) in levels.iter().enumerate() {
                    let v = text(v)?;
                    options.push((
                        i.to_string(),
                        if v.is_empty() {
                            i.to_string()
                        } else {
                            v.clone()
                        },
                    ));
                    values.push(v)
                }
                json!(values)
            }
            QuestionKind::Noul => {
                let mut map = serde_json::Map::new();
                for key in ["false", "true"] {
                    let v = q
                        .criteria
                        .as_ref()
                        .and_then(Value::as_object)
                        .and_then(|m| m.get(key));
                    let description = match v {
                        Some(v) if !v.is_null() => text(v)?,
                        _ => key.into(),
                    };
                    let description = if description.is_empty() {
                        key.into()
                    } else {
                        description
                    };
                    map.insert(key.into(), json!(description));
                    options.push((key.into(), description));
                }
                json!(map)
            }
        };
        if options.len() > 64 {
            bail!("Julia supports at most 64 options per question")
        }
        let head = format!("{} question: {instruction}", normalized.kind.as_str());
        let mut option_tokens = 0;
        for (_, option) in &options {
            let n = encode(tokenizer, &format!(" {option}"))?.len();
            if n > 48 {
                bail!("Julia option exceeds 48 tokens; input was not sent")
            }
            option_tokens += 1 + n;
        }
        let head_tokens = encode(tokenizer, &head)?.len();
        if option_tokens + 16 > 256 || head_tokens > 256usize.saturating_sub(option_tokens) {
            bail!("Julia question and options exceed the 256 token head budget; input was not sent")
        }
        let prompt = format!(
            "<bos>{head}<eos>{}<eos>{state}<eos>",
            options
                .iter()
                .map(|(_, s)| format!("<mask> {s}"))
                .collect::<String>()
        );
        let ids = encode(tokenizer, &prompt)?;
        if ids.len() > crate::tasks::JULIA_ROW_TOKENS {
            bail!(
                "Julia row exceeds {} tokens for the small CPU route; input was not sent",
                crate::tasks::JULIA_ROW_TOKENS
            )
        }
        total += ids.len();
        if total > crate::tasks::JULIA_REQUEST_TOKENS {
            bail!(
                "Julia request exceeds {} encoded tokens; input was not sent",
                crate::tasks::JULIA_REQUEST_TOKENS
            )
        }
        questions.insert(
            id.clone(),
            json!({"type":q.kind,"instructions":instruction,"criteria":criteria}),
        );
        rows.push(ids);
        prompts.push(prompt);
    }
    Ok(Plan {
        body: json!({"model":cache::JULIA_CPU_ID,"state":state,"questions":questions}),
        rows,
        prompts,
    })
}
pub fn input_integrity(root: &Path, body: &Value) -> Result<Value> {
    let request = serde_json::from_value(body.clone())?;
    let plan = prepare(&tokenizer(root)?, &request)?;
    Ok(
        json!({"status":"verified_no_truncation","source":"fixed Julia tokenizer and strict small-CPU row/head/option budgets; live GGUF token identity is checked before each inference","input_strategy":"DecFit canonical text; reserved special tokens rejected","row_limit":crate::tasks::JULIA_ROW_TOKENS,"upstream_context_tokens":crate::tasks::JULIA_UPSTREAM_CONTEXT_TOKENS,"row_tokens":plan.rows.iter().map(Vec::len).collect::<Vec<_>>() }),
    )
}
struct Supervisor {
    session: Option<transport::Session>,
    child: Child,
    pipe: Option<ChildStdin>,
    url: String,
    owned: Option<OwnedServer>,
    executable: PathBuf,
    args: Vec<String>,
    key_file: PathBuf,
    token: String,
}
#[derive(Clone)]
struct OwnedServer {
    pid: u32,
    start: u64,
    executable: PathBuf,
    args: Vec<String>,
}
fn process_start(pid: u32) -> Result<u64> {
    #[cfg(target_os = "linux")]
    {
        crate::platform::linux::process_start(pid)
    }
    #[cfg(windows)]
    {
        crate::platform::windows_process::created_time(pid)
    }
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of_val(&info) as i32;
        if unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDTBSDINFO,
                1,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        } != size
            || info.pbi_pid != pid
        {
            bail!("cannot read native server start time")
        }
        Ok(info
            .pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(info.pbi_start_tvusec))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = pid;
        bail!("native server process identity unsupported")
    }
}
impl OwnedServer {
    fn same_incarnation(&self) -> bool {
        process_start(self.pid).ok() == Some(self.start)
    }
    fn matches(&self) -> bool {
        Self::capture(self.pid, &self.executable, &self.args)
            .is_some_and(|current| current.start == self.start)
    }
    fn capture(pid: u32, executable: &Path, args: &[String]) -> Option<Self> {
        let start = process_start(pid).ok()?;
        let actual = crate::process_identity::arguments(pid).ok()?;
        if actual.len() != args.len() + 1
            || actual[1..] != *args
            || fs::canonicalize(&actual[0]).ok() != fs::canonicalize(executable).ok()
            || process_start(pid).ok() != Some(start)
        {
            return None;
        }
        Some(Self {
            pid,
            start,
            executable: executable.to_owned(),
            args: args.to_vec(),
        })
    }
}
impl Supervisor {
    fn stop(&mut self) {
        self.session.take();
        self.pipe.take();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if self.child.try_wait().ok().flatten().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // Stop only the directly owned supervisor. Its mandatory guardian owns
        // the native child by incarnation, including an absent startup PID log.
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.key_file);
    }
}
impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
    }
}
pub struct NativeServerService {
    runtime: RuntimeInfo,
    tokenizer: Tokenizer,
    worker: Mutex<Supervisor>,
    failure: Mutex<Option<String>>,
    threads: usize,
    log: PathBuf,
}
impl NativeServerService {
    pub fn load(config: &AppConfig, model_root: PathBuf) -> Result<Arc<Self>> {
        if !cache::is_native_server(&config.model)
            || !matches!(config.device, Device::Cpu | Device::Auto)
        {
            bail!("Julia native server requires its CPU binding")
        }
        if !CacheManager::new(config)?.model_is_valid(&config.model)? {
            bail!("Julia model failed its fixed identity")
        }
        let manager = NativeServerRuntimeManager::new(config);
        let runtime = manager.info();
        manager.executable()?;
        let tokenizer = tokenizer(&model_root)?;
        let threads = match std::env::var("DECFIT_CPU_THREADS") {
            Ok(v) => v.parse::<usize>()?,
            Err(_) => std::thread::available_parallelism()?.get().min(4),
        };
        if threads == 0 || threads > 32 || threads > std::thread::available_parallelism()?.get() {
            bail!("DECFIT_CPU_THREADS is outside the host limit")
        }
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        drop(listener);
        let directory = config.cache_dir.join("logs/native-server");
        crate::safe_fs::create_private_dir_all(&directory)?;
        crate::safe_fs::create_private_dir_all(&config.cache_dir.join("auth"))?;
        let nonce = crate::auth::random_token()?;
        let key_file = config
            .cache_dir
            .join("auth")
            .join(format!("native-{port}-{}.key", &nonce[..32]));
        let token = crate::auth::random_token()?;
        {
            let mut file = crate::safe_fs::create_new_private(&key_file)?;
            writeln!(file, "{token}")?;
            file.sync_all()?;
        }
        let log = directory.join(format!(
            "julia-{}-{}.log",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let output = crate::safe_fs::create_new_private(&log)?;
        let mut command = Command::new(std::env::current_exe()?);
        crate::process_env::apply(&mut command);
        let mut child = command
            .arg("__native-server-worker")
            .stdin(Stdio::piped())
            .stdout(output.try_clone()?)
            .stderr(output)
            .spawn()?;
        let mut pipe = child
            .stdin
            .take()
            .context("native supervisor has no input pipe")?;
        writeln!(
            pipe,
            "{}",
            serde_json::to_string(&WorkerSpec {
                isolation: config.isolation,
                cache_dir: config.cache_dir.clone(),
                model: config.model.clone(),
                port,
                threads,
                key_file: key_file.clone(),
            })?
        )?;
        pipe.flush()?;
        let mut worker = Supervisor {
            session: None,
            child,
            pipe: Some(pipe),
            url: format!("http://127.0.0.1:{port}"),
            owned: None,
            executable: manager.executable()?,
            args: expected_server_args(
                &model_root.join("Julia-1-Q8_0.gguf"),
                &config.model,
                port,
                threads,
                &key_file,
            ),
            key_file,
            token,
        };
        let log_copy = log.clone();
        std::thread::scope(|scope| {
            scope
                .spawn(|| -> Result<()> {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    rt.block_on(async {
                        // Do not expose the ephemeral key to an unverified process
                        // that wins the port-selection race. Public health needs no key.
                        let probe=reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(2)).build()?;
                        let start = Instant::now();
                        loop {
                            if worker.owned.is_none() {
                                if let Ok(logs) = fs::read_to_string(&log_copy) {
                                    if let Some(pid) = logs.lines().find_map(|line| {
                                        line.strip_prefix("DecFit-owned-native-pid: ")
                                            .and_then(|s| s.parse::<u32>().ok())
                                    }) {
                                        worker.owned = OwnedServer::capture(
                                            pid,
                                            &worker.executable,
                                            &worker.args,
                                        );
                                    }
                                }
                            }
                            if let Some(status) = worker.child.try_wait()? {
                                bail!(
                                    "native supervisor exited {status}; see {}",
                                    log_copy.display()
                                )
                            }
                            let listening=fs::read_to_string(&log_copy).ok().is_some_and(|logs|logs.lines().any(|line|line.trim_end().ends_with(&format!("listening on {}",worker.url))));
                            if worker.owned.is_some() && listening {
                                if let Ok(response) = probe.get(format!("{}/health", worker.url)).send().await {
                                    if response.status().is_success() { break; }
                                }
                            }
                            if start.elapsed() > Duration::from_secs(60) {
                                bail!(
                                    "native server startup timed out; see {}",
                                    log_copy.display()
                                )
                            }
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                        let owner = worker.owned.as_ref().context("native server owner is unverified")?;
                        worker.session = Some(transport::Session::new(owner.clone(), &worker.url, worker.token.clone())?);
                        let session = worker.session.as_ref().context("native connection worker is missing")?;
                        let props: Value = session.json(axum::http::Method::GET, "/props", None)?;
                        if props["build_info"].as_str() != Some("b11946-8ca4060b7")
                            || props["model_alias"] != cache::JULIA_CPU_ID
                            || props["model_ftype"] != "Q8_0"
                        {
                            bail!("native server identity differs from the fixed Julia binding")
                        }
                        let facts: Value = session.json(axum::http::Method::GET, "/v1/models", None)?;
                        if facts["data"][0]["meta"]["n_embd"] != 384
                            || facts["data"][0]["meta"]["n_ctx_train"] != 8192
                        {
                            bail!("native server model metadata differs")
                        }
                        let logs = fs::read_to_string(&log_copy)?;
                        if props["default_generation_settings"]["n_ctx"].as_u64()!=Some(crate::tasks::JULIA_ROW_TOKENS as u64){bail!("native Julia context differs from the fixed small CPU contract")}
                        for name in ["n_batch","n_ubatch"] {
                            let pattern=regex::Regex::new(&format!(r"\b{name}\s*=\s*{}\b",crate::tasks::JULIA_ROW_TOKENS))?;
                            if !pattern.is_match(&logs){bail!("native Julia {name} did not confirm the fixed small CPU contract")}
                        }
                        if !logs.contains("offloaded 0/25 layers to GPU")
                            || !logs.lines().any(|line| {
                                line.contains("CPU") && line.contains("model buffer size")
                            })
                            || !logs
                                .lines()
                                .any(|line| line.contains("CPU compute buffer size"))
                            || logs.lines().any(|line| {
                                line.contains("compute buffer size") && !line.contains("CPU")
                            })
                        {
                            bail!(
                                "native server did not confirm CPU tensor placement; see {}",
                                log_copy.display()
                            )
                        }
                        Ok(())
                    })
                })
                .join()
                .map_err(|_| anyhow::anyhow!("native startup worker panicked"))?
        })?;
        let logs = fs::read_to_string(&log)?;
        let pid = logs
            .lines()
            .find_map(|line| {
                line.strip_prefix("DecFit-owned-native-pid: ")
                    .and_then(|s| s.parse::<u32>().ok())
            })
            .context("native server did not report its owned process identity")?;
        worker.owned = Some(
            OwnedServer::capture(pid, &worker.executable, &worker.args)
                .context("native server process identity differs")?,
        );
        let service = Arc::new(Self {
            runtime,
            tokenizer,
            worker: Mutex::new(worker),
            failure: Mutex::new(None),
            threads,
            log,
        });
        let smoke: SystemOneRequest = serde_json::from_value(
            json!({"state":"The customer requests a refund. Priority is high.","questions":{"c":{"type":"choice","instructions":"What is requested?","criteria":{"refund":"refund","shipping":"shipping"}},"n":{"type":"noul","instructions":"A refund is requested."},"s":{"type":"score","instructions":"How urgent?","criteria":["low","medium","high"]}}}),
        )?;
        service
            .decide(&smoke)
            .context("Julia startup C/N/S inference failed")?;
        let weak = Arc::downgrade(&service);
        std::thread::spawn(move || {
            loop {
                if let Some(service) = weak.upgrade() {
                    let _ = service.model_card();
                } else {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        });
        Ok(service)
    }
}
impl DecisionModel for NativeServerService {
    fn decide(&self, request: &SystemOneRequest) -> Result<SystemOneResponse> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(Fault::ServiceDegraded, error));
        }
        let plan = prepare(&self.tokenizer, request)?;
        let mut worker = self
            .worker
            .try_lock_for(Duration::from_secs(1))
            .ok_or_else(|| {
                RuntimeUnavailable::error(Fault::RequestBusy, "Julia is busy; retry the request")
            })?;
        if worker.child.try_wait()?.is_some() {
            worker.stop();
            *self.failure.lock() = Some("native supervisor stopped".into());
            return Err(RuntimeUnavailable::error(
                Fault::ServiceDegraded,
                "native supervisor stopped",
            ));
        }
        let result = (|| -> Result<SystemOneResponse> {
            let deadline = Instant::now() + Duration::from_secs(30);
            let session = worker
                .session
                .as_ref()
                .context("native connection worker is missing")?;
            for (prompt, expected) in plan.prompts.iter().zip(&plan.rows) {
                let value: Value = session.json_until(
                    axum::http::Method::POST,
                    "/tokenize",
                    Some(&json!({"content":prompt,"add_special":false,"parse_special":true})),
                    deadline,
                )?;
                let actual: Vec<u32> = serde_json::from_value(value["tokens"].clone())?;
                if actual != *expected {
                    bail!("GGUF and fixed tokenizer disagree; no inference was sent")
                }
            }
            let result: SystemOneResponse = session.json_until(
                axum::http::Method::POST,
                "/v1/systemone",
                Some(&plan.body),
                deadline,
            )?;
            validate_response(&result, &plan)?;
            Ok(result)
        })();
        match result {
            Ok(result) => Ok(result),
            Err(error) => {
                let message = format!(
                    "Julia native inference failed: {error:#}; restart with decfit up; see {}",
                    self.log.display()
                );
                *self.failure.lock() = Some(message.clone());
                worker.stop();
                Err(RuntimeUnavailable::error(Fault::ServiceDegraded, message))
            }
        }
    }
    fn model_card(&self) -> ModelCard {
        if let Some(mut worker) = self.worker.try_lock() {
            if worker.child.try_wait().ok().flatten().is_some() {
                worker.stop();
                *self.failure.lock() =
                    Some("Julia native supervisor stopped; restart with decfit up".into());
            }
        }
        let error = self.failure.lock().clone();
        let mut runtime = self.runtime.clone();
        runtime.compatible = error.is_none();
        runtime.error = error.clone();
        ModelCard {
            id: cache::JULIA_CPU_ID.into(),
            loaded: error.is_none(),
            runtime,
            error,
        }
    }
    fn execution_settings(&self) -> Value {
        json!({"worker_isolation":crate::worker_sandbox::support(),"evidence":"fixed_native_cpu_logs_and_model_identity","n_threads":self.threads,"environment":crate::config::execution_environment(),"n_ctx":crate::tasks::JULIA_ROW_TOKENS,"n_batch":crate::tasks::JULIA_ROW_TOKENS,"n_ubatch":crate::tasks::JULIA_ROW_TOKENS,"upstream_context_tokens":crate::tasks::JULIA_UPSTREAM_CONTEXT_TOKENS,"upstream_context_source":"fixed Julia GGUF metadata modern-bert.context_length; architecture only, higher-context deployment remains research","actual_device":"cpu","device_evidence":"fixed server identity, 0/25 GPU layers and CPU model/compute buffers in startup log","native_server_log":self.log,"transport_policy":"one verified persistent connection; a replacement socket is verified before private data; failed requests are not replayed","request_batch_policy":"one request; one encoder row per question; 32 questions/16384 tokens/30s limit; fixed 512-token row/context/batch/ubatch","cache_policy":"no cross-request computation cache","input_strategy":"canonical text; strict no-truncation; exact live GGUF/tokenizer identity checked before inference","numeric_reference":"same pinned native server Q8 validates wrapper only; author FP32/BF16 parity and general quality unknown"})
    }
}
fn validate_response(result: &SystemOneResponse, plan: &Plan) -> Result<()> {
    let questions = plan.body["questions"]
        .as_object()
        .context("missing prepared questions")?;
    if result.model != cache::JULIA_CPU_ID
        || result.answers.len() != questions.len()
        || result.usage.output_tokens != 0
        || result.usage.input_tokens != plan.rows.iter().map(Vec::len).sum::<usize>()
    {
        bail!("native result identity, questions or token usage differs")
    }
    for (id, q) in questions {
        let answer = result
            .answers
            .get(id)
            .context("native result omitted a question")?;
        if answer["type"] != q["type"] {
            bail!("native result type differs")
        }
        if q["type"] == "noul" {
            let value = answer["noul"].as_f64().context("invalid noul")?;
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                bail!("invalid noul probability")
            }
            continue;
        }
        let probabilities = answer["probabilities"]
            .as_object()
            .context("missing native probabilities")?;
        let labels: Vec<String> = if q["type"] == "choice" {
            q["criteria"].as_object().unwrap().keys().cloned().collect()
        } else {
            (0..q["criteria"].as_array().unwrap().len())
                .map(|n| n.to_string())
                .collect()
        };
        if labels.len() != probabilities.len()
            || labels.iter().any(|k| !probabilities.contains_key(k))
        {
            bail!("native probability labels differ")
        }
        let mut sum = 0.;
        for p in probabilities.values() {
            let p = p.as_f64().context("invalid probability")?;
            if !p.is_finite() || !(0.0..=1.0).contains(&p) {
                bail!("invalid probability")
            }
            sum += p;
        }
        if (sum - 1.).abs() > 1e-6 {
            bail!("native probabilities do not sum to one")
        }
        if q["type"] == "choice" && !labels.iter().any(|key| answer["choice"] == *key) {
            bail!("native choice differs from labels")
        }
        let confidence = answer["confidence"]
            .as_f64()
            .context("missing confidence")?;
        if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
            bail!("invalid confidence")
        }
        if q["type"] == "score" {
            let score = answer["score"].as_f64().context("invalid score")?;
            let expected = labels
                .iter()
                .enumerate()
                .map(|(i, k)| i as f64 * probabilities[k].as_f64().unwrap())
                .sum::<f64>();
            if !score.is_finite() || (score - expected).abs() > 1e-6 {
                bail!("native score differs from ordinal expectation")
            }
        }
    }
    Ok(())
}
