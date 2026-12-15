//! Cache-scoped HTTPS. Trust is explicit and never installed in the OS store.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    },
};

pub fn certificate_path(cache: &Path, port: u16) -> PathBuf {
    cache.join("tls").join(format!("api-{port}.pem"))
}
pub(crate) fn legacy_identity_path(cache: &Path, port: u16) -> PathBuf {
    cache.join("tls").join(format!("api-{port}.json"))
}
fn identity_path(cache: &Path, port: u16) -> PathBuf {
    legacy_identity_path(cache, port)
}
pub fn resolved_certificate_path(cache: &Path, port: u16) -> Result<PathBuf> {
    Ok(certificate_path(
        &crate::auth::trust_root(cache, port)?,
        port,
    ))
}
pub(crate) fn validate_identity(cache: &Path, port: u16) -> Result<()> {
    let identity: Identity = serde_json::from_slice(&crate::safe_fs::read_private(
        &legacy_identity_path(cache, port),
    )?)?;
    config(&identity)?;
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    certificate: String,
    private_key: String,
}
fn config(identity: &Identity) -> Result<Arc<rustls::ServerConfig>> {
    let cert = CertificateDer::from_pem_slice(identity.certificate.as_bytes())
        .context("managed HTTPS certificate is invalid")?;
    let key = PrivateKeyDer::from_pem_slice(identity.private_key.as_bytes())
        .context("managed HTTPS key is invalid")?;
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .context("managed HTTPS certificate/key do not match")?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}
/// Only service startup creates identity. Clients fail closed if trust is absent.
pub fn ensure_identity(cache: &Path, port: u16) -> Result<Arc<rustls::ServerConfig>> {
    let active_root = crate::auth::trust_root(cache, port)?;
    let cache = active_root.as_path();
    let root = cache.join("tls");
    crate::safe_fs::create_private_dir_all(&root)?;
    let _lock = crate::operation::OperationLock::acquire(&root)?;
    let path = identity_path(cache, port);
    let identity = if path.try_exists()? {
        serde_json::from_slice::<Identity>(&crate::safe_fs::read_private(&path)?)
            .context("managed HTTPS identity is invalid; keep this cache private")?
    } else {
        let key = rcgen::KeyPair::generate()?;
        let mut params =
            rcgen::CertificateParams::new(vec!["127.0.0.1".into(), "localhost".into()])?;
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "DecFit local API");
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let certificate = params.self_signed(&key)?;
        let identity = Identity {
            certificate: certificate.pem(),
            private_key: key.serialize_pem(),
        };
        config(&identity)?;
        crate::safe_fs::atomic_write(&path, &serde_json::to_vec(&identity)?)?;
        identity
    };
    let server = config(&identity)?;
    let cert_path = certificate_path(cache, port);
    if !cert_path.try_exists()?
        || crate::safe_fs::read_private(&cert_path)? != identity.certificate.as_bytes()
    {
        // The private identity is authoritative. Repair its derived public PEM
        // without changing the trusted certificate or private key.
        crate::safe_fs::atomic_write(&cert_path, identity.certificate.as_bytes())?;
    }
    Ok(server)
}
pub fn certificate_pem(cache: &Path, port: u16) -> Result<Vec<u8>> {
    let pem = crate::safe_fs::read_private(&resolved_certificate_path(cache, port)?).context(
        "managed HTTPS certificate is unavailable; run decfit up for this cache and port",
    )?;
    CertificateDer::from_pem_slice(&pem).context("managed HTTPS certificate is invalid")?;
    Ok(pem)
}
pub fn client_builder(
    cache: &Path,
    port: u16,
    timeout: Duration,
) -> Result<reqwest::ClientBuilder> {
    client_builder_from_pem(&certificate_pem(cache, port)?, timeout)
}
pub fn client_builder_from_pem(pem: &[u8], timeout: Duration) -> Result<reqwest::ClientBuilder> {
    let certificate = reqwest::Certificate::from_pem(pem)?;
    Ok(reqwest::Client::builder()
        .tls_built_in_root_certs(false)
        .add_root_certificate(certificate)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout))
}

#[derive(Clone, Copy)]
struct Limits {
    connections: usize,
    handshake: Duration,
    header: Duration,
    body_idle: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            connections: crate::batching::QUEUE_CAPACITY * 2,
            handshake: Duration::from_secs(5),
            header: Duration::from_secs(5),
            body_idle: Duration::from_secs(5),
        }
    }
}

// The permit follows the IO, including an upgraded connection. A completed TLS
// handshake must not return its connection slot while HTTP still owns the stream.
struct Connection {
    tls: tokio_rustls::server::TlsStream<TcpStream>,
    _permit: OwnedSemaphorePermit,
}
impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tls).poll_read(cx, buf)
    }
}
impl AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.tls).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tls).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tls).poll_shutdown(cx)
    }
}

/// Cache-scoped HTTP/1.1, with one slot from TCP acceptance through connection
/// closure. Header deadlines include idle keep-alive; body deadlines bound each
/// wait for input data. Neither deadline limits model computation after input.
pub struct Listener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<io::Result<(Connection, SocketAddr)>>,
    slots: Arc<Semaphore>,
    limits: Limits,
}
impl Listener {
    pub fn new(tcp: TcpListener, config: Arc<rustls::ServerConfig>) -> Self {
        Self::with_limits(tcp, config, Limits::default())
    }
    fn with_limits(tcp: TcpListener, config: Arc<rustls::ServerConfig>, limits: Limits) -> Self {
        assert!(limits.connections > 0);
        Self {
            tcp,
            acceptor: config.into(),
            handshakes: JoinSet::new(),
            slots: Arc::new(Semaphore::new(limits.connections)),
            limits,
        }
    }

    async fn accept(&mut self) -> (Connection, SocketAddr) {
        loop {
            tokio::select! {
                completed = self.handshakes.join_next(), if !self.handshakes.is_empty() => {
                    if let Some(Ok(Ok(connection))) = completed { return connection; }
                }
                accepted = async {
                    let permit = self.slots.clone().acquire_owned().await
                        .map_err(io::Error::other)?;
                    let (stream, address) = self.tcp.accept().await?;
                    Ok::<_, io::Error>((stream, address, permit))
                } => {
                    match accepted {
                        Ok((stream, address, permit)) => {
                            let acceptor = self.acceptor.clone();
                            let deadline = self.limits.handshake;
                            self.handshakes.spawn(async move {
                                let tls = tokio::time::timeout(deadline, acceptor.accept(stream))
                                    .await.map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
                                Ok((Connection { tls, _permit: permit }, address))
                            });
                        }
                        Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                    }
                }
            }
        }
    }

    pub async fn serve(
        mut self,
        app: axum::Router,
        shutdown: impl std::future::Future<Output = ()>,
    ) -> io::Result<()> {
        use hyper_util::{
            rt::{TokioIo, TokioTimer},
            service::TowerToHyperService,
        };
        let app = app.layer(tower_http::timeout::RequestBodyTimeoutLayer::new(
            self.limits.body_idle,
        ));
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let mut connections = JoinSet::new();
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                _ = &mut shutdown => break,
                _ = connections.join_next(), if !connections.is_empty() => {},
                (stream, _) = self.accept() => {
                    let service = TowerToHyperService::new(app.clone().into_service::<hyper::body::Incoming>());
                    let mut stopped = stopped.clone();
                    let deadline = self.limits.header;
                    connections.spawn(async move {
                        // Match the only advertised ALPN protocol. Direct HTTP/1
                        // starts its timer even when the client sends no bytes.
                        let mut builder = hyper::server::conn::http1::Builder::new();
                        builder.timer(TokioTimer::new()).header_read_timeout(deadline);
                        let connection = builder.serve_connection(TokioIo::new(stream), service).with_upgrades();
                        tokio::pin!(connection);
                        tokio::select! {
                            _ = &mut connection => {},
                            _ = stopped.changed() => {
                                connection.as_mut().graceful_shutdown();
                                let _ = connection.await;
                            }
                        }
                    });
                }
            }
        }
        // No new accepts during graceful shutdown. Incomplete TLS handshakes
        // have no request to finish; cancel and reap them before draining HTTP.
        self.handshakes.abort_all();
        while self.handshakes.join_next().await.is_some() {}
        drop(self);
        let _ = stop.send(true);
        while connections.join_next().await.is_some() {}
        Ok(())
    }
}
