//! Serve the production encoder to the other systems in eval/compare.py.
//! Each line contains a JSON batch of strings. Output signed int8 coordinates.
#[allow(dead_code)]
#[path = "../src/model.rs"]
mod model;
#[allow(dead_code)]
#[path = "../src/store.rs"]
mod store;

use anyhow::{Context, Result};
use std::{env, io, path::Path};

fn main() -> Result<()> {
    let dir = env::args_os().nth(1).context("expected model directory")?;
    let encoder = model::Model::load(Path::new(&dir))?;
    for line in io::stdin().lines() {
        let input: Vec<String> = serde_json::from_str(&line?)?;
        let output = input
            .iter()
            .map(|s| {
                Ok(encoder
                    .embed(s)?
                    .into_iter()
                    .map(|n| n as i8)
                    .collect::<Vec<_>>())
            })
            .collect::<Result<Vec<_>>>()?;
        println!("{}", serde_json::to_string(&output)?);
    }
    Ok(())
}
