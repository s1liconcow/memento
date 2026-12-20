//! Register user-level stdio servers. Never read configuration from a checkout.
use crate::{
    store,
    workspace::{home, user_home},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
};
use toml_edit::{Array, DocumentMut, Table, value};

fn candidates() -> Result<Vec<(&'static str, PathBuf)>> {
    let base = user_home()?;
    let folder = |name: &str, fallback: &str| {
        env::var_os(name)
            .map(PathBuf::from)
            .unwrap_or_else(|| base.join(fallback))
    };
    let claude = folder("CLAUDE_CONFIG_DIR", ".claude");
    let servers = [
        ("codex", folder("CODEX_HOME", ".codex"), "config.toml"),
        ("claude", claude, ".claude.json"),
        ("cursor", base.join(".cursor"), "mcp.json"),
        ("gemini", base.join(".gemini"), "settings.json"),
        (
            "copilot",
            folder("COPILOT_HOME", ".copilot"),
            "mcp-config.json",
        ),
    ];
    let paths = env::var_os("PATH").unwrap_or_default();
    let mut result = Vec::new();
    for (name, dir, filename) in servers {
        let file = if name == "claude" && env::var_os("CLAUDE_CONFIG_DIR").is_none() {
            base.join(filename)
        } else {
            dir.join(filename)
        };
        let installed = env::split_paths(&paths).any(|p| {
            p.join(name).is_file() || (name == "cursor" && p.join("cursor-agent").is_file())
        });
        if dir.is_dir() || file.is_file() || installed {
            result.push((name, file))
        }
    }
    Ok(result)
}

fn register(
    name: &str,
    path: &Path,
    exe: &str,
    args: &[String],
    install: bool,
) -> Result<&'static str> {
    ensure!(
        path.is_absolute() && !path.is_symlink(),
        "unsafe harness configuration path"
    );
    let old = if path.try_exists()? {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let new = if name == "codex" {
        let mut doc = old.parse::<DocumentMut>().context("malformed Codex TOML")?;
        let tbl = doc
            .entry("mcp_servers")
            .or_insert(toml_edit::Item::Table(Table::new()))
            .as_table_like_mut()
            .context("invalid mcp_servers")?;
        if let Some(existing) = tbl.get("memento") {
            let prior = existing
                .get("command")
                .and_then(|v| v.as_str())
                .context("memento server name taken")?;
            if prior == exe
                && existing
                    .get("args")
                    .and_then(|v| v.as_array())
                    .is_some_and(|v| {
                        v.iter()
                            .filter_map(|s| s.as_str())
                            .eq(args.iter().map(String::as_str))
                    })
            {
                return Ok("ready");
            }
            ensure!(
                Path::new(prior).file_stem().is_some_and(|s| s == "memento"),
                "existing memento server belongs to another program"
            );
        }
        let mut entry = Table::new();
        entry["command"] = value(exe);
        let mut argv = Array::new();
        for a in args {
            argv.push(a.as_str());
        }
        entry["args"] = value(argv);
        tbl.insert("memento", toml_edit::Item::Table(entry));
        doc.to_string()
    } else {
        let mut v: Value = if old.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&old).context("invalid JSON configuration")?
        };
        let servers = v
            .as_object_mut()
            .context("expected object")?
            .entry("mcpServers")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("invalid mcpServers")?;
        let mut entry = json!({"command":exe,"args":args});
        if name == "claude" {
            entry["type"] = json!("stdio")
        }
        if name == "copilot" {
            entry["type"] = json!("local");
            entry["tools"] = json!(["*"])
        }
        if let Some(prior) = servers.get("memento") {
            if prior["command"] == exe && prior["args"] == entry["args"] {
                return Ok("ready");
            }
            ensure!(
                prior["command"]
                    .as_str()
                    .is_some_and(|v| Path::new(v).file_stem().is_some_and(|s| s == "memento")),
                "existing memento server belongs to another program"
            );
        }
        servers.insert("memento".into(), entry);
        serde_json::to_string_pretty(&v)? + "\n"
    };
    if !install {
        return Ok("needs setup");
    }
    store::private(path.parent().context("invalid harness config")?)?;
    if !old.is_empty() {
        let backups = home()?.join("backups");
        store::private(&backups)?;
        store::install(
            &backups.join(format!("{}-{}", name, store::sha(&old))),
            old.as_bytes(),
        )?;
    }
    ensure!(
        (!path.try_exists()? && old.is_empty())
            || (path.exists() && fs::read_to_string(path)? == old),
        "config changed concurrently"
    );
    store::install(path, new.as_bytes())?;
    Ok("installed")
}

pub fn configure(install: bool, config: Option<&Path>, write: bool) -> Result<Value> {
    let exe = env::current_exe()?
        .canonicalize()?
        .to_string_lossy()
        .into_owned();
    let mut args = vec![];
    if let Some(cfg) = config {
        args.extend([
            "--config".to_owned(),
            cfg.canonicalize()?.to_string_lossy().into_owned(),
        ]);
        if write {
            args.push("--enable-write".to_owned());
        }
    } else if env::var_os("MEMENTO_HOME").is_some() || crate::workspace::HOME.get().is_some() {
        args.extend(["--home".to_owned(), home()?.to_string_lossy().into_owned()]);
    }
    args.push("mcp".to_owned());
    let mut report = json!({});
    for (name, path) in candidates()? {
        report[name] = match register(name, &path, &exe, &args, install) {
            Ok(state) => json!(state),
            Err(e) => json!(format!("error, left unchanged: {e}")),
        }
    }
    Ok(report)
}
