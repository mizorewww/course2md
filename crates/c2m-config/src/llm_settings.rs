//! The AI service as configured: which one, its credentials, what it is asked to do.

use serde::{Deserialize, Serialize};

/// LLM 服务方言/登录方式。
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
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum LlmProvider {
    /// OpenAI 兼容 /chat/completions 端点
    // Shown as 2.0.1 showed it; files keep serde's `open-ai-compatible`.
    #[default]
    #[strum(serialize = "openai-compatible")]
    OpenAiCompatible,
    /// 本地 Ollama 服务（OpenAI 兼容方言，无需密钥）
    Ollama,
    /// OpenAI Codex 订阅登录（ChatGPT 后端 Responses API）
    Codex,
}

impl LlmProvider {
    pub fn as_str(&self) -> &'static str {
        self.into()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LlmSettings {
    pub enabled: bool,
    /// 服务方言/登录方式（默认 OpenAI 兼容）
    pub provider: LlmProvider,
    /// OpenAI 兼容 base URL，如 https://api.deepseek.com/v1
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// 自定义校对指令（输出格式约束由系统自动追加，prompt 无法覆盖）
    pub prompt: Option<String>,
    /// 关闭「可开启 LLM」的结束提示
    pub disable_hint: bool,
    /// 视觉校对：每个请求附对应幻灯片截图，辅助纠正技术词汇（模型须支持图片输入）
    pub vision: bool,
    /// 独立生成视频摘要并写入笔记（不依赖校对 enabled）
    pub summarize: bool,
    /// Bilingual notes: the target language code (see [`crate::language::TARGETS`]).
    /// Skipped when the transcript is already in that language.
    pub translate: Option<String>,
    /// 校对并发数（chunk 间相互独立；自建网关/代理可调高）
    pub concurrency: usize,
    /// Send a failed AI request again on its own (with backoff), including one
    /// whose answer was lost and may already be charged. Off, such a request
    /// waits for the person's decision. Written only when changed, so files and
    /// saved task plans read by earlier versions stay as they were.
    #[serde(skip_serializing_if = "is_default_auto_retry")]
    pub auto_retry: bool,
    /// Sends per AI request, the first included, when `auto_retry` is on.
    #[serde(skip_serializing_if = "is_default_retry_attempts")]
    pub retry_attempts: u32,
    /// Services that take over, in order, when the one before cannot go on: it limits
    /// requests, refuses the key, or does not answer after its retries. They are no
    /// part of what a task is (its identity leaves them out).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub backups: Vec<BackupService>,
}

/// A service that takes over from the chosen one. It is asked for the same work.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BackupService {
    pub provider: LlmProvider,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// It reads images: proofreading with screenshots sends them to it as well.
    /// Otherwise it gets the text alone.
    pub vision: bool,
}

impl std::fmt::Debug for BackupService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackupService")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("api_key", &crate::config::Redacted(&self.api_key))
            .field("model", &self.model)
            .field("vision", &self.vision)
            .finish()
    }
}

/// AI requests are retried automatically unless the person turns it off.
pub const DEFAULT_AUTO_RETRY: bool = true;
/// One request and up to three retries.
pub const DEFAULT_RETRY_ATTEMPTS: u32 = 4;

fn is_default_auto_retry(value: &bool) -> bool {
    *value == DEFAULT_AUTO_RETRY
}

fn is_default_retry_attempts(value: &u32) -> bool {
    *value == DEFAULT_RETRY_ATTEMPTS
}

/// Credentials never reach logs or error text: the key shows only as set or not.
impl std::fmt::Debug for LlmSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmSettings")
            .field("enabled", &self.enabled)
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("api_key", &crate::config::Redacted(&self.api_key))
            .field("model", &self.model)
            .field("prompt", &self.prompt)
            .field("disable_hint", &self.disable_hint)
            .field("vision", &self.vision)
            .field("summarize", &self.summarize)
            .field("translate", &self.translate)
            .field("concurrency", &self.concurrency)
            .field("auto_retry", &self.auto_retry)
            .field("retry_attempts", &self.retry_attempts)
            .field("backups", &self.backups)
            .finish()
    }
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: LlmProvider::default(),
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            prompt: None,
            disable_hint: false,
            vision: false,
            summarize: false,
            translate: None,
            concurrency: DEFAULT_CONCURRENCY,
            auto_retry: DEFAULT_AUTO_RETRY,
            retry_attempts: DEFAULT_RETRY_ATTEMPTS,
            backups: Vec::new(),
        }
    }
}

impl LlmSettings {
    /// Whether any requested step sends text to the AI service.
    pub fn uses_service(&self) -> bool {
        self.enabled || self.summarize || self.translation_target().is_some()
    }

    /// The settings each service is asked with: the chosen one, then its backups.
    pub fn services(&self) -> Vec<Self> {
        let chosen = Self {
            backups: Vec::new(),
            ..self.clone()
        };
        let backups = self.backups.iter().map(|backup| Self {
            provider: backup.provider,
            base_url: backup.base_url.clone(),
            api_key: backup.api_key.clone(),
            model: backup.model.clone(),
            vision: self.vision && backup.vision,
            ..chosen.clone()
        });
        std::iter::once(chosen.clone()).chain(backups).collect()
    }

    /// The configured bilingual target, normalized when it matches a built-in target.
    pub fn translation_target(&self) -> Option<&str> {
        let raw = self.translate.as_deref()?.trim();
        (!raw.is_empty()).then(|| crate::language::target(raw).unwrap_or(raw))
    }
}

/// LLM 校对默认并发数（chunk 间相互独立；可经 [llm] concurrency 调整）。
const DEFAULT_CONCURRENCY: usize = 8;

#[cfg(test)]
mod tests {
    use super::{BackupService, LlmProvider, LlmSettings};

    #[test]
    fn providers_show_their_names_and_keep_their_file_form() {
        assert_eq!(
            LlmProvider::OpenAiCompatible.to_string(),
            "openai-compatible"
        );
        assert_eq!(LlmProvider::Ollama.as_str(), "ollama");
        assert_eq!(
            serde_json::to_string(&LlmProvider::OpenAiCompatible).unwrap(),
            r#""open-ai-compatible""#
        );
    }

    #[test]
    fn backups_take_the_work_but_not_the_chosen_services_address() {
        let settings = LlmSettings {
            enabled: true,
            vision: true,
            base_url: "https://a.example/v1".into(),
            api_key: "key-a".into(),
            model: "a".into(),
            translate: Some("en".into()),
            backups: vec![
                BackupService {
                    base_url: "https://b.example/v1".into(),
                    api_key: "key-b".into(),
                    model: "b".into(),
                    ..Default::default()
                },
                BackupService {
                    provider: LlmProvider::Codex,
                    model: "c".into(),
                    vision: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let [a, b, c] = settings.services().try_into().unwrap();
        assert_eq!((a.model.as_str(), a.vision), ("a", true));
        assert_eq!((b.model.as_str(), b.vision), ("b", false));
        assert_eq!(
            (b.api_key.as_str(), b.translate),
            ("key-b", Some("en".into()))
        );
        assert_eq!((c.provider, c.vision), (LlmProvider::Codex, true));
        assert!(c.base_url.is_empty() && c.api_key.is_empty());
        let shown = format!("{settings:?}");
        assert!(
            !shown.contains("key-a") && !shown.contains("key-b"),
            "{shown}"
        );
        // Files without backups stay as earlier versions wrote them.
        let plain = serde_json::to_string(&LlmSettings::default()).unwrap();
        assert!(!plain.contains("backups"));
    }
}
