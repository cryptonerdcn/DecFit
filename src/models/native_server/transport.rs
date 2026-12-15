//! A verified native connection is reused for the lifetime of its socket.
//! A replacement connection is checked before it can receive a token or state.
use anyhow::{Context, Result, ensure};
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::mpsc,
    time::{Duration, Instant},
};

struct ConnectionTask(tokio::task::JoinHandle<()>);
impl Drop for ConnectionTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Connected {
    sender: hyper::client::conn::http1::SendRequest<Body>,
    _task: ConnectionTask,
    port: u16,
}
impl Connected {
    async fn open(
        port: u16,
        mut owned: impl FnMut(std::net::SocketAddr, std::net::SocketAddr) -> Result<bool>,
    ) -> Result<Self> {
        let socket =
            tokio::net::TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).await?;
        // Check the exact connected four-tuple before writing private data.
        let local = socket.local_addr()?;
        let peer = socket.peer_addr()?;
        let started = Instant::now();
        while !owned(local, peer)? {
            ensure!(
                started.elapsed() < Duration::from_millis(500),
                "native connected socket owner could not be verified"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(socket)).await?;
        let task = ConnectionTask(tokio::spawn(async move {
            let _ = connection.await;
        }));
        Ok(Self {
            sender,
            _task: task,
            port,
        })
    }

    async fn request(
        &mut self,
        token: &str,
        method: Method,
        path: &str,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>> {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, format!("127.0.0.1:{}", self.port))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(bytes))?;
        // No connector or implicit retry can transfer this request to another
        // listener. An error belongs to this request and is returned as such.
        let response = self.sender.send_request(request).await?;
        ensure!(
            response.status().is_success(),
            "native HTTP response was not successful"
        );
        Ok(to_bytes(Body::new(response.into_body()), 8 * 1024 * 1024)
            .await?
            .to_vec())
    }
}

struct Exchange {
    method: Method,
    path: String,
    body: Vec<u8>,
    deadline: Instant,
    reply: mpsc::SyncSender<Result<Vec<u8>>>,
}

/// One IO thread and one runtime serve all requests for an owned native server.
/// In particular, per-question tokenization does not create a runtime or socket.
/// The worker owns the sender and its connected-socket proof together.
pub(super) struct Session {
    requests: Option<tokio::sync::mpsc::Sender<Exchange>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Session {
    pub(super) fn new(owner: super::OwnedServer, url: &str, token: String) -> Result<Self> {
        let url = reqwest::Url::parse(url)?;
        ensure!(
            url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1")
                && url.username().is_empty()
                && url.password().is_none(),
            "invalid native endpoint"
        );
        let port = url.port().context("native endpoint has no port")?;
        let (requests, mut receiver) = tokio::sync::mpsc::channel::<Exchange>(1);
        let thread = std::thread::Builder::new().name("decfit-native-io".into()).spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                return;
            };
            runtime.block_on(async move {
                let mut connection: Option<Connected> = None;
                while let Some(exchange) = receiver.recv().await {
                    let result = tokio::time::timeout_at(
                        tokio::time::Instant::from_std(exchange.deadline),
                        async {
                            ensure!(owner.same_incarnation(), "native process identity changed before authenticated request");
                            if connection.as_ref().is_none_or(|c| c.sender.is_closed()) {
                                // Argument/executable and socket-owner checks are
                                // connection setup work, never warm-request work.
                                connection = Some(Connected::open(port, |client, server| {
                                    ensure!(owner.matches(), "native process identity changed before authenticated request");
                                    Ok(super::connection_owner::owns(owner.pid, client, server)? && owner.same_incarnation())
                                }).await?);
                            }
                            connection.as_mut().context("native connection is missing")?
                                .request(&token, exchange.method, &exchange.path, exchange.body).await
                        },
                    ).await.context("native HTTP request exceeded its deadline").and_then(|r| r);
                    if result.is_err() {
                        connection.take();
                    }
                    let _ = exchange.reply.send(result);
                }
            });
        }).context("starting native connection worker")?;
        Ok(Self {
            requests: Some(requests),
            thread: Some(thread),
        })
    }

    pub(super) fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T> {
        self.json_until(method, path, body, Instant::now() + Duration::from_secs(30))
    }

    pub(super) fn json_until<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        deadline: Instant,
    ) -> Result<T> {
        let bytes = body
            .map(serde_json::to_vec)
            .transpose()?
            .unwrap_or_default();
        let (reply, response) = mpsc::sync_channel(1);
        self.requests
            .as_ref()
            .context("native connection worker stopped")?
            .try_send(Exchange {
                method,
                path: path.into(),
                body: bytes,
                deadline,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("native connection worker is unavailable"))?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        let bytes = response.recv_timeout(remaining).context(
            "native HTTP request exceeded its deadline or its connection worker stopped",
        )??;
        Ok(serde_json::from_slice(&bytes)?)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
