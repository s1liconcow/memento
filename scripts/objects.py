"""Conditional local and S3 object I/O for a single private namespace."""
import hashlib
import hmac
import os
import re
import tempfile
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import Request, build_opener, HTTPRedirectHandler
from urllib.error import HTTPError

MAX_OBJECT = 32 * 1024 * 1024


def sha(data):
    return hashlib.sha256(data).hexdigest()


class Conflict(Exception):
    """A conditional write lost its race."""


def check_key(key):
    if not re.fullmatch(r"HEAD|(?:blocks|packs)/[0-9a-f]{64}", key):
        raise ValueError("invalid object key")


def limited(stream):
    data = stream.read(MAX_OBJECT+1)
    if len(data) > MAX_OBJECT:
        raise ValueError("object exceeds limit")
    return data


class Local:
    """The same If-None-Match / If-Match contract, on a POSIX volume."""

    def __init__(self, path):
        self.path = Path(path).resolve()
        self.path.mkdir(parents=True, mode=0o700, exist_ok=True)
        for folder in ('blocks', 'packs'):
            (self.path/folder).mkdir(mode=0o700, exist_ok=True)
        self.identity = str(self.path)

    def get(self, key):
        check_key(key)
        try:
            with (self.path/key).open('rb') as f:
                data = limited(f)
        except FileNotFoundError:
            return None, None
        return data, sha(data)

    def put(self, key, data, etag=None):
        import fcntl
        check_key(key)
        if len(data) > MAX_OBJECT:
            raise ValueError('oversize batch')
        path = self.path/key
        with (self.path/'.lock').open('a+b') as guard:
            fcntl.flock(guard, fcntl.LOCK_EX)
            if self.get(key)[1] != etag:
                raise Conflict(key)
            fd, tmp = tempfile.mkstemp(dir=path.parent)
            try:
                with os.fdopen(fd, "wb") as f:
                    f.write(data)
                    f.flush()
                    os.fsync(f.fileno())
                os.replace(tmp, path)
                dfd = os.open(path.parent, os.O_RDONLY)
                try:
                    os.fsync(dfd)
                finally:
                    os.close(dfd)
            finally:
                Path(tmp).unlink(missing_ok=True)
        return sha(data)


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def signed(method, host, path, body, region, headers, now, access, secret, token=None):
    """SigV4 for a path-style GET or PUT, no query string or path escapes."""
    stamp = now.strftime("%Y%m%dT%H%M%SZ")
    day = stamp[:8]
    scope = day+"/"+region+"/s3/aws4_request"
    h = {'host': host, 'x-amz-content-sha256': sha(body), 'x-amz-date': stamp, **headers}
    if token:
        h['x-amz-security-token'] = token
    names = ';'.join(sorted(h))
    canon = ''.join(k+':'+h[k].strip()+'\n' for k in sorted(h))
    request = '\n'.join((method, path, '', canon, names, h['x-amz-content-sha256']))
    msg = '\n'.join(('AWS4-HMAC-SHA256', stamp, scope, sha(request.encode())))
    key = ('AWS4'+secret).encode()
    for part in scope.split('/'):
        key = hmac.digest(key, part.encode(), 'sha256')
    sig = hmac.new(key, msg.encode(), 'sha256').hexdigest()
    h['authorization'] = f'AWS4-HMAC-SHA256 Credential={access}/{scope}, SignedHeaders={names}, Signature={sig}'
    return h


class S3:
    """Minimal S3 client. Credentials are read from the environment per request."""

    def __init__(self, uri, ns):
        store = urlsplit(uri)
        self.region = os.environ.get('MEMORY_REGION', os.environ.get('AWS_REGION', 'us-east-1'))
        ep = urlsplit(os.environ.get("MEMORY_ENDPOINT_URL", f"https://s3.{self.region}.amazonaws.com"))
        if (ep.scheme != 'https' and not (ep.scheme == 'http' and ep.hostname in ('localhost', '127.0.0.1', '::1'))) or (
                not ep.netloc or ep.username is not None or ep.path not in ('', '/') or ep.fragment or ep.query):
            raise ValueError("use an HTTPS S3 endpoint without a path")
        parts = [store.netloc]+[p for p in store.path.split('/') if p]+[ns]
        if (store.scheme != 's3' or store.fragment or store.query or
                any(not re.fullmatch('[A-Za-z0-9_.-]+', p) or p in {'.', '..'} for p in parts)):
            raise ValueError("use s3://bucket/simple-prefix")
        self.base = ep.scheme+'://'+ep.netloc
        self.host = ep.netloc
        self.prefix = '/'+('/'.join(parts))+'/'
        self.identity = self.base+self.prefix
        self.opener = build_opener(NoRedirect)

    def request(self, key, data=None, etag=None):
        check_key(key)
        method = 'GET' if data is None else 'PUT'
        if data is not None and len(data) > MAX_OBJECT:
            raise ValueError("oversize batch")
        headers = {} if data is None else ({'if-match': etag} if etag else {'if-none-match': '*'})
        path = self.prefix+key
        h = signed(method, self.host, path, data or b'', self.region, headers,
                   datetime.now(timezone.utc), os.environ['AWS_ACCESS_KEY_ID'],
                   os.environ['AWS_SECRET_ACCESS_KEY'], os.environ.get('AWS_SESSION_TOKEN'))
        req = Request(self.base+path, method=method, data=data, headers=h)
        try:
            with self.opener.open(req, timeout=20) as res:
                tag = res.headers.get('ETag')
                if not tag:
                    raise ValueError('S3 response omitted ETag')
                return limited(res), tag
        except HTTPError as err:
            code = err.code
            err.close()
            if code == 404 and method == 'GET':
                return None, None
            if code in (409, 412) and method == 'PUT':
                raise Conflict(key) from None
            raise OSError(f'S3 {method} failed ({code})') from None

    def get(self, key):
        return self.request(key)

    def put(self, key, data, etag=None):
        return self.request(key, data, etag)[1]


def make_store(root, scope, destination):
    ns = "am1-"+sha(scope.encode())
    target = destination or os.environ.get('MEMORY_OBJECTS') or str(root/'objects')
    if str(target).startswith('s3://'):
        return S3(str(target), ns)
    if '://' in str(target):
        raise ValueError('unknown object store scheme')
    return Local(Path(target).expanduser()/ns)
