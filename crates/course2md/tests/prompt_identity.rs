//! Prompts are ledger identity: a task resumed in another interface language
//! must find its receipts instead of paying for the same requests again.

use course2md::dispatch::{ControlSource, TaskControl};
use course2md::i18n::{self, Lang};
use course2md::llm::{self, LlmSettings};
use course2md::timeline::{Section, TranscriptEvent};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

/// The interface language is process-wide state, so tests that set it take turns.
fn language_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Answers every request with one valid proofreading result and records bodies.
fn serve() -> (String, Arc<Mutex<Vec<String>>>) {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let base = c2m_test_http::serve_stream(move |req, stream| {
        seen.lock()
            .unwrap()
            .push(String::from_utf8_lossy(&req.body).into_owned());
        let content = "NO_CHANGES";
        let reply = format!(r#"{{"choices":[{{"message":{{"content":"{content}"}}}}]}}"#);
        let _ = stream.write_all(c2m_test_http::json_response(&reply).as_bytes());
    });
    (format!("{base}/v1"), bodies)
}

fn sections() -> Vec<Section> {
    vec![Section {
        t: 0.,
        end: 1.,
        image: "slide.jpg".into(),
        speech: vec![TranscriptEvent {
            start: 0.,
            end: 1.,
            text: "原文".into(),
            raw: None,
            translation: None,
        }],
    }]
}

fn polish(settings: &LlmSettings, frames: &Path, control: &TaskControl) {
    let report = llm::polish_sections_report(&mut sections(), frames, settings, control).unwrap();
    assert_eq!(report.succeeded, 1, "{:?}", report.note);
}

#[test]
fn requests_do_not_vary_with_the_interface_language() {
    let _language = language_lock();
    let (base_url, bodies) = serve();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("slide.jpg"), b"not decoded").unwrap();
    let languages = [Lang::ZhHans, Lang::En, Lang::ZhHant, Lang::Ja];
    for vision in [false, true] {
        let settings = LlmSettings {
            base_url: base_url.clone(),
            model: "m".into(),
            vision,
            concurrency: 1,
            ..Default::default()
        };

        // Each language sends what the others send, connection test included.
        let requests = |lang: Lang| {
            i18n::set_lang(lang);
            bodies.lock().unwrap().clear();
            polish(&settings, dir.path(), &TaskControl::default());
            llm::test_connection(&settings).unwrap();
            bodies.lock().unwrap().clone()
        };
        let expected = requests(Lang::ZhHans);
        assert_eq!(expected.len(), 2);
        // Compact, as 2.0.1 sent them: no whitespace between tokens.
        for body in &expected {
            let value: serde_json::Value = serde_json::from_str(body).unwrap();
            assert_eq!(body, &serde_json::to_string(&value).unwrap());
        }
        for lang in languages {
            assert_eq!(requests(lang), expected, "{lang:?}");
        }

        // A completed request is found again after the language changes.
        let work = tempfile::tempdir().unwrap();
        let control = TaskControl::open(work.path(), ControlSource::default()).unwrap();
        bodies.lock().unwrap().clear();
        for lang in languages {
            i18n::set_lang(lang);
            polish(&settings, dir.path(), &control);
        }
        assert_eq!(
            bodies.lock().unwrap().len(),
            1,
            "resent after a language change"
        );
    }
}
