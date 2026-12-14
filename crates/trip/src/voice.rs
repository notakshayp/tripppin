//! Speech models for dictation: the few whisper.cpp models worth offering, which one suits this
//! computer, and downloading them next to the chat models (resumable, checked) into
//! `<models>/whisper/`. The file named in `whisper/chosen` is the one dictation uses.

use crate::models::{self, Progress};
use crate::{dictate, model};
use anyhow::{Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// The whisper.cpp model repository, pinned to one commit so files never change underneath us.
const COMMIT: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

pub struct Voice {
    pub id: &'static str,
    pub label: &'static str,
    pub file: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
    pub languages: &'static str,
    pub note: &'static str,
}

impl Voice {
    pub fn url(&self) -> String {
        format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/{COMMIT}/{}", self.file)
    }
}

pub const VOICES: [Voice; 4] = [
    Voice {
        id: "tiny",
        label: "tiny",
        file: "ggml-tiny.bin",
        size_bytes: 77_691_713,
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
        languages: "99 languages",
        note: "fastest, makes more mistakes",
    },
    Voice {
        id: "base.en",
        label: "base (english)",
        file: "ggml-base.en.bin",
        size_bytes: 147_964_211,
        sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
        languages: "English",
        note: "quick, good enough for most",
    },
    Voice {
        id: "small",
        label: "small",
        file: "ggml-small.bin",
        size_bytes: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        languages: "99 languages",
        note: "clearly more accurate",
    },
    Voice {
        id: "large-v3-turbo",
        label: "large v3 turbo",
        file: "ggml-large-v3-turbo-q5_0.bin",
        size_bytes: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        languages: "99 languages",
        note: "best accuracy, wants a strong cpu",
    },
];

/// The model to suggest for this much memory: base.en under 8 GB, small to 16 GB, else turbo.
pub fn recommend(mem_gib: f64) -> &'static Voice {
    // The reading is a little under the number on the box, so 8 and 16 count as 7.5 and 15.5.
    let id = if mem_gib < 7.5 {
        "base.en"
    } else if mem_gib < 15.5 {
        "small"
    } else {
        "large-v3-turbo"
    };
    VOICES.iter().find(|v| v.id == id).unwrap_or(&VOICES[1])
}

/// The suggestion for this machine (base.en off Linux or when the hardware can't be read).
pub fn recommended() -> &'static Voice {
    hwdetect::detect().map_or_else(|_| recommend(0.0), |hw| recommend(hw.memory_gib()))
}

pub fn verify(path: &Path) -> Result<()> {
    let v = VOICES
        .iter()
        .find(|v| path.file_name() == Some(std::ffi::OsStr::new(v.file)))
        .ok_or_else(|| anyhow::anyhow!("Unknown speech model. Select a verified model in Settings."))?;
    models::verify_file(path, v.size_bytes, v.sha256)
}

pub fn dir() -> PathBuf {
    model::models_dir().join("whisper")
}

/// One catalogue entry and what is on disk for it.
#[derive(Clone)]
pub struct Row {
    pub voice: &'static Voice,
    pub installed: bool,
    /// Bytes of an unfinished download.
    pub partial: Option<u64>,
    /// The model dictation uses.
    pub chosen: bool,
    pub recommended: bool,
}

fn have(dir: &Path, v: &Voice) -> bool {
    fs::metadata(dir.join(v.file)).is_ok_and(|m| m.len() == v.size_bytes)
}

fn part_path(dir: &Path, v: &Voice) -> PathBuf {
    dir.join(format!("{}.part", v.file))
}

/// The catalogue with each model's state in `dir`. The chosen one is the file named in `chosen`
/// if it is installed, else the first installed one (as `dictate::pick_in` would take).
pub fn list_in(dir: &Path, recommended: &str) -> Vec<Row> {
    let name = fs::read_to_string(dir.join("chosen")).unwrap_or_default();
    let named = VOICES.iter().find(|v| v.file == name.trim() && have(dir, v));
    let pick = named.or_else(|| VOICES.iter().find(|v| have(dir, v))).map(|v| v.file);
    VOICES
        .iter()
        .map(|v| Row {
            voice: v,
            installed: have(dir, v),
            partial: fs::metadata(part_path(dir, v)).ok().map(|m| m.len()).filter(|n| *n > 0),
            chosen: pick == Some(v.file),
            recommended: v.id == recommended,
        })
        .collect()
}

pub fn list() -> Vec<Row> {
    list_in(&dir(), recommended().id)
}

/// Downloads a speech model (resuming), checks it, and makes it the one in use.
pub fn download(v: &Voice, cancel: &AtomicBool, on_progress: &mut dyn FnMut(Progress)) -> Result<()> {
    let dir = dir();
    fs::create_dir_all(&dir).map_err(|e| models::not_allowed(e, &dir))?;
    if !have(&dir, v) {
        let part = part_path(&dir, v);
        let got = fs::metadata(&part).map_or(0, |m| m.len());
        models::fetch(&v.url(), &part, got, v.size_bytes, cancel, on_progress)?;
        on_progress(Progress::Checking);
        if models::sha256_file(&part, cancel)? != v.sha256 {
            fs::remove_file(&part).ok();
            bail!("The download was damaged (its checksum didn't match), so it was deleted. Try again.");
        }
        fs::rename(&part, dir.join(v.file)).map_err(|e| models::not_allowed(e, &dir))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.join(v.file), fs::Permissions::from_mode(0o664)).ok();
        }
    }
    choose(v)
}

/// Makes `v` the speech model dictation uses.
pub fn choose(v: &Voice) -> Result<()> {
    let dir = dir();
    if !have(&dir, v) {
        bail!("{} isn't downloaded yet.", v.label);
    }
    verify(&dir.join(v.file))?;
    fs::write(dir.join("chosen"), v.file).map_err(|e| models::not_allowed(e, &dir))
}

/// Deletes a speech model and any unfinished download of it.
pub fn delete(v: &Voice) -> Result<()> {
    let dir = dir();
    for f in [dir.join(v.file), part_path(&dir, v)] {
        match fs::remove_file(&f) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(models::not_allowed(e, &dir)),
        }
    }
    Ok(())
}

/// Whether dictation has a speech model to use.
pub fn has_model() -> bool {
    dictate::model_path().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommends_by_memory() {
        assert_eq!(recommend(0.0).id, "base.en");
        assert_eq!(recommend(4.0).id, "base.en");
        assert_eq!(recommend(7.6).id, "small");
        assert_eq!(recommend(11.0).id, "small");
        assert_eq!(recommend(15.6).id, "large-v3-turbo");
        assert_eq!(recommend(64.0).id, "large-v3-turbo");
    }

    #[test]
    fn urls_are_pinned() {
        for v in &VOICES {
            assert!(v.url().contains(COMMIT) && v.url().ends_with(v.file));
        }
    }

    #[test]
    fn lists_state_from_the_folder() {
        let dir = std::env::temp_dir().join(format!("trip-voice-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let rows = list_in(&dir, "small");
        assert!(rows.iter().all(|r| !r.installed && !r.chosen && r.partial.is_none()));
        assert!(rows.iter().find(|r| r.voice.id == "small").unwrap().recommended);
        // A file of the wrong size doesn't count as installed; a .part shows as resumable.
        fs::write(dir.join("ggml-tiny.bin"), b"short").unwrap();
        fs::write(dir.join("ggml-small.bin.part"), vec![0u8; 10]).unwrap();
        let rows = list_in(&dir, "small");
        assert!(!rows[0].installed);
        assert_eq!(rows.iter().find(|r| r.voice.id == "small").unwrap().partial, Some(10));
        fs::remove_dir_all(&dir).unwrap();
    }
}
