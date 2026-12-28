//! Same conditional-create / compare-and-swap contract on disk and S3.
use anyhow::{Context, Result, bail, ensure};
use object_store::{
    ObjectStore, PutMode, PutOptions, UpdateVersion,
    aws::{AmazonS3Builder, S3ConditionalPut},
    path::Path as Key,
};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tokio::runtime::Runtime;

pub fn sha(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data.as_ref()))
}
pub fn file_sha(file: &Path) -> Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut File::open(file)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
pub fn hash_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
pub fn private(dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(dir)?;
    }
    Ok(())
}
pub fn install(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().context("no parent")?;
    private(dir)?;
    let mut t = tempfile::NamedTempFile::new_in(dir)?;
    t.write_all(data)?;
    t.as_file().sync_all()?;
    t.persist(path)?;
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    Ok(())
}
pub enum Store {
    Local(PathBuf),
    S3 {
        client: Box<dyn ObjectStore>,
        runtime: Runtime,
        prefix: String,
    },
}
pub struct Object {
    pub bytes: Vec<u8>,
    pub tag: String,
}
impl Store {
    pub fn open(uri: &str) -> Result<Self> {
        if let Some(s) = uri.strip_prefix("s3://") {
            let (bucket, prefix) = s
                .trim_end_matches('/')
                .split_once('/')
                .unwrap_or((s.trim_end_matches('/'), ""));
            ensure!(
                label(bucket) && (prefix.is_empty() || prefix.split('/').all(label)),
                "invalid object URI"
            );
            let mut b = AmazonS3Builder::from_env()
                .with_bucket_name(bucket)
                .with_conditional_put(S3ConditionalPut::ETagMatch)
                .with_allow_http(false);
            if let Ok(ep) = env::var("MEMENTO_ENDPOINT_URL")
                .or_else(|_| env::var("AWS_ENDPOINT_URL_S3"))
                .or_else(|_| env::var("AWS_ENDPOINT_URL"))
            {
                let local = ep.strip_prefix("http://").is_some_and(|host| {
                    host.split_once(':').is_some_and(|(ip, p)| {
                        matches!(ip, "127.0.0.1" | "localhost") && p.parse::<u16>().is_ok()
                    })
                });
                ensure!(
                    local || ep.starts_with("https://"),
                    "S3 requires HTTPS or a loopback test port"
                );
                b = b.with_endpoint(ep).with_allow_http(local);
            }
            if let Ok(r) = env::var("MEMENTO_REGION") {
                b = b.with_region(r);
            }
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            return Ok(Self::S3 {
                client: Box::new(b.build()?),
                runtime,
                prefix: if prefix.is_empty() {
                    String::new()
                } else {
                    format!("{prefix}/")
                },
            });
        }
        ensure!(
            !uri.contains("://") && Path::new(uri).is_absolute(),
            "use absolute object paths or s3://bucket/prefix"
        );
        Ok(Self::Local(uri.into()))
    }
    pub fn get(&self, key: &str, limit: usize) -> Result<Option<Object>> {
        ensure!(key.split('/').all(label), "invalid object key");
        match self {
            Self::Local(root) => {
                let f = match File::open(root.join(key)) {
                    Ok(f) => f,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(e.into()),
                };
                let mut bytes = Vec::new();
                f.take(limit as u64 + 1).read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= limit, "object too large");
                Ok(Some(Object {
                    tag: sha(&bytes),
                    bytes,
                }))
            }
            Self::S3 {
                client,
                runtime,
                prefix,
            } => runtime.block_on(async {
                let result = match client.get(&Key::from(format!("{prefix}{key}"))).await {
                    Ok(r) => r,
                    Err(object_store::Error::NotFound { .. }) => return Ok(None),
                    Err(e) => return Err(e.into()),
                };
                let tag = result.meta.e_tag.clone().context("S3 omitted ETag")?;
                ensure!(result.meta.size <= limit as u64, "oversized S3 object");
                let bytes = result.bytes().await?;
                ensure!(bytes.len() <= limit, "oversized S3 response");
                Ok(Some(Object {
                    bytes: bytes.to_vec(),
                    tag,
                }))
            }),
        }
    }
    /// False means another writer changed the object. Other failures propagate.
    pub fn cas(&self, key: &str, data: &[u8], tag: Option<&str>) -> Result<bool> {
        ensure!(key.split('/').all(label), "invalid object key");
        match self {
            Self::Local(root) => {
                private(root)?;
                let lock = File::options()
                    .create(true)
                    .append(true)
                    .open(root.join(".lock"))?;
                lock.lock()?;
                if self
                    .get(key, data.len().max(32 << 20))?
                    .as_ref()
                    .map(|o| o.tag.as_str())
                    != tag
                {
                    return Ok(false);
                }
                install(&root.join(key), data)?;
                Ok(true)
            }
            Self::S3 {
                client,
                runtime,
                prefix,
            } => {
                let mode = match tag {
                    None => PutMode::Create,
                    Some(t) => PutMode::Update(UpdateVersion {
                        e_tag: Some(t.to_string()),
                        version: None,
                    }),
                };
                let opt = PutOptions {
                    mode,
                    ..Default::default()
                };
                match runtime.block_on(client.put_opts(
                    &Key::from(format!("{prefix}{key}")),
                    data.to_vec().into(),
                    opt,
                )) {
                    Ok(_) => Ok(true),
                    Err(
                        object_store::Error::Precondition { .. }
                        | object_store::Error::AlreadyExists { .. },
                    ) => Ok(false),
                    Err(e) => Err(e.into()),
                }
            }
        }
    }
    pub fn immutable(&self, key: &str, data: &[u8]) -> Result<()> {
        if !self.cas(key, data, None)? && self.get(key, data.len())?.is_none_or(|o| o.bytes != data)
        {
            bail!("immutable object conflict")
        }
        Ok(())
    }
}

impl Store {
    /// Read the names of the manifests in the configured access boundary.
    /// No separate mutable organization catalog is needed.
    pub fn projects(&self, org: &str) -> Result<Vec<(String, String)>> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        use futures_util::TryStreamExt;
        ensure!(label(org), "invalid organization");
        let sub = format!("graphs/v1/{org}");
        let mut rows = Vec::new();
        let mut consider = |team: &str, project: &str, file: &str| {
            if label(team)
                && label(project)
                && file == format!("{}.json", URL_SAFE_NO_PAD.encode(project))
            {
                rows.push((team.to_string(), project.to_string()));
            }
        };
        match self {
            Self::Local(root) => {
                let dir = root.join(&sub);
                if !dir.try_exists()? {
                    return Ok(rows);
                }
                for t in fs::read_dir(dir)? {
                    let t = t?;
                    if !t.file_type()?.is_dir() {
                        continue;
                    }
                    for p in fs::read_dir(t.path())? {
                        let p = p?;
                        let feed = p.path().join("repos");
                        if !p.file_type()?.is_dir() || !feed.is_dir() || feed.is_symlink() {
                            continue;
                        }
                        for m in fs::read_dir(feed)? {
                            let m = m?;
                            if m.file_type()?.is_file() {
                                consider(
                                    &t.file_name().to_string_lossy(),
                                    &p.file_name().to_string_lossy(),
                                    &m.file_name().to_string_lossy(),
                                );
                            }
                        }
                    }
                }
            }
            Self::S3 {
                client,
                runtime,
                prefix,
            } => runtime.block_on(async {
                let directory = format!("{prefix}{sub}/");
                let mut stream = client.list(Some(&Key::from(directory.as_str())));
                while let Some(meta) = stream.try_next().await? {
                    if let Some(rest) = meta.location.as_ref().strip_prefix(&directory)
                        && let [t, p, "repos", m] = rest.split('/').collect::<Vec<_>>()[..]
                    {
                        consider(t, p, m)
                    }
                }
                Ok::<_, anyhow::Error>(())
            })?,
        }
        rows.sort();
        rows.dedup();
        Ok(rows)
    }
}

pub struct Listed {
    pub name: String,
    pub bytes: u64,
    /// Unix seconds.
    pub modified: i64,
}
impl Store {
    /// The objects directly inside a folder.
    pub fn list(&self, dir: &str) -> Result<Vec<Listed>> {
        use futures_util::TryStreamExt;
        ensure!(dir.split('/').all(label), "invalid object key");
        let mut rows = vec![];
        match self {
            Self::Local(root) => {
                let dir = root.join(dir);
                if !dir.try_exists()? {
                    return Ok(rows);
                }
                for f in fs::read_dir(dir)? {
                    let f = f?;
                    let meta = f.metadata()?;
                    if meta.is_file() {
                        rows.push(Listed {
                            name: f.file_name().to_string_lossy().into_owned(),
                            bytes: meta.len(),
                            modified: chrono::DateTime::<chrono::Utc>::from(meta.modified()?)
                                .timestamp(),
                        });
                    }
                }
            }
            Self::S3 {
                client,
                runtime,
                prefix,
            } => runtime.block_on(async {
                let dir = format!("{prefix}{dir}/");
                let mut stream = client.list(Some(&Key::from(dir.as_str())));
                while let Some(meta) = stream.try_next().await? {
                    if let Some(name) = meta.location.as_ref().strip_prefix(&dir)
                        && label(name)
                    {
                        rows.push(Listed {
                            name: name.to_owned(),
                            bytes: meta.size,
                            modified: meta.last_modified.timestamp(),
                        });
                    }
                }
                Ok::<_, anyhow::Error>(())
            })?,
        }
        Ok(rows)
    }
    pub fn delete(&self, key: &str) -> Result<()> {
        ensure!(key.split('/').all(label), "invalid object key");
        match self {
            Self::Local(root) => fs::remove_file(root.join(key))?,
            Self::S3 {
                client,
                runtime,
                prefix,
            } => runtime.block_on(client.delete(&Key::from(format!("{prefix}{key}"))))?,
        }
        Ok(())
    }
}
