//! Owner credentials and instance sessions for the loopback API.
use anyhow::{Context, Result, bail};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
const PROOF_DOMAIN: &[u8] = b"decfit-local-api-proof-v1\0";
const SESSION_DOMAIN: &[u8] = b"decfit-local-api-session-v1\0";
const CHALLENGE_PATH: &str = "/_decfit/auth";

#[derive(Clone)]
pub struct Access {
    master: String,
    server_nonce: String,
    session: String,
    port: u16,
}

pub fn key_path(cache: &Path, port: u16) -> PathBuf {
    cache.join("auth").join(format!("api-{port}.key"))
}
pub fn resolved_key_path(cache: &Path, port: u16) -> Result<PathBuf> {
    Ok(key_path(&trust_root(cache, port)?, port))
}

fn trust_pointer(cache: &Path, port: u16) -> PathBuf {
    cache
        .join("api-trust")
        .join(port.to_string())
        .join("active.json")
}
fn optional_private(path: &Path) -> Result<Option<Vec<u8>>> {
    match crate::safe_fs::read_private(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustPointer {
    generation: Option<String>,
}
fn generation_root(cache: &Path, port: u16, generation: &str) -> Result<PathBuf> {
    anyhow::ensure!(valid_token(generation), "API trust generation is invalid");
    Ok(cache
        .join("api-trust")
        .join(port.to_string())
        .join("generations")
        .join(generation))
}
pub(crate) fn trust_root(cache: &Path, port: u16) -> Result<PathBuf> {
    match optional_private(&trust_pointer(cache, port))? {
        Some(bytes) => {
            let pointer: TrustPointer = serde_json::from_slice(&bytes)
                .context("API trust pointer is invalid; use repair --api-trust")?;
            match pointer.generation {
                Some(generation) => generation_root(cache, port, &generation),
                None => Ok(cache.to_owned()),
            }
        }
        None => Ok(cache.to_owned()),
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustJournal {
    generation: String,
    previous_pointer: Option<Vec<u8>>,
    finished: bool,
}

/// The caller holds the selected cache operation lock and stops its service
/// before activation. A pointer switches key and TLS identity together; model
/// and runtime files are outside this transaction. Old trust files stay intact.
pub struct TrustRepair {
    cache: PathBuf,
    port: u16,
    journal: TrustJournal,
    activated: bool,
    committed: bool,
}
impl TrustRepair {
    pub fn prepare(cache: &Path, port: u16) -> Result<Self> {
        let pointer = trust_pointer(cache, port);
        let previous_pointer = optional_private(&pointer)?;
        // Invalid contents can be rotated explicitly. Unsafe ownership or links
        // cannot: read_private must succeed even for the damaged old files.
        if let Ok(root) = trust_root(cache, port) {
            for path in [
                key_path(&root, port),
                crate::local_tls::legacy_identity_path(&root, port),
                crate::local_tls::certificate_path(&root, port),
            ] {
                optional_private(&path)?;
            }
        }
        let journal_path = pointer.with_file_name("repair.json");
        if let Some(bytes) = optional_private(&journal_path)? {
            let journal: TrustJournal =
                serde_json::from_slice(&bytes).context("API trust repair journal is invalid")?;
            let root = generation_root(cache, port, &journal.generation)?;
            if !journal.finished {
                // A cancelled process can resume the already prepared identity.
                read_key(&root, port)?;
                crate::local_tls::validate_identity(&root, port)?;
                let activated = previous_pointer
                    .as_deref()
                    .and_then(|bytes| serde_json::from_slice::<TrustPointer>(bytes).ok())
                    .and_then(|pointer| pointer.generation)
                    .as_deref()
                    == Some(&journal.generation);
                return Ok(Self {
                    cache: cache.to_owned(),
                    port,
                    journal,
                    activated,
                    committed: false,
                });
            }
        }
        let generation = random_token()?;
        let root = generation_root(cache, port, &generation)?;
        crate::safe_fs::create_private_dir_all(&root)?;
        ensure_key(&root, port)?;
        crate::local_tls::ensure_identity(&root, port)?;
        let journal = TrustJournal {
            generation,
            previous_pointer,
            finished: false,
        };
        crate::safe_fs::atomic_write(&journal_path, &serde_json::to_vec(&journal)?)?;
        Ok(Self {
            cache: cache.to_owned(),
            port,
            journal,
            activated: false,
            committed: false,
        })
    }
    pub fn activate(&mut self) -> Result<()> {
        let root = generation_root(&self.cache, self.port, &self.journal.generation)?;
        read_key(&root, self.port)?;
        crate::local_tls::validate_identity(&root, self.port)?;
        crate::safe_fs::atomic_write(
            &trust_pointer(&self.cache, self.port),
            &serde_json::to_vec(&TrustPointer {
                generation: Some(self.journal.generation.clone()),
            })?,
        )?;
        self.activated = true;
        Ok(())
    }
    pub fn commit(mut self) -> Result<()> {
        anyhow::ensure!(self.activated, "API trust repair is not active");
        self.finish()?;
        self.committed = true;
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        self.journal.finished = true;
        crate::safe_fs::atomic_write(
            &trust_pointer(&self.cache, self.port).with_file_name("repair.json"),
            &serde_json::to_vec(&self.journal)?,
        )
    }
    pub fn rollback(&mut self) -> Result<()> {
        if self.activated && !self.committed {
            let legacy = serde_json::to_vec(&TrustPointer { generation: None })?;
            let previous = self.journal.previous_pointer.as_deref().unwrap_or(&legacy);
            crate::safe_fs::atomic_write(&trust_pointer(&self.cache, self.port), previous)?;
            self.activated = false;
        }
        self.finish()?;
        Ok(())
    }
}
impl Drop for TrustRepair {
    fn drop(&mut self) {
        if !self.committed && self.activated {
            if self.rollback().is_err() {
                eprintln!(
                    "API trust rollback is incomplete; run repair --api-trust again for this cache and port."
                );
            }
        }
    }
}

pub fn random_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| anyhow::anyhow!("secure API randomness unavailable: {e}"))?;
    Ok(hex::encode(bytes))
}
fn valid_token(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn mac(master: &str, domain: &[u8], fields: &[&str]) -> Hmac<Sha256> {
    let mut value =
        Hmac::<Sha256>::new_from_slice(master.as_bytes()).expect("HMAC accepts any key size");
    value.update(domain);
    for field in fields {
        value.update(field.as_bytes());
    }
    value
}
fn session(master: &str, nonce: &str) -> String {
    hex::encode(
        mac(master, SESSION_DOMAIN, &[nonce])
            .finalize()
            .into_bytes(),
    )
}

fn read_key(cache: &Path, port: u16) -> Result<String> {
    let value = crate::safe_fs::read_private(&resolved_key_path(cache, port)?)
        .context("API credential is unavailable; run decfit up for this cache and port")?;
    let token = std::str::from_utf8(&value)?.trim();
    if !valid_token(token) {
        bail!("API credential has an invalid format")
    }
    Ok(token.to_owned())
}
pub fn ensure_key(cache: &Path, port: u16) -> Result<String> {
    let root = trust_root(cache, port)?;
    crate::safe_fs::create_private_dir_all(&root.join("auth"))?;
    let path = key_path(&root, port);
    let token = random_token()?;
    match crate::safe_fs::create_new_private(&path) {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(format!("{token}\n").as_bytes())?;
            file.sync_all()?;
            Ok(token)
        }
        Err(error) if path.exists() => read_key(cache, port)
            .with_context(|| format!("could not read existing API credential: {error}")),
        Err(error) => Err(error),
    }
}
impl Access {
    pub fn for_cache(cache: &Path, port: u16) -> Result<Self> {
        let master = ensure_key(cache, port)?;
        let server_nonce = random_token()?;
        let session = session(&master, &server_nonce);
        Ok(Self {
            master,
            server_nonce,
            session,
            port,
        })
    }
    fn transport(&self, headers: &HeaderMap) -> Result<(), StatusCode> {
        let host = headers.get_all(header::HOST);
        if host.iter().count() != 1 {
            return Err(StatusCode::FORBIDDEN);
        }
        let host = host
            .iter()
            .next()
            .and_then(|v| v.to_str().ok())
            .ok_or(StatusCode::FORBIDDEN)?;
        if host != format!("127.0.0.1:{}", self.port) && host != format!("localhost:{}", self.port)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        if headers.contains_key(header::ORIGIN) {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(())
    }
    fn allows(&self, headers: &HeaderMap) -> Result<(), StatusCode> {
        self.transport(headers)?;
        let authorization = headers.get_all(header::AUTHORIZATION);
        if authorization.iter().count() != 1 {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let presented = authorization
            .iter()
            .next()
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        if presented.len() != self.session.len() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let different = presented
            .bytes()
            .zip(self.session.bytes())
            .fold(0u8, |sum, (a, b)| sum | (a ^ b));
        if different != 0 {
            return Err(StatusCode::UNAUTHORIZED);
        }
        Ok(())
    }
}
pub async fn protect(State(access): State<Access>, request: Request, next: Next) -> Response {
    if request.uri().path() == CHALLENGE_PATH && request.method() == Method::GET {
        if let Err(status) = access.transport(request.headers()) {
            return failure(status);
        }
        let challenges = request.headers().get_all("X-DecFit-Challenge");
        let challenge = challenges.iter().next().and_then(|v| v.to_str().ok());
        if challenges.iter().count() != 1 || !challenge.is_some_and(valid_token) {
            return failure(StatusCode::UNAUTHORIZED);
        }
        let proof = hex::encode(
            mac(
                &access.master,
                PROOF_DOMAIN,
                &[challenge.unwrap(), &access.server_nonce],
            )
            .finalize()
            .into_bytes(),
        );
        return (
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({"server_nonce":access.server_nonce,"proof":proof})),
        )
            .into_response();
    }
    if let Err(status) = access.allows(request.headers()) {
        return failure(status);
    }
    next.run(request).await
}
fn failure(status: StatusCode) -> Response {
    (status,Json(serde_json::json!({"error":{"code":if status==StatusCode::UNAUTHORIZED {"unauthorized"} else {"forbidden"},"message":"local API session credential and loopback Host are required; browser origins are not accepted"}}))).into_response()
}

/// Verify server possession before exposing an instance-only session credential.
/// The persistent owner key is never sent to the API.
pub async fn session_key(cache: &Path, port: u16, timeout: Duration) -> Result<String> {
    let master = read_key(cache, port)?;
    let client = crate::local_tls::client_builder(cache, port, timeout)?.build()?;
    prove_session(&client, &master, port, timeout).await
}

async fn prove_session(
    client: &reqwest::Client,
    master: &str,
    port: u16,
    timeout: Duration,
) -> Result<String> {
    let challenge = random_token()?;
    let mut response = client
        .get(format!("https://127.0.0.1:{port}{CHALLENGE_PATH}"))
        .timeout(timeout.min(Duration::from_secs(3)))
        .header("X-DecFit-Challenge", &challenge)
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > 1024 {
            bail!("local API identity response exceeds limit")
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).context("local API identity response is invalid")?;
    let nonce = value["server_nonce"]
        .as_str()
        .filter(|v| valid_token(v))
        .context("local API instance nonce is invalid")?;
    let proof = value["proof"]
        .as_str()
        .filter(|v| valid_token(v))
        .context("local API identity proof is invalid")?;
    mac(master, PROOF_DOMAIN, &[&challenge, nonce])
        .verify_slice(&hex::decode(proof)?)
        .map_err(|_| anyhow::anyhow!("local API identity proof failed; no credential was sent"))?;
    Ok(session(master, nonce))
}

struct Connection {
    transport: reqwest::Client,
    certificate: Vec<u8>,
    session: String,
    revision: u64,
}
struct ClientState {
    cache: PathBuf,
    port: u16,
    timeout: Duration,
    connection: tokio::sync::RwLock<Connection>,
    refresh: tokio::sync::Mutex<()>,
}

/// One verified transport pool per selected cache/port. Normal requests do not
/// read credentials, read certificates, or repeat the instance challenge.
#[derive(Clone)]
pub struct Client(Arc<ClientState>);

pub async fn client(cache: &Path, port: u16, timeout: Duration) -> Result<Client> {
    let certificate = crate::local_tls::certificate_pem(cache, port)?;
    let transport = crate::local_tls::client_builder_from_pem(&certificate, timeout)?.build()?;
    let master = read_key(cache, port)?;
    let session = prove_session(&transport, &master, port, timeout).await?;
    Ok(Client(Arc::new(ClientState {
        cache: cache.to_owned(),
        port,
        timeout,
        connection: tokio::sync::RwLock::new(Connection {
            transport,
            certificate,
            session,
            revision: 0,
        }),
        refresh: tokio::sync::Mutex::new(()),
    })))
}

impl Client {
    pub fn get(&self, url: impl AsRef<str>) -> RequestBuilder {
        self.request(reqwest::Method::GET, url.as_ref())
    }
    pub fn post(&self, url: impl AsRef<str>) -> RequestBuilder {
        self.request(reqwest::Method::POST, url.as_ref())
    }
    fn request(&self, method: reqwest::Method, url: &str) -> RequestBuilder {
        RequestBuilder {
            client: self.clone(),
            method,
            url: url.to_owned(),
            body: Ok(None),
        }
    }
    async fn refresh(&self, previous_revision: u64) -> Result<()> {
        let _refresh = self.0.refresh.lock().await;
        let current = self.0.connection.read().await;
        if current.revision != previous_revision {
            return Ok(());
        }
        // Read replacement trust only from the selected private cache. Network
        // failure never supplies a certificate or a persistent owner key.
        let certificate = crate::local_tls::certificate_pem(&self.0.cache, self.0.port)?;
        let transport = if certificate == current.certificate {
            current.transport.clone()
        } else {
            crate::local_tls::client_builder_from_pem(&certificate, self.0.timeout)?.build()?
        };
        let next_revision = current.revision.wrapping_add(1);
        drop(current);
        let master = read_key(&self.0.cache, self.0.port)?;
        let session = prove_session(&transport, &master, self.0.port, self.0.timeout).await?;
        *self.0.connection.write().await = Connection {
            transport,
            certificate,
            session,
            revision: next_revision,
        };
        Ok(())
    }
}

pub struct RequestBuilder {
    client: Client,
    method: reqwest::Method,
    url: String,
    body: Result<Option<Vec<u8>>>,
}
impl RequestBuilder {
    pub fn json<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Self {
        self.body = serde_json::to_vec(value).map(Some).map_err(Into::into);
        self
    }
    pub async fn send(self) -> Result<reqwest::Response> {
        let url = reqwest::Url::parse(&self.url)?;
        anyhow::ensure!(
            url.scheme() == "https"
                && url.host_str() == Some("127.0.0.1")
                && url.port_or_known_default() == Some(self.client.0.port)
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none(),
            "authenticated request must use the selected loopback origin and port"
        );
        let body = self.body?;
        let connection = self.client.0.connection.read().await;
        let revision = connection.revision;
        let transport = connection.transport.clone();
        let token = connection.session.clone();
        drop(connection);
        let send = |transport: reqwest::Client, token: String| {
            let mut request = transport
                .request(self.method.clone(), url.clone())
                .bearer_auth(token);
            if let Some(body) = &body {
                request = request
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body.clone());
            }
            request.send()
        };
        let response = match send(transport, token).await {
            Ok(response) => response,
            Err(error) => {
                // A transport failure can follow executed inference. Prepare
                // replacement trust for the next call, but never replay this one.
                if error.is_connect() {
                    let _ = self.client.refresh(revision).await;
                }
                return Err(error.into());
            }
        };
        if response.status() != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(response);
        }
        // This service's authentication middleware returns 401 before routing
        // to inference. Only that known-not-executed request may be retried.
        drop(response);
        self.client.refresh(revision).await?;
        let connection = self.client.0.connection.read().await;
        let transport = connection.transport.clone();
        let token = connection.session.clone();
        drop(connection);
        Ok(send(transport, token).await?)
    }
}
/// For a verified, owned native server using its independent ephemeral key.
fn session_headers(token: &str) -> Result<reqwest::header::HeaderMap> {
    let mut headers = reqwest::header::HeaderMap::new();
    let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))?;
    value.set_sensitive(true);
    headers.insert(reqwest::header::AUTHORIZATION, value);
    Ok(headers)
}
pub fn token_client(token: &str, timeout: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .default_headers(session_headers(token)?)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()?)
}
