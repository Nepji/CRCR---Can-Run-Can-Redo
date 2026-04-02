use crate::cli::out::Out;
use crate::cli::tag::edit::{self, none};
use crate::engines::{self, Engine};
use crate::error::Result;
use crate::names::{encode_path, show};
use crate::policy::unit;
use crate::store::known;
use serde_json::json;
use std::path::Path;

pub fn set(folder: &Path, engine: &str, out: &mut Out) -> Result<u8> {
    let (folder, mut session) = edit::existing(folder)?;
    unit::check(&session.root, &session.grants.clone()?)?;
    let text = encode_path(&folder);
    engines::resolve(engine, "crcr engine").map_err(|mut error| {
        if error.code == "engine_choice" {
            error.args.push(("folder", text.clone()));
        }
        error
    })?;
    let entry = session
        .find(&folder)
        .map(|at| &session.root.tags.entries[at]);
    if entry.and_then(|entry| entry.engine_windows.as_deref()) != Some(engine) {
        let at = session.add(&folder)?;
        session.root.tags.entries[at].engine_windows = Some(engine.into());
        session.settle()?;
        known::add(&session.root.path)?;
        session.save()?;
    }
    let args = vec![("folder", text), ("engine", engine.into())];
    session.finish(out, "engine", "engine_done", args)
}

pub fn list(out: &mut Out) -> Result<u8> {
    let name = |engine| match engine {
        Engine::Wine => Some("wine".to_string()),
        Engine::Proton(name) => Some(format!("proton:{name}")),
        Engine::Native => None,
    };
    let engines = engines::installed()?.into_iter();
    let names: Vec<String> = engines.filter_map(|found| name(found.engine)).collect();
    for name in &names {
        out.plain(&show(name.as_bytes()));
    }
    if names.is_empty() {
        out.plain(&none());
    }
    out.result("engine", json!({ "engines": names }));
    Ok(0)
}

#[cfg(test)]
mod tests;
