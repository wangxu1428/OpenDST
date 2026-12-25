#!/usr/bin/env python3
"""Pure-stdlib CLI helper to sync bundles/artifacts with a Google Colab runtime.

Supports the Jupyter Server Contents/Files HTTP API authenticated via the
``X-Colab-Runtime-Proxy-Token`` header, with optional HTTP(S) proxy support
(``HTTP_PROXY``/``HTTPS_PROXY`` or ``--proxy``), automatic remote directory
creation, and base64 chunked uploads (<= 12 MB per chunk).

Subcommands:
    pack-bundle  Create a git bundle or dirty working-tree tar.gz
    upload       Upload a local file via PUT /api/contents/{remote}
    download     Download a remote file via GET /files/{remote}
    --self-test  Run offline unittest suite against a local mock HTTP server
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import http.server
import io
import json
import os
import posixpath
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

TOKEN_HEADER = "X-Colab-Runtime-Proxy-Token"
TOKEN_ENV_VARS = ("COLAB_RUNTIME_PROXY_TOKEN", "COLAB_PROXY_TOKEN")

# 9,000,000 raw bytes -> exactly 12,000,000 base64 chars (12 MB decimal, < 12 MiB).
# Divisible by 3 so every non-final chunk encodes cleanly with no '=' padding.
MAX_BASE64_CHUNK_BYTES = 12_000_000
DEFAULT_RAW_CHUNK_BYTES = (MAX_BASE64_CHUNK_BYTES // 4) * 3  # 9_000_000
DEFAULT_TIMEOUT_SEC = 120.0
DEFAULT_EXCLUDES = ("target", ".cache")
DOWNLOAD_STREAM_BYTES = 1024 * 1024


class SyncError(RuntimeError):
    """Raised when a sync operation fails validation or an HTTP/git call."""


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while True:
            block = f.read(1024 * 1024)
            if not block:
                break
            h.update(block)
    return h.hexdigest()


def _normalize_base_url(url: str) -> str:
    cleaned = url.strip().rstrip("/")
    parsed = urllib.parse.urlparse(cleaned)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        raise SyncError(f"Invalid runtime URL: {url!r}")
    return cleaned


def _normalize_remote_path(remote: str) -> str:
    """Normalize a relative POSIX remote path and reject traversal."""
    text = remote.strip().replace("\\", "/").lstrip("/")
    if not text:
        raise SyncError(f"Invalid empty remote path: {remote!r}")
    parts = [p for p in text.split("/") if p not in ("", ".")]
    if not parts:
        raise SyncError(f"Invalid remote path: {remote!r}")
    for part in parts:
        if part == "..":
            raise SyncError(f"Path traversal ('..') not allowed in remote path: {remote!r}")
    return "/".join(parts)


def _quote_remote_path(remote: str) -> str:
    normalized = _normalize_remote_path(remote)
    return "/".join(urllib.parse.quote(seg, safe="") for seg in normalized.split("/"))


def _resolve_token(token: str | None) -> str:
    if token:
        return token
    for env_name in TOKEN_ENV_VARS:
        val = os.environ.get(env_name, "").strip()
        if val:
            return val
    raise SyncError(
        "Missing proxy token. Pass --token <token> or set "
        f"{' / '.join(TOKEN_ENV_VARS)}."
    )


def _build_opener(url: str, proxy: str | None) -> urllib.request.OpenerDirector:
    if proxy:
        handler = urllib.request.ProxyHandler({"http": proxy, "https": proxy})
        return urllib.request.build_opener(handler)
    host = (urllib.parse.urlparse(url).hostname or "").lower()
    if host in ("127.0.0.1", "localhost", "::1"):
        # Avoid system proxies (e.g. Clash) intercepting local mocks/tunnels.
        return urllib.request.build_opener(urllib.request.ProxyHandler({}))
    # Honors HTTP_PROXY / HTTPS_PROXY / NO_PROXY from environment.
    return urllib.request.build_opener(urllib.request.ProxyHandler())


def _normalize_chunk_size(raw_chunk_size: int) -> int:
    if raw_chunk_size <= 0:
        raise SyncError(f"chunk-size must be positive, got {raw_chunk_size}")
    capped = min(raw_chunk_size, DEFAULT_RAW_CHUNK_BYTES)
    if capped >= 3:
        capped = (capped // 3) * 3
    return capped


def _http_json_request(
    opener: urllib.request.OpenerDirector,
    method: str,
    url: str,
    token: str,
    payload: dict[str, Any] | None,
    timeout: float,
) -> tuple[int, str]:
    headers = {
        TOKEN_HEADER: token,
        "Accept": "application/json",
    }
    data: bytes | None = None
    if payload is not None:
        data = json.dumps(payload).encode("utf-8")
        headers["Content-Type"] = "application/json"

    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with opener.open(req, timeout=timeout) as resp:
            body = resp.read().decode("utf-8", errors="replace")
            return int(resp.status), body
    except urllib.error.HTTPError as exc:
        body = ""
        try:
            body = exc.read().decode("utf-8", errors="replace")
        except Exception:
            pass
        return int(exc.code), body
    except urllib.error.URLError as exc:
        raise SyncError(f"HTTP {method} {url} failed: {exc.reason}") from exc


def ensure_remote_dirs(
    opener: urllib.request.OpenerDirector,
    base_url: str,
    token: str,
    remote_dir: str,
    timeout: float,
) -> list[str]:
    """Ensure every directory prefix of remote_dir exists via Contents API."""
    if not remote_dir or remote_dir == ".":
        return []
    parts = _normalize_remote_path(remote_dir).split("/")
    created: list[str] = []
    prefix_parts: list[str] = []
    for part in parts:
        prefix_parts.append(part)
        prefix = "/".join(prefix_parts)
        quoted = _quote_remote_path(prefix)
        check_url = f"{base_url}/api/contents/{quoted}?content=0"
        status, body = _http_json_request(opener, "GET", check_url, token, None, timeout)
        if status == 200:
            try:
                info = json.loads(body)
            except json.JSONDecodeError:
                info = {}
            if info.get("type") == "directory":
                continue
            if info.get("type") and info.get("type") != "directory":
                raise SyncError(
                    f"Remote path {prefix!r} exists and is {info.get('type')!r}, not directory"
                )
            continue
        if status not in (404,):
            raise SyncError(
                f"Checking remote dir {prefix!r} failed with HTTP {status}: {body[:300]}"
            )

        put_url = f"{base_url}/api/contents/{quoted}"
        status, body = _http_json_request(
            opener, "PUT", put_url, token, {"type": "directory"}, timeout
        )
        if status in (200, 201):
            created.append(prefix)
        elif status == 409:
            # Directory may have been created concurrently; verify it's a dir.
            v_status, v_body = _http_json_request(opener, "GET", check_url, token, None, timeout)
            if v_status == 200:
                try:
                    v_info = json.loads(v_body)
                except json.JSONDecodeError:
                    v_info = {}
                if v_info.get("type") == "directory":
                    continue
            raise SyncError(
                f"Creating remote dir {prefix!r} returned HTTP 409: {body[:300]}"
            )
        else:
            raise SyncError(
                f"Creating remote dir {prefix!r} failed with HTTP {status}: {body[:300]}"
            )
    return created


def upload_file(
    base_url: str,
    token: str,
    local_path: Path,
    remote_path: str,
    *,
    proxy: str | None = None,
    chunk_size: int = DEFAULT_RAW_CHUNK_BYTES,
    timeout: float = DEFAULT_TIMEOUT_SEC,
    mkdir: bool = True,
) -> dict[str, Any]:
    """Upload a local file to Colab via PUT /api/contents/{remote}."""
    base_url = _normalize_base_url(base_url)
    token = _resolve_token(token)
    remote = _normalize_remote_path(remote_path)
    raw_chunk_size = _normalize_chunk_size(chunk_size)

    if not local_path.exists() or not local_path.is_file():
        raise SyncError(f"Local file not found or not a regular file: {local_path}")

    file_size = local_path.stat().st_size
    sha256 = _sha256_file(local_path)
    opener = _build_opener(base_url, proxy)

    created_dirs: list[str] = []
    parent_dir = posixpath.dirname(remote)
    if mkdir and parent_dir:
        created_dirs = ensure_remote_dirs(opener, base_url, token, parent_dir, timeout)

    encoded_remote = _quote_remote_path(remote)
    put_url = f"{base_url}/api/contents/{encoded_remote}"
    file_name = posixpath.basename(remote)

    statuses: list[int] = []
    if file_size <= raw_chunk_size:
        raw = local_path.read_bytes()
        b64 = base64.b64encode(raw).decode("ascii")
        if len(b64) > MAX_BASE64_CHUNK_BYTES:
            raise SyncError(f"Encoded chunk exceeds {MAX_BASE64_CHUNK_BYTES} bytes")
        payload: dict[str, Any] = {
            "type": "file",
            "format": "base64",
            "name": file_name,
            "path": remote,
            "content": b64,
        }
        status, body = _http_json_request(opener, "PUT", put_url, token, payload, timeout)
        if status not in (200, 201):
            raise SyncError(
                f"Upload failed for {remote!r} with HTTP {status}: {body[:300]}"
            )
        statuses.append(status)
        chunk_count = 1
    else:
        total_chunks = (file_size + raw_chunk_size - 1) // raw_chunk_size
        chunk_count = 0
        with local_path.open("rb") as f:
            for idx in range(1, total_chunks + 1):
                raw = f.read(raw_chunk_size)
                if not raw:
                    break
                is_last = idx == total_chunks
                chunk_marker = -1 if is_last else idx
                b64 = base64.b64encode(raw).decode("ascii")
                if len(b64) > MAX_BASE64_CHUNK_BYTES:
                    raise SyncError(f"Encoded chunk exceeds {MAX_BASE64_CHUNK_BYTES} bytes")
                payload = {
                    "type": "file",
                    "format": "base64",
                    "name": file_name,
                    "path": remote,
                    "content": b64,
                    "chunk": chunk_marker,
                }
                status, body = _http_json_request(opener, "PUT", put_url, token, payload, timeout)
                if status not in (200, 201):
                    raise SyncError(
                        f"Chunk {chunk_marker} ({idx}/{total_chunks}) upload failed for "
                        f"{remote!r} with HTTP {status}: {body[:300]}"
                    )
                statuses.append(status)
                chunk_count += 1

    return {
        "op": "upload",
        "local": str(local_path),
        "remote": remote,
        "size_bytes": file_size,
        "sha256": sha256,
        "chunks": chunk_count,
        "created_dirs": created_dirs,
        "statuses": statuses,
    }


def download_file(
    base_url: str,
    token: str,
    remote_path: str,
    local_path: Path,
    *,
    proxy: str | None = None,
    timeout: float = DEFAULT_TIMEOUT_SEC,
) -> dict[str, Any]:
    """Download raw bytes from Colab via GET /files/{remote}."""
    base_url = _normalize_base_url(base_url)
    token = _resolve_token(token)
    remote = _normalize_remote_path(remote_path)
    encoded_remote = _quote_remote_path(remote)
    get_url = f"{base_url}/files/{encoded_remote}"

    opener = _build_opener(base_url, proxy)
    req = urllib.request.Request(
        get_url,
        headers={TOKEN_HEADER: token},
        method="GET",
    )

    local_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = local_path.with_name(f".{local_path.name}.part.{os.getpid()}")
    h = hashlib.sha256()
    total_bytes = 0
    try:
        try:
            with opener.open(req, timeout=timeout) as resp:
                status = int(resp.status)
                if status != 200:
                    raise SyncError(f"Download failed for {remote!r} with HTTP {status}")
                with tmp_path.open("wb") as out_f:
                    while True:
                        block = resp.read(DOWNLOAD_STREAM_BYTES)
                        if not block:
                            break
                        out_f.write(block)
                        h.update(block)
                        total_bytes += len(block)
        except urllib.error.HTTPError as exc:
            body = ""
            try:
                body = exc.read().decode("utf-8", errors="replace")
            except Exception:
                pass
            raise SyncError(
                f"Download failed for {remote!r} with HTTP {exc.code}: {body[:300]}"
            ) from exc
        except urllib.error.URLError as exc:
            raise SyncError(f"HTTP GET {get_url} failed: {exc.reason}") from exc

        os.replace(tmp_path, local_path)
    except Exception:
        if tmp_path.exists():
            try:
                tmp_path.unlink()
            except OSError:
                pass
        raise

    return {
        "op": "download",
        "remote": remote,
        "local": str(local_path),
        "size_bytes": total_bytes,
        "sha256": h.hexdigest(),
        "status": 200,
    }


def pack_bundle(
    repo_dir: Path,
    out_path: Path,
    *,
    ref: str = "HEAD",
    include_dirty: bool = False,
    excludes: tuple[str, ...] = DEFAULT_EXCLUDES,
) -> dict[str, Any]:
    """Pack a git ref into a git bundle, or pack the full working tree as tar.gz."""
    repo_resolved = repo_dir.resolve()
    if not repo_resolved.exists() or not repo_resolved.is_dir():
        raise SyncError(f"Repository directory does not exist: {repo_dir}")

    out_resolved = out_path.resolve()
    out_resolved.parent.mkdir(parents=True, exist_ok=True)

    if not include_dirty:
        cmd = ["git", "-C", str(repo_resolved), "bundle", "create", str(out_resolved), ref]
        proc = subprocess.run(cmd, capture_output=True, text=True)
        if proc.returncode != 0:
            err = (proc.stderr or proc.stdout).strip()
            raise SyncError(f"git bundle create failed (rc={proc.returncode}): {err}")
        if not out_resolved.exists() or out_resolved.stat().st_size == 0:
            raise SyncError(f"git bundle produced empty or missing output: {out_resolved}")
        return {
            "op": "pack-bundle",
            "mode": "git-bundle",
            "repo": str(repo_resolved),
            "ref": ref,
            "out": str(out_resolved),
            "size_bytes": out_resolved.stat().st_size,
            "sha256": _sha256_file(out_resolved),
        }

    excluded_names = set(excludes)
    file_count = 0
    with tarfile.open(out_resolved, mode="w:gz") as tf:
        for root, dirnames, filenames in os.walk(repo_resolved):
            # Prune excluded directories in-place so large trees are never traversed.
            dirnames[:] = sorted(d for d in dirnames if d not in excluded_names)
            root_path = Path(root)
            for fname in sorted(filenames):
                full_path = root_path / fname
                try:
                    if full_path.resolve() == out_resolved:
                        continue
                except OSError:
                    pass
                rel = full_path.relative_to(repo_resolved).as_posix()
                tf.add(full_path, arcname=rel, recursive=False)
                file_count += 1

    return {
        "op": "pack-bundle",
        "mode": "tar-gz",
        "repo": str(repo_resolved),
        "out": str(out_resolved),
        "excludes": sorted(excluded_names),
        "file_count": file_count,
        "size_bytes": out_resolved.stat().st_size,
        "sha256": _sha256_file(out_resolved),
    }


def _rmtree_force(path: Path) -> None:
    def _on_exc(func: Any, target: str, _exc: BaseException) -> None:
        try:
            os.chmod(target, stat.S_IWRITE | stat.S_IREAD)
        except OSError:
            pass
        func(target)

    if path.exists():
        shutil.rmtree(path, onexc=_on_exc)


class _MockJupyterState:
    def __init__(self, expected_token: str) -> None:
        self.expected_token = expected_token
        self.lock = threading.Lock()
        self.dirs: set[str] = set()
        self.files: dict[str, bytes] = {}
        self.chunk_log: dict[str, list[int | None]] = {}
        self.requests: list[tuple[str, str, int]] = []


def _make_mock_handler(state: _MockJupyterState) -> type[http.server.BaseHTTPRequestHandler]:
    class MockJupyterHandler(http.server.BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:
            return

        def _send_json(self, code: int, obj: dict[str, Any]) -> None:
            body = json.dumps(obj).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def _check_auth(self) -> bool:
            if self.headers.get(TOKEN_HEADER) != state.expected_token:
                self._send_json(403, {"message": "Forbidden: invalid proxy token"})
                return False
            return True

        def _decode_path(self, prefix: str) -> str | None:
            parsed = urllib.parse.urlparse(self.path)
            if not parsed.path.startswith(prefix):
                return None
            raw = parsed.path[len(prefix) :]
            return "/".join(urllib.parse.unquote(seg) for seg in raw.split("/") if seg != "")

        def do_GET(self) -> None:
            if not self._check_auth():
                return
            contents_path = self._decode_path("/api/contents/")
            if contents_path is not None:
                with state.lock:
                    state.requests.append(("GET", self.path, 200 if (contents_path in state.dirs or contents_path in state.files) else 404))
                    if contents_path in state.dirs:
                        self._send_json(200, {"type": "directory", "path": contents_path})
                        return
                    if contents_path in state.files:
                        self._send_json(200, {"type": "file", "path": contents_path})
                        return
                self._send_json(404, {"message": "Not found"})
                return

            files_path = self._decode_path("/files/")
            if files_path is not None:
                with state.lock:
                    data = state.files.get(files_path)
                    state.requests.append(("GET", self.path, 200 if data is not None else 404))
                if data is None:
                    self._send_json(404, {"message": "File not found"})
                    return
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                return

            self._send_json(404, {"message": "Unknown endpoint"})

        def do_PUT(self) -> None:
            if not self._check_auth():
                return
            contents_path = self._decode_path("/api/contents/")
            if contents_path is None:
                self._send_json(404, {"message": "Unknown endpoint"})
                return
            length = int(self.headers.get("Content-Length", "0"))
            raw_body = self.rfile.read(length)
            payload = json.loads(raw_body.decode("utf-8"))
            item_type = payload.get("type")

            if item_type == "directory":
                with state.lock:
                    existed = contents_path in state.dirs
                    state.dirs.add(contents_path)
                    code = 200 if existed else 201
                    state.requests.append(("PUT", f"dir:{contents_path}", code))
                self._send_json(code, {"type": "directory", "path": contents_path})
                return

            if item_type == "file":
                if payload.get("format") != "base64":
                    self._send_json(400, {"message": "Expected format=base64"})
                    return
                chunk_bytes = base64.b64decode(payload["content"])
                chunk_num = payload.get("chunk")
                with state.lock:
                    state.chunk_log.setdefault(contents_path, []).append(chunk_num)
                    if chunk_num is None or chunk_num == 1:
                        existed = contents_path in state.files
                        state.files[contents_path] = chunk_bytes
                        code = 200 if existed else 201
                    else:
                        if contents_path not in state.files:
                            self._send_json(400, {"message": "Missing initial chunk"})
                            return
                        state.files[contents_path] += chunk_bytes
                        code = 200
                    state.requests.append(("PUT", f"file:{contents_path}:chunk={chunk_num}", code))
                self._send_json(code, {"type": "file", "path": contents_path})
                return

            self._send_json(400, {"message": f"Unsupported type: {item_type}"})

    return MockJupyterHandler


def _run_self_test() -> int:
    class ColabSyncSelfTest(unittest.TestCase):
        def setUp(self) -> None:
            self.tmp_dir = Path(tempfile.mkdtemp(prefix="colab_sync_test_"))
            self.token = "tok-test-12345"
            self.state = _MockJupyterState(self.token)
            handler = _make_mock_handler(self.state)
            self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
            self.port = self.server.server_address[1]
            self.base_url = f"http://127.0.0.1:{self.port}"
            self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
            self.thread.start()

        def tearDown(self) -> None:
            self.server.shutdown()
            self.server.server_close()
            self.thread.join(timeout=5)
            _rmtree_force(self.tmp_dir)

        def test_default_chunk_size_under_12mb(self) -> None:
            self.assertEqual(DEFAULT_RAW_CHUNK_BYTES % 3, 0)
            encoded_len = len(base64.b64encode(b"A" * DEFAULT_RAW_CHUNK_BYTES))
            self.assertLessEqual(encoded_len, MAX_BASE64_CHUNK_BYTES)

        def test_remote_path_validation(self) -> None:
            self.assertEqual(_normalize_remote_path("/a/b/c.bin"), "a/b/c.bin")
            self.assertEqual(_normalize_remote_path("a\\b\\./c.bin"), "a/b/c.bin")
            self.assertEqual(_quote_remote_path("dir one/my file.bin"), "dir%20one/my%20file.bin")
            for bad in ("", "/", ".", "../secret", "a/../../b"):
                with self.assertRaises(SyncError):
                    _normalize_remote_path(bad)

        def test_mkdir_and_single_shot_upload_idempotent(self) -> None:
            src = self.tmp_dir / "payload.json"
            data = json.dumps({"ok": True, "value": 42}).encode("utf-8")
            src.write_bytes(data)

            res1 = upload_file(
                self.base_url, self.token, src, "work/sub dir/payload.json"
            )
            self.assertEqual(res1["chunks"], 1)
            self.assertEqual(res1["created_dirs"], ["work", "work/sub dir"])
            self.assertEqual(self.state.files["work/sub dir/payload.json"], data)
            self.assertEqual(self.state.chunk_log["work/sub dir/payload.json"], [None])

            # Second upload reuses existing directories cleanly.
            res2 = upload_file(
                self.base_url, self.token, src, "work/sub dir/payload.json"
            )
            self.assertEqual(res2["created_dirs"], [])
            self.assertEqual(self.state.files["work/sub dir/payload.json"], data)

        def test_multichunk_upload_and_download_roundtrip(self) -> None:
            # Deterministic pseudo-binary bytes including NUL and high bytes.
            data = bytes((i * 37 + 13) % 256 for i in range(1001))
            src = self.tmp_dir / "blob.bin"
            src.write_bytes(data)

            res_up = upload_file(
                self.base_url,
                self.token,
                src,
                "artifacts/nested/blob.bin",
                chunk_size=300,
            )
            self.assertEqual(res_up["chunks"], 4)
            self.assertEqual(self.state.chunk_log["artifacts/nested/blob.bin"], [1, 2, 3, -1])
            self.assertEqual(self.state.files["artifacts/nested/blob.bin"], data)

            dst = self.tmp_dir / "downloads" / "deep" / "blob_out.bin"
            res_dl = download_file(
                self.base_url, self.token, "artifacts/nested/blob.bin", dst
            )
            self.assertEqual(dst.read_bytes(), data)
            self.assertEqual(res_dl["sha256"], res_up["sha256"])
            self.assertEqual(res_dl["size_bytes"], len(data))

        def test_auth_failure_and_missing_download_cleanup(self) -> None:
            src = self.tmp_dir / "x.bin"
            src.write_bytes(b"hello")
            with self.assertRaises(SyncError):
                upload_file(self.base_url, "wrong-token", src, "x.bin")

            dst = self.tmp_dir / "missing.bin"
            with self.assertRaises(SyncError):
                download_file(self.base_url, self.token, "does/not/exist.bin", dst)
            self.assertFalse(dst.exists())
            leftovers = list(self.tmp_dir.glob("*.part.*"))
            self.assertEqual(leftovers, [])

        def test_pack_bundle_git_and_verify(self) -> None:
            repo = self.tmp_dir / "repo"
            repo.mkdir()
            env = {
                **os.environ,
                "GIT_AUTHOR_NAME": "Test",
                "GIT_AUTHOR_EMAIL": "test@example.com",
                "GIT_COMMITTER_NAME": "Test",
                "GIT_COMMITTER_EMAIL": "test@example.com",
            }
            subprocess.run(["git", "init", str(repo)], check=True, capture_output=True)
            (repo / "hello.txt").write_text("hello opendst\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "hello.txt"], check=True, capture_output=True)
            subprocess.run(
                ["git", "-C", str(repo), "commit", "-m", "init"],
                check=True,
                capture_output=True,
                env=env,
            )

            bundle = self.tmp_dir / "repo.bundle"
            res = pack_bundle(repo, bundle, ref="HEAD")
            self.assertEqual(res["mode"], "git-bundle")
            self.assertTrue(bundle.exists())
            verify = subprocess.run(
                ["git", "-C", str(repo), "bundle", "verify", str(bundle)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(verify.returncode, 0, msg=verify.stderr + verify.stdout)

        def test_pack_bundle_include_dirty_excludes_target_and_cache(self) -> None:
            repo = self.tmp_dir / "dirty_repo"
            (repo / "src").mkdir(parents=True)
            (repo / "target" / "debug").mkdir(parents=True)
            (repo / ".cache" / "zig").mkdir(parents=True)
            (repo / "crates" / "sim" / "target").mkdir(parents=True)
            (repo / "crates" / "sim" / ".cache").mkdir(parents=True)

            (repo / "src" / "main.rs").write_text("fn main() {}\n", encoding="utf-8")
            (repo / "dirty_untracked.txt").write_text("wip\n", encoding="utf-8")
            (repo / "target" / "debug" / "huge.bin").write_bytes(b"0" * 1024)
            (repo / ".cache" / "zig" / "cache.bin").write_bytes(b"1" * 1024)
            (repo / "crates" / "sim" / "target" / "lib.rlib").write_bytes(b"2" * 64)
            (repo / "crates" / "sim" / ".cache" / "tmp").write_bytes(b"3" * 64)

            # Also place output archive inside repo to ensure self-exclusion.
            out_tar = repo / "snapshot.tar.gz"
            res = pack_bundle(repo, out_tar, include_dirty=True)
            self.assertEqual(res["mode"], "tar-gz")

            with tarfile.open(out_tar, mode="r:gz") as tf:
                names = sorted(tf.getnames())

            self.assertIn("src/main.rs", names)
            self.assertIn("dirty_untracked.txt", names)
            self.assertNotIn("snapshot.tar.gz", names)
            for name in names:
                parts = name.split("/")
                self.assertNotIn("target", parts, msg=f"Unexpected target entry: {name}")
                self.assertNotIn(".cache", parts, msg=f"Unexpected .cache entry: {name}")

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ColabSyncSelfTest)
    stream = io.StringIO()
    runner = unittest.TextTestRunner(stream=stream, verbosity=2)
    result = runner.run(suite)
    sys.stdout.write(stream.getvalue())
    return 0 if result.wasSuccessful() else 1


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="colab_a100_sync.py",
        description="Transfer git bundles and artifacts with a Google Colab runtime.",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run offline unittest suite against a local mock HTTP server.",
    )
    sub = parser.add_subparsers(dest="command")

    p_pack = sub.add_parser(
        "pack-bundle",
        help="Create a git bundle of <ref> or a working-tree tar.gz (--include-dirty).",
    )
    p_pack.add_argument("--repo", required=True, type=Path, help="Local repository directory.")
    p_pack.add_argument("--ref", default="HEAD", help="Git ref to bundle (default: HEAD).")
    p_pack.add_argument("--out", required=True, type=Path, help="Output bundle or tar.gz path.")
    p_pack.add_argument(
        "--include-dirty",
        action="store_true",
        help="Pack full working tree as tar.gz excluding target/ and .cache/.",
    )
    p_pack.add_argument(
        "--exclude",
        action="append",
        default=None,
        help="Additional directory name to exclude with --include-dirty (repeatable).",
    )

    p_up = sub.add_parser(
        "upload",
        help="Upload a local file via PUT {url}/api/contents/{remote}.",
    )
    p_up.add_argument("--url", required=True, help="Colab runtime base URL.")
    p_up.add_argument(
        "--token",
        default=None,
        help="X-Colab-Runtime-Proxy-Token value (or set COLAB_RUNTIME_PROXY_TOKEN).",
    )
    p_up.add_argument("--local", required=True, type=Path, help="Local file path.")
    p_up.add_argument(
        "--remote",
        required=True,
        help="Remote path relative to runtime root (without leading slash).",
    )
    p_up.add_argument("--proxy", default=None, help="HTTP(S) proxy URL, e.g. http://127.0.0.1:7897.")
    p_up.add_argument(
        "--chunk-size",
        type=int,
        default=DEFAULT_RAW_CHUNK_BYTES,
        help=f"Raw bytes per chunk (max/default {DEFAULT_RAW_CHUNK_BYTES} -> 12 MB base64).",
    )
    p_up.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT_SEC, help="HTTP timeout in seconds.")
    p_up.add_argument("--no-mkdir", action="store_true", help="Skip automatic remote directory creation.")

    p_dl = sub.add_parser(
        "download",
        help="Download raw bytes via GET {url}/files/{remote}.",
    )
    p_dl.add_argument("--url", required=True, help="Colab runtime base URL.")
    p_dl.add_argument(
        "--token",
        default=None,
        help="X-Colab-Runtime-Proxy-Token value (or set COLAB_RUNTIME_PROXY_TOKEN).",
    )
    p_dl.add_argument("--remote", required=True, help="Remote path relative to runtime root.")
    p_dl.add_argument("--local", required=True, type=Path, help="Destination local file path.")
    p_dl.add_argument("--proxy", default=None, help="HTTP(S) proxy URL, e.g. http://127.0.0.1:7897.")
    p_dl.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT_SEC, help="HTTP timeout in seconds.")

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)

    if args.self_test:
        return _run_self_test()

    if not args.command:
        parser.print_help()
        return 2

    try:
        if args.command == "pack-bundle":
            excludes = tuple(DEFAULT_EXCLUDES) + tuple(args.exclude or ())
            result = pack_bundle(
                args.repo,
                args.out,
                ref=args.ref,
                include_dirty=args.include_dirty,
                excludes=excludes,
            )
        elif args.command == "upload":
            result = upload_file(
                args.url,
                args.token,
                args.local,
                args.remote,
                proxy=args.proxy,
                chunk_size=args.chunk_size,
                timeout=args.timeout,
                mkdir=not args.no_mkdir,
            )
        elif args.command == "download":
            result = download_file(
                args.url,
                args.token,
                args.remote,
                args.local,
                proxy=args.proxy,
                timeout=args.timeout,
            )
        else:
            parser.error(f"Unknown command: {args.command}")
            return 2
    except SyncError as exc:
        print(json.dumps({"ok": False, "error": str(exc)}, ensure_ascii=False), file=sys.stderr)
        return 1

    print(json.dumps({"ok": True, **result}, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
