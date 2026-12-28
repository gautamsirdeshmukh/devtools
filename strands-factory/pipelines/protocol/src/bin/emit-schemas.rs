//! Writes every protocol JSON Schema into the directory given as the only argument.

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir: PathBuf = std::env::args_os()
        .nth(1)
        .ok_or("usage: emit-schemas <dir>")?
        .into();
    std::fs::create_dir_all(&dir)?;
    for (name, schema) in pipelines_protocol::schemas() {
        std::fs::write(
            dir.join(name),
            serde_json::to_string_pretty(&schema)? + "\n",
        )?;
    }
    Ok(())
}
