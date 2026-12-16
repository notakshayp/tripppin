use crate::Hardware;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// The model catalog shipped with the OS (`models/catalog.toml`).
#[derive(Debug, Clone, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    #[serde(rename = "tier")]
    pub tiers: Vec<Tier>,
}

/// One hardware tier and the model it runs. Tiers are listed best first.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Tier {
    pub id: String,
    pub model: String,
    pub license: String,
    #[serde(default)]
    pub min_vram_gib: Option<f64>,
    #[serde(default)]
    pub min_ram_gib: Option<f64>,
    /// File name on disk.
    pub file: String,
    /// Where to download it, pinned to a repository revision.
    pub url: String,
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the whole file.
    pub sha256: String,
    /// Context window to run it with, in tokens.
    pub context: u32,
    /// The local tool template can emit a looping prose preamble before a required call.
    #[serde(default)]
    pub direct_tool_calls: bool,
    /// Offered in Settings as another choice, never picked automatically.
    #[serde(default)]
    pub choice: bool,
    /// One line for Settings: who made it and what it's good at.
    #[serde(default)]
    pub about: String,
}

impl Tier {
    pub fn download_gb(&self) -> f64 {
        self.size_bytes as f64 / 1e9
    }
}

impl Catalog {
    /// The catalog built into this binary.
    pub fn builtin() -> Result<Self> {
        let mut catalog = Self::parse(include_str!("../../../models/catalog.toml"))?;
        for tier in &catalog.tiers {
            let pinned = tier
                .url
                .strip_prefix("https://huggingface.co/")
                .and_then(|url| url.split_once("/resolve/"))
                .and_then(|(_, artifact)| artifact.split_once('/'))
                .is_some_and(|(revision, file)| {
                    revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()) && file == tier.file
                });
            if !pinned || tier.license.trim().is_empty() || tier.size_bytes == 0 {
                bail!("missing source pin, size or license for {}", tier.id);
            }
        }
        // Models the person imported from a file (see `custom.toml` in the models folder).
        let dir = std::env::var_os("TRIPPPIN_MODELS")
            .map_or_else(|| "/var/lib/tripppin/models".into(), std::path::PathBuf::from);
        if let Some(extra) = std::fs::read_to_string(dir.join("custom.toml")).ok().and_then(|t| Self::parse(&t).ok()) {
            for t in extra.tiers {
                if t.id.starts_with("custom-")
                    && t.url == format!("https://local.invalid/{}", t.file)
                    && !catalog.tiers.iter().any(|c| c.id == t.id || c.file == t.file)
                {
                    catalog.tiers.push(Tier { choice: true, ..t });
                }
            }
        }
        Ok(catalog)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let catalog: Self = toml::from_str(text).context("parsing model catalog")?;
        if catalog.schema != 1 {
            bail!("unsupported catalog schema {}", catalog.schema);
        }
        for t in &catalog.tiers {
            if t.sha256.len() != 64 || !t.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
                bail!("tier {}: sha256 must be 64 lowercase hex characters", t.id);
            }
            if !t.url.starts_with("https://") || !t.url.ends_with(&t.file) {
                bail!("tier {}: url must be https and end with the file name", t.id);
            }
            if t.file.is_empty()
                || !t.file.ends_with(".gguf")
                || t.file.contains('/')
                || t.file.contains(char::is_control)
            {
                bail!("tier {}: file must be a plain file name", t.id);
            }
        }
        Ok(catalog)
    }

    /// The first tier this machine qualifies for, or `None` when it should use
    /// a cloud key or its own server instead.
    pub fn recommend(&self, hw: &Hardware) -> Option<&Tier> {
        self.tiers.iter().filter(|t| !t.choice).find(|t| {
            t.min_vram_gib.is_none_or(|need| hw.max_vram_gib() >= need)
                && t.min_ram_gib.is_none_or(|need| hw.memory_gib() >= need)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cpu, Gpu, Vendor};

    const GIB: u64 = 1024 * 1024 * 1024;

    fn machine(ram_gib: f64, vram_gib: Option<u64>) -> Hardware {
        Hardware {
            memory_bytes: (ram_gib * GIB as f64) as u64,
            cpu: Cpu { model: "test".into(), threads: 8, flags: vec![] },
            gpus: vram_gib
                .map(|v| vec![Gpu { vendor: Vendor::Nvidia, name: None, vram_bytes: Some(v * GIB) }])
                .unwrap_or_default(),
        }
    }

    fn pick(ram_gib: f64, vram_gib: Option<u64>) -> Option<String> {
        Catalog::builtin().unwrap().recommend(&machine(ram_gib, vram_gib)).map(|t| t.id.clone())
    }

    #[test]
    fn builtin_catalog_parses() {
        let c = Catalog::builtin().unwrap();
        assert!(!c.tiers.is_empty());
        assert!(c.tiers.iter().all(|t| t.license == "Apache-2.0"));
    }

    #[test]
    fn tiers_follow_the_plan() {
        // A "16 GB" laptop reports about 15.3 GiB.
        assert_eq!(pick(15.3, None).as_deref(), Some("cpu-16"));
        assert_eq!(pick(31.0, None).as_deref(), Some("cpu-32"));
        assert_eq!(pick(15.3, Some(8)).as_deref(), Some("gpu-8"));
        assert_eq!(pick(62.0, Some(24)).as_deref(), Some("gpu-24"));
    }

    #[test]
    fn small_machines_get_a_small_model_or_cloud() {
        assert_eq!(pick(3.8, None), None);
        assert_eq!(pick(7.6, None).as_deref(), Some("cpu-8"));
        assert_eq!(pick(15.3, None).as_deref(), Some("cpu-16"));
    }

    #[test]
    fn every_tier_is_pinned_and_checksummed() {
        for t in Catalog::builtin().unwrap().tiers {
            assert!(
                t.url.contains("/resolve/") && !t.url.contains("/resolve/main/"),
                "{} is not pinned to a revision",
                t.id
            );
            assert!(t.size_bytes > 1_000_000_000);
        }
    }

    #[test]
    fn rejects_bad_checksums() {
        let bad = include_str!("../../../models/catalog.toml").replacen("sha256 = \"8", "sha256 = \"X", 1);
        assert!(Catalog::parse(&bad).is_err());
    }

    #[test]
    fn rejects_unknown_schema() {
        assert!(Catalog::parse("schema = 2\ntier = []\n").is_err());
    }
}
