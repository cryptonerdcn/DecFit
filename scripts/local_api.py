"""Use a cache-scoped CLI to verify the local server and obtain its session key.

No persistent credential is read or sent by this helper. No proxy or redirect
can receive an authenticated request. The supplied CLI is a trusted input.
"""
from pathlib import Path
import json
import re
import subprocess
import ssl
import threading
import urllib.error
import urllib.parse
import urllib.request


def session_key(binary, cache, port):
    binary = Path(binary).resolve(strict=True)
    cache = Path(cache).absolute()
    if not 1 <= int(port) <= 65535:
        raise ValueError("invalid local API port")
    result = subprocess.run([str(binary), "--cache-dir", str(cache), "--port", str(port), "api-key"],
                            capture_output=True, text=True, timeout=15)
    if result.returncode:
        raise RuntimeError("local API identity verification failed; check the selected CLI, cache and service")
    key = result.stdout.strip()
    if not re.fullmatch(r"[0-9a-f]{64}", key):
        raise RuntimeError("local API session credential has an invalid format")
    return key


def tls_context(binary, cache, port):
    """Load only the selected private cache certificate through the trusted CLI."""
    binary = Path(binary).resolve(strict=True)
    if not 1 <= int(port) <= 65535:
        raise ValueError("invalid local API port")
    result = subprocess.run([str(binary), "--cache-dir", str(Path(cache).absolute()),
                             "--port", str(port), "api-certificate", "--pem"],
                            capture_output=True, text=True, timeout=15)
    if result.returncode:
        raise RuntimeError("managed HTTPS certificate is unavailable; check the selected CLI and cache")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_verify_locations(cadata=result.stdout)
    return context


def _trust_revision(cache, port):
    """A cheap invalidation signal; only the trusted CLI supplies trust data."""
    pointer = Path(cache) / "api-trust" / str(port) / "active.json"
    try:
        value = pointer.lstat()
    except FileNotFoundError:
        return None
    return (value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns, value.st_ctime_ns)


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, message, headers, new_url):
        return None


class LocalOpener:
    def __init__(self, binary, cache, port, base_url=None):
        self.binary, self.cache, self.port = binary, cache, int(port)
        self.base_url = (base_url or f"https://127.0.0.1:{port}").rstrip("/")
        self._origin(self.base_url, root=True)
        self._opener = None
        self._session = None
        self._trust_revision = _trust_revision(self.cache, self.port)

    def _origin(self, url, root=False):
        value = urllib.parse.urlsplit(url)
        if (value.scheme != "https" or value.hostname != "127.0.0.1"
                or value.port != self.port or value.username or value.password
                or value.fragment or (root and (value.path not in ("", "/") or value.query))):
            raise ValueError("authenticated requests must use the selected loopback origin and port")
        if not root:
            expected = urllib.parse.urlsplit(self.base_url)
            if value.netloc != expected.netloc:
                raise ValueError("authenticated request origin differs from the selected service")

    def open(self, request, timeout=30):
        if isinstance(request, str):
            request = urllib.request.Request(request)
        self._origin(request.full_url)
        revision = _trust_revision(self.cache, self.port)
        if revision != self._trust_revision:
            self._opener, self._session = None, None
            self._trust_revision = revision
        if self._opener is None:
            self._opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect(),
                urllib.request.HTTPSHandler(context=tls_context(self.binary, self.cache, self.port)))
        for attempt in range(2):
            if self._session is None:
                self._session = session_key(self.binary, self.cache, self.port)
            request.remove_header("Authorization")
            request.add_unredirected_header("Authorization", "Bearer " + self._session)
            try:
                return self._opener.open(request, timeout=timeout)
            except urllib.error.HTTPError as error:
                if error.code != 401 or attempt:
                    raise
                # An unauthenticated request did not reach inference; one refresh
                # supports a deliberate managed restart during lifecycle checks.
                error.close()
                self._session = None
            except urllib.error.URLError:
                # Do not replay a request after a transport failure. Obtain new
                # trust through the selected CLI on the next caller's request.
                self._opener = None
                self._session = None
                raise
        raise RuntimeError("local API authentication failed")

    def request_json(self, endpoint, body=None, raw=None, *, timeout=30):
        """Return the HTTP status and parsed JSON, including HTTP error bodies.

        Raw bytes permit deliberate malformed-input checks. Transport errors and
        invalid response JSON still raise; this operation adds no request retry.
        """
        if not endpoint.startswith("/") or endpoint.startswith("//"):
            raise ValueError("local API endpoint must be an absolute path")
        data = raw
        if data is None and body is not None:
            data = json.dumps(body, ensure_ascii=False).encode()
        request = urllib.request.Request(self.base_url + endpoint, data=data,
                                         headers={"Content-Type": "application/json"})
        try:
            response = self.open(request, timeout=timeout)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            return response.code, json.load(response)


def local_opener(binary, cache, port, base_url=None):
    return LocalOpener(binary, cache, port, base_url)


class LocalSdkClient:
    """Pooled httpx2 transport for the supported official SDK request subset.

    The SDK can keep one instance across a managed restart. Only a 401 is
    replayed. A changed local trust pointer refreshes before sending. A failed
    transport prepares local trust for the next call.
    """
    def __init__(self, binary, cache, port, timeout=180):
        import httpx2
        self._httpx = httpx2
        self.binary, self.cache, self.port = binary, cache, int(port)
        self._scope = LocalOpener(binary, cache, port)
        self._timeout = timeout
        self._lock = threading.Lock()
        self._session = None
        self._trust_revision = _trust_revision(self.cache, self.port)
        self._client = self._new_client()

    def _new_client(self):
        return self._httpx.Client(verify=tls_context(self.binary, self.cache, self.port),
                                  trust_env=False, follow_redirects=False, timeout=self._timeout)

    @property
    def timeout(self):
        return self._client.timeout

    def _token(self, previous=None):
        with self._lock:
            if self._session is None or self._session == previous:
                self._session = session_key(self.binary, self.cache, self.port)
            return self._session

    def _refresh_trust(self):
        revision = _trust_revision(self.cache, self.port)
        if revision != self._trust_revision:
            with self._lock:
                revision = _trust_revision(self.cache, self.port)
                if revision != self._trust_revision:
                    replacement = self._new_client()
                    self._client.close()
                    self._client, self._session = replacement, None
                    self._trust_revision = revision

    def request(self, method, url, **kwargs):
        self._scope._origin(str(url))
        self._refresh_trust()
        token = self._token()
        for attempt in range(2):
            headers = dict(kwargs.get("headers") or {})
            headers = {key: value for key, value in headers.items() if key.lower() != "authorization"}
            headers["Authorization"] = "Bearer " + token
            kwargs["headers"] = headers
            # Caller/SDK settings cannot enable a proxy, foreign origin or redirect.
            kwargs["follow_redirects"] = False
            try:
                response = self._client.request(method, url, **kwargs)
            except self._httpx.ConnectError:
                try:
                    with self._lock:
                        revision = _trust_revision(self.cache, self.port)
                        replacement = self._new_client()
                        self._client.close()
                        self._client, self._session = replacement, None
                        self._trust_revision = revision
                except Exception:
                    pass
                raise
            if response.status_code != 401 or attempt:
                return response
            response.close()
            token = self._token(token)
        raise RuntimeError("local SDK authentication failed")

    def close(self):
        self._client.close()

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()


class AsyncLocalSdkClient:
    """Async form of LocalSdkClient with the same no-ambiguous-replay rule."""
    def __init__(self, binary, cache, port, timeout=180):
        import asyncio
        import httpx2
        self._asyncio, self._httpx = asyncio, httpx2
        self.binary, self.cache, self.port = binary, cache, int(port)
        self._scope = LocalOpener(binary, cache, port)
        self._timeout = timeout
        self._lock = asyncio.Lock()
        self._session = None
        self._trust_revision = _trust_revision(self.cache, self.port)
        self._client = self._new_client(tls_context(binary, cache, port))

    def _new_client(self, context):
        return self._httpx.AsyncClient(verify=context, trust_env=False,
                                       follow_redirects=False, timeout=self._timeout)

    @property
    def timeout(self):
        return self._client.timeout

    async def _token(self, previous=None):
        async with self._lock:
            if self._session is None or self._session == previous:
                self._session = await self._asyncio.to_thread(session_key, self.binary, self.cache, self.port)
            return self._session

    async def _refresh_trust(self):
        revision = _trust_revision(self.cache, self.port)
        if revision != self._trust_revision:
            async with self._lock:
                revision = _trust_revision(self.cache, self.port)
                if revision != self._trust_revision:
                    context = await self._asyncio.to_thread(tls_context, self.binary, self.cache, self.port)
                    replacement = self._new_client(context)
                    await self._client.aclose()
                    self._client, self._session = replacement, None
                    self._trust_revision = revision

    async def request(self, method, url, **kwargs):
        self._scope._origin(str(url))
        await self._refresh_trust()
        token = await self._token()
        for attempt in range(2):
            headers = dict(kwargs.get("headers") or {})
            headers = {key: value for key, value in headers.items() if key.lower() != "authorization"}
            headers["Authorization"] = "Bearer " + token
            kwargs["headers"] = headers
            kwargs["follow_redirects"] = False
            try:
                response = await self._client.request(method, url, **kwargs)
            except self._httpx.ConnectError:
                try:
                    async with self._lock:
                        revision = _trust_revision(self.cache, self.port)
                        context = await self._asyncio.to_thread(tls_context, self.binary, self.cache, self.port)
                        replacement = self._new_client(context)
                        await self._client.aclose()
                        self._client, self._session = replacement, None
                        self._trust_revision = revision
                except Exception:
                    pass
                raise
            if response.status_code != 401 or attempt:
                return response
            await response.aclose()
            token = await self._token(token)
        raise RuntimeError("local SDK authentication failed")

    async def aclose(self):
        await self._client.aclose()

    async def __aenter__(self):
        return self

    async def __aexit__(self, *args):
        await self.aclose()
