//! 配置文件（~/.config/course2md/config.toml）。
//! 优先级：命令行参数 > 配置文件 > 内置默认值。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// `[defaults]`：命令行参数的默认值。全部可选，未设置的项回落内置默认。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Defaults {
    pub out: Option<PathBuf>,
    pub similarity: Option<f64>,
    pub sample_interval: Option<f64>,
    pub cooldown: Option<f64>,
    pub slide_mode: Option<crate::config::SlideMode>,
    pub stable_secs: Option<f64>,
    pub max_height: Option<u32>,
    pub roi: Option<String>,
    pub threads: Option<i32>,
    pub provider: Option<crate::config::AsrProvider>,
    /// coreml 后端的模型：qwen3-1.7b（默认）| qwen3-0.6b | whisper（首次使用可交互选择）
    pub asr_model: Option<String>,
    /// 转写来源：auto（字幕优先）| subtitle | asr
    pub transcript_source: Option<crate::config::TranscriptSource>,
    pub max_speech: Option<f32>,
    pub formats: Option<Vec<crate::config::OutputFormat>>,
    pub model_dir: Option<PathBuf>,
    pub keep_video: Option<bool>,
    pub no_download: Option<bool>,
    pub resume: Option<bool>,
    /// GPU 卸载层数（llama-server -ngl，0–999；仅 gpu 后端生效）
    pub gpu_layers: Option<u32>,
    /// 是否把多模态 projector（mmproj）卸载到 GPU
    pub mmproj_offload: Option<bool>,
}

/// 云端 STT 的请求模式。
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    strum::Display,
    strum::IntoStaticStr,
    strum::VariantArray,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum AsrApiMode {
    /// POST {base_url}/audio/transcriptions（OpenAI 兼容转录端点，如 OpenRouter 的 qwen3-asr）
    #[default]
    Transcriptions,
    /// POST {base_url}/chat/completions（支持音频输入的多模态 LLM，
    /// 如 gpt-4o-audio-preview、Gemini、Qwen2-Audio 等 OpenAI 兼容端点）
    Chat,
    /// POST {base_url}/chat/completions in Qwen ASR's own shape (qwen3-asr-flash on
    /// DashScope / Model Studio): the user message carries only the audio as a data URI,
    /// an optional system message is recognition context, never an instruction.
    #[serde(rename = "qwen-chat")]
    #[strum(serialize = "qwen-chat")]
    QwenChat,
}

/// 云端 STT（provider = "api"，OpenAI 兼容端点，如 OpenRouter）。
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AsrApi {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub mode: AsrApiMode,
}

/// Credentials never reach logs or error text: the key shows only as set or not.
impl std::fmt::Debug for AsrApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsrApi")
            .field("base_url", &self.base_url)
            .field("api_key", &crate::config::Redacted(&self.api_key))
            .field("model", &self.model)
            .field("mode", &self.mode)
            .finish()
    }
}

impl Default for AsrApi {
    fn default() -> Self {
        Self {
            base_url: "https://openrouter.ai/api/v1".into(),
            api_key: String::new(),
            model: "qwen/qwen3-asr-flash-2026-02-10".into(),
            mode: AsrApiMode::Transcriptions,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DesktopSettings {
    pub library_cards: bool,
    pub library_group_folders: bool,
    pub setup_completed: bool,
    pub system_titlebar: bool,
    pub reduce_motion: bool,
    /// The home page lists recent notes below the input.
    pub home_recent_notes: bool,
}

/// New libraries open as a card grid; a saved choice is kept as written.
impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            library_cards: true,
            library_group_folders: false,
            setup_completed: false,
            system_titlebar: false,
            reduce_motion: false,
            home_recent_notes: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct ConfigFile {
    pub desktop: DesktopSettings,
    pub defaults: Defaults,
    pub llm: crate::llm_settings::LlmSettings,
    pub asr_api: AsrApi,
}

pub fn config_path() -> PathBuf {
    crate::config::config_dir().join("config.toml")
}

/// 读取配置文件。文件不存在 → 默认值；存在但无法解析 → 硬错误（带位置信息），
/// 避免用户写错一个引号后静默回落默认、甚至开始下载 2.4GB 模型。
pub fn load() -> anyhow::Result<ConfigFile> {
    let p = config_path();
    if !p.is_file() {
        return Ok(ConfigFile::default());
    }
    let s = std::fs::read_to_string(&p).with_context(|| {
        format!(
            "无法读取配置文件 / Cannot read configuration: {}",
            p.display()
        )
    })?;
    let mut cfg: ConfigFile = toml::from_str(&s)
        .with_context(|| {
            format!(
                "配置格式有误，请修正后重试 / Fix the configuration syntax and retry: {}",
                p.display()
            )
        })
        .map_err(crate::invalid::invalid_configuration)?;
    // The file is the user's own text and is not rewritten: the notice
    // repeats (once per run) until its asr_model line is changed.
    if crate::config::migrate_retired_npu_model(cfg.defaults.provider, &mut cfg.defaults.asr_model)
    {
        crate::config::announce_retired_npu_model(Some(&p));
    }
    Ok(cfg)
}

pub fn save(cfg: &ConfigFile) -> Result<PathBuf> {
    write_config(toml::to_string_pretty(cfg)?.as_bytes())
}

/// Writes the configuration atomically, keeping the previous file beside it.
pub fn write_config(bytes: &[u8]) -> Result<PathBuf> {
    let p = config_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // 覆盖前备份旧配置（用户可能有手改内容），失败只告警不阻断
    if p.is_file() {
        let bak = p.with_extension("toml.bak");
        if let Err(e) = std::fs::read(&p)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| crate::fsio::atomic_write(&bak, &bytes))
        {
            tracing::warn!(
                "无法备份旧配置 / Could not back up configuration to {}: {e}",
                bak.display()
            );
        }
    }
    crate::fsio::atomic_write(&p, bytes)?;
    Ok(p)
}

/// Blanks the AI keys, and with `asr` the speech key, in the copy [`write_config`] keeps
/// of the file before the last save, so that a key the person removed is not left there.
/// The rest stays as it was written.
pub fn clear_keys_from_backup(asr: bool) -> Result<()> {
    let bak = config_path().with_extension("toml.bak");
    if !bak.is_file() {
        return Ok(());
    }
    let cleared = std::fs::read_to_string(&bak)
        .map_err(anyhow::Error::from)
        .and_then(|text| {
            let cleared = without_keys(&text, asr)?;
            if cleared != text {
                crate::fsio::atomic_write(&bak, cleared.as_bytes())?;
            }
            Ok(())
        });
    cleared.with_context(|| {
        format!(
            "无法清除配置备份中的密钥，请删除该文件 / Could not clear the keys in the configuration backup; delete this file: {}",
            bak.display()
        )
    })
}

/// `text` with its keys blanked by position: the same words elsewhere are other settings.
fn without_keys(text: &str, asr: bool) -> Result<String> {
    use toml::de::{DeTable, DeValue};
    type Value<'a> = toml::Spanned<DeValue<'a>>;

    /// A comment naming a key shorter than this is more likely about something else.
    const SHORTEST_KEY: usize = 8;

    fn table<'t, 'a>(value: Option<&'t Value<'a>>) -> Option<&'t DeTable<'a>> {
        match value?.get_ref() {
            DeValue::Table(table) => Some(table),
            _ => None,
        }
    }
    fn strings(table: &DeTable<'_>, spans: &mut Vec<std::ops::Range<usize>>) {
        fn visit(value: &Value<'_>, spans: &mut Vec<std::ops::Range<usize>>) {
            match value.get_ref() {
                DeValue::String(_) => spans.push(value.span()),
                DeValue::Array(items) => items.iter().for_each(|item| visit(item, spans)),
                DeValue::Table(table) => strings(table, spans),
                _ => {}
            }
        }
        table.values().for_each(|value| visit(value, spans));
    }

    let root = DeTable::parse(text)?;
    let root = root.get_ref();
    let mut keys = Vec::new();
    if let Some(llm) = table(root.get("llm")) {
        keys.extend(llm.get("api_key"));
        if let Some(DeValue::Array(backups)) = llm.get("backups").map(|value| value.get_ref()) {
            keys.extend(
                backups
                    .iter()
                    .filter_map(|backup| table(Some(backup))?.get("api_key")),
            );
        }
    }
    if asr {
        keys.extend(table(root.get("asr_api")).and_then(|api| api.get("api_key")));
    }
    let blanked: Vec<_> = keys.iter().map(|key| key.span()).collect();
    let secrets: Vec<&str> = keys
        .iter()
        .filter_map(|key| key.get_ref().as_str())
        .filter(|key| key.len() >= SHORTEST_KEY)
        .collect();
    let mut spans = Vec::new();
    strings(root, &mut spans);
    spans.sort_by_key(|span| span.start);

    // Between the strings are only names, numbers and comments.
    let mut out = String::with_capacity(text.len());
    let mut end = 0;
    let between = |part: &str| {
        secrets
            .iter()
            .fold(part.to_owned(), |part, secret| part.replace(secret, ""))
    };
    for span in spans {
        out.push_str(&between(&text[end..span.start]));
        out.push_str(if blanked.contains(&span) {
            "\"\""
        } else {
            &text[span.clone()]
        });
        end = span.end;
    }
    out.push_str(&between(&text[end..]));
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn keys_are_blanked_by_position_however_they_are_written() {
        for key in [
            "'sk-SECRET12'",
            "\"sk-SECRET12\"",
            "\"sk\\u002dSECRET12\"",
            "'''sk-SECRET12'''",
            "\"\"\"\nsk-SECRET12\"\"\"",
            "\"\"\"\\\n   sk-SECRET12\"\"\"",
        ] {
            let file = |key: &str, was: &str| {
                format!(
                    "# mine\n[llm]\napi_key = {key} # was {was}\nbackups = [{{ api_key = {key} }}]\n[asr_api]\napi_key = 'sk-SPEECH12'\n"
                )
            };
            assert_eq!(
                super::without_keys(&file(key, "sk-SECRET12"), false).unwrap(),
                file("\"\"", "")
            );
        }
        // The same words elsewhere are not the key, a kept speech key included.
        let text = |key: &str| {
            format!(
                "[llm]\nprovider = \"ollama\"\napi_key = {key}\n[[llm.backups]]\nprovider = \"ollama\"\napi_key = {key}\n[asr_api]\nmodel = \"ollama\"\napi_key = \"ollama\"\n"
            )
        };
        assert_eq!(
            super::without_keys(&text("\"ollama\""), false).unwrap(),
            text("\"\"")
        );
        let all = super::without_keys(&text("\"ollama\""), true).unwrap();
        let read: super::ConfigFile = toml::from_str(&all).unwrap();
        assert!(read.llm.api_key.is_empty() && read.asr_api.api_key.is_empty());
        assert_eq!(read.asr_api.model, "ollama");
    }

    #[test]
    fn debug_never_contains_the_api_key() {
        let api = super::AsrApi {
            api_key: "secret-key".into(),
            ..Default::default()
        };
        let debug = format!(
            "{:?}",
            super::ConfigFile {
                asr_api: api,
                ..Default::default()
            }
        );
        assert!(!debug.contains("secret-key"), "{debug}");
    }

    /// Settings an older version saved with the home page's per-video options
    /// switch still read; the switch is dropped when they are written again.
    #[test]
    fn a_retired_home_options_switch_still_reads() {
        let file: super::ConfigFile = toml::from_str(
            r#"
[desktop]
home_options = false
home_recent_notes = false
"#,
        )
        .unwrap();
        assert!(!file.desktop.home_recent_notes);
        let written = toml::to_string(&file).unwrap();
        assert!(!written.contains("home_options"), "{written}");
        let json: super::DesktopSettings =
            serde_json::from_str(r#"{"home_options":true,"library_cards":false}"#).unwrap();
        assert!(!json.library_cards);
    }

    /// The README's Qwen ASR configuration reads as written and reaches Qwen's endpoint.
    #[test]
    fn the_documented_qwen_configuration_reads() {
        let file: super::ConfigFile = toml::from_str(
            r#"
[defaults]
provider = "api"

[asr_api]
mode = "qwen-chat"
base_url = "https://maas.qianwenaiapi.com/compatible-mode/v1"
model = "qwen3-asr-flash"
"#,
        )
        .unwrap();
        assert_eq!(file.asr_api.mode, super::AsrApiMode::QwenChat);
        assert_eq!(
            crate::config::asr_endpoint(&file.asr_api).unwrap(),
            "https://maas.qianwenaiapi.com/compatible-mode/v1/chat/completions"
        );
        let refused = super::AsrApi {
            base_url: "https://maas.qianwenaiapi.com/compatible-mode/v1/audio/transcriptions"
                .into(),
            ..file.asr_api
        };
        assert!(crate::config::asr_endpoint(&refused).is_err());
    }
}
