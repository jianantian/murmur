use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Ios,
    Macos,
    Android,
    Synthetic,
}

impl Platform {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Macos => "macos",
            Self::Android => "android",
            Self::Synthetic => "synthetic",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ios" => Ok(Self::Ios),
            "macos" | "mac" => Ok(Self::Macos),
            "android" => Ok(Self::Android),
            "synthetic" | "synth" => Ok(Self::Synthetic),
            other => Err(format!(
                "unsupported platform '{other}' (expected: ios, macos, android, synthetic)"
            )),
        }
    }
}

impl std::fmt::Display for Platform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptFile {
    pub version: u32,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub default_context: Vec<String>,
    pub items: Vec<ScriptItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptItem {
    pub id: String,
    pub scenario: String,
    pub reference: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub instruction: String,
}

/// One dataset utterance entry stored per line in `manifest.jsonl`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SampleEntry {
    pub id: String,
    pub platform: Platform,
    /// Relative to manifest directory (or absolute path).
    pub audio_path: String,
    pub reference: String,
    /// e.g. `quiet`, `whisper`, `mixed_zh_en`, `jargon`, `noise_keyboard`, `noise_bg`, `hold_quick`, `long_thought`
    #[serde(default = "default_scenario")]
    pub scenario: String,
    /// e.g. `iPhone 16 Pro`, `MacBook Pro M3`
    #[serde(default)]
    pub device: String,
    /// e.g. `built-in`, `airpods-pro`, `usb-mic`
    #[serde(default)]
    pub mic: String,
    /// e.g. `cpal`, `voice_processing_io`, `ios_voice_memo`, `aaudio_voice_recognition`, `tts_say`
    #[serde(default)]
    pub capture_backend: String,
    #[serde(default)]
    pub os_version: String,
    #[serde(default)]
    pub speaker: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Optional per-utterance context / hotword hints for ASR experiments.
    #[serde(default)]
    pub context: Vec<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub recorded_at: String,
}

fn default_scenario() -> String {
    "general".to_owned()
}

pub fn load_script(path: &Path) -> Result<ScriptFile, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read script {}: {e}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("failed to parse script {}: {e}", path.display()))
}

pub fn load_manifest(path: &Path) -> Result<Vec<SampleEntry>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read manifest {}: {e}", path.display()))?;
    let mut entries = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let entry: SampleEntry = serde_json::from_str(trimmed)
            .map_err(|e| format!("invalid JSONL at {} line {}: {e}", path.display(), idx + 1))?;
        entries.push(entry);
    }
    Ok(entries)
}

pub fn save_manifest(path: &Path, entries: &[SampleEntry]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let mut out = String::new();
    for entry in entries {
        let line = serde_json::to_string(entry)
            .map_err(|e| format!("failed to serialize sample {}: {e}", entry.id))?;
        out.push_str(&line);
        out.push('\n');
    }
    fs::write(path, out).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

pub fn upsert_manifest_entry(path: &Path, entry: SampleEntry) -> Result<(), String> {
    let mut entries = if path.exists() {
        load_manifest(path)?
    } else {
        Vec::new()
    };
    if let Some(existing) = entries
        .iter_mut()
        .find(|e| e.id == entry.id && e.platform == entry.platform)
    {
        *existing = entry;
    } else {
        entries.push(entry);
    }
    save_manifest(path, &entries)
}

pub fn resolve_audio_path(manifest_path: &Path, audio_path: &str) -> PathBuf {
    let p = Path::new(audio_path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        manifest_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(p)
    }
}

/// Discovers one or more manifests: if `path` is a file, loads it; if `path` is a directory,
/// loads `<path>/manifest.jsonl` if present, plus `<path>/{ios,macos,android,synthetic}/manifest.jsonl`.
pub fn load_dataset(
    path: &Path,
    platform_filter: Option<&Platform>,
) -> Result<Vec<(PathBuf, SampleEntry)>, String> {
    let mut manifests = Vec::new();
    if path.is_file() {
        manifests.push(path.to_path_buf());
    } else if path.is_dir() {
        let direct = path.join("manifest.jsonl");
        if direct.is_file() {
            manifests.push(direct);
        }
        for sub in ["ios", "macos", "android", "synthetic"] {
            let p = path.join(sub).join("manifest.jsonl");
            if p.is_file() {
                manifests.push(p);
            }
        }
        if manifests.is_empty() {
            return Err(format!("no manifest.jsonl found under {}", path.display()));
        }
    } else {
        return Err(format!("dataset path does not exist: {}", path.display()));
    }

    let mut out = Vec::new();
    for m in manifests {
        for entry in load_manifest(&m)? {
            if let Some(filter) = platform_filter
                && &entry.platform != filter
            {
                continue;
            }
            out.push((m.clone(), entry));
        }
    }
    Ok(out)
}
