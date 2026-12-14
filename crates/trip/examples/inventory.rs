//! Regenerate from the locked graph without importing workstation-specific models.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::process::Command;
fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}
fn main() -> Result<()> {
    let out = Command::new("cargo").args(["metadata", "--locked", "--format-version", "1"]).output()?;
    ensure!(out.status.success(), "cargo metadata failed");
    let mut data: Value = serde_json::from_slice(&out.stdout)?;
    let packages = data["packages"].as_array_mut().context("metadata missing packages")?;
    packages.sort_by_cached_key(|p| (p["name"].as_str().unwrap_or_default().to_lowercase(), p["version"].to_string()));
    println!(
        "# Third-party software and model inventory\n\nRegenerate with `cargo run --locked -q -p trip --example inventory > docs/THIRD_PARTY.md`. This covers Cargo.lock for all targets and the download catalogue. Declared terms are metadata. Inspect the applicable distribution terms before redistribution.\n\n## Rust dependencies\n\n| Package | Version | Declared license | Source |\n|---|---|---|---|"
    );
    for p in packages {
        let field = |k: &str, fallback: &str| cell(p[k].as_str().unwrap_or(fallback));
        println!(
            "| {} | {} | {} | {} |",
            field("name", ""),
            field("version", ""),
            field("license", "Check license file"),
            field("source", "Workspace or vendored source")
        );
    }
    println!("\n{}\n", include_str!("../../../docs/RUNTIME_LICENSES.md").trim());
    println!("## Optional models\n\n| File and source | Model | License | SHA-256 |\n|---|---|---|---|");
    for m in hwdetect::Catalog::parse(include_str!("../../../models/catalog.toml"))?.tiers {
        println!("| [{}]({}) | {} | {} | `{}` |", m.file, m.url, m.model, m.license, m.sha256);
    }
    for m in &trip::voice::VOICES {
        println!(
            "| [{}]({}) | Whisper {} | [MIT](https://github.com/openai/whisper/blob/main/LICENSE) | `{}` |",
            m.file,
            m.url(),
            m.label,
            m.sha256
        );
    }
    Ok(())
}
