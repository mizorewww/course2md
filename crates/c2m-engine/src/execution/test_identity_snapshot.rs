//! Snapshots of task identity bindings. A saved task compares its stored
//! identity with a fresh one, and any difference rejects the work directory as
//! "Task inputs changed": these bytes must stay identical across refactors.
//! The fixtures were produced by the code that existing users ran.

use crate::{config, execution, settings::ConfigFile};
use std::path::{Path, PathBuf};

fn file() -> ConfigFile {
    let mut file = ConfigFile::default();
    file.defaults.out = Some("/library".into());
    file.defaults.model_dir = Some("/models".into());
    file.defaults.provider = Some(config::AsrProvider::Api);
    file.llm.api_key = "secret-llm".into();
    file.llm.enabled = true;
    file.asr_api.api_key = "secret-asr".into();
    file.asr_api.model = "asr-model".into();
    file
}

fn request(source: &str, source_id: &str, config: ConfigFile) -> execution::Request {
    execution::Request {
        schema: execution::REQUEST_SCHEMA,
        operation: execution::Operation::Generate,
        run_mode: execution::RunMode::Resume,
        task_id: "task-1".into(),
        course_id: "course-1".into(),
        version_id: Some("version-1".into()),
        source: source.into(),
        source_id: source_id.into(),
        title: "Lecture".into(),
        title_from_probe: false,
        author: "Teacher".into(),
        duration: 61.5,
        subtitle: None,
        subtitle_events: None,
        config,
        allow_unauthenticated_asr: false,
        work_dir: "/library/bilibili/course-1/.work/task-1".into(),
        course_dir: "/library/bilibili/course-1".into(),
        control_path: None,
        service_versions: [("llm".to_string(), "service-v1".to_string())].into(),
    }
}

/// (fixture name, binding) for each entry point that binds a work directory.
fn bindings() -> Vec<(&'static str, serde_json::Value)> {
    let online = request(
        "https://www.bilibili.com/video/BV1xx",
        "bilibili:BV1xx",
        file(),
    );
    let mut local_file = file();
    local_file.defaults.provider = Some(config::AsrProvider::Cpu);
    local_file.defaults.resume = Some(false);
    let local = request("/nonexistent/lecture.mp4", "local:sha256:0123", local_file);
    let desktop = |request: &execution::Request| {
        let cfg = request.resolve().unwrap();
        request.binding(&cfg).unwrap()
    };
    let cli = |opts: crate::options::RunOpts| {
        let cfg = crate::options::resolve(
            "https://www.bilibili.com/video/BV1xx".into(),
            &opts,
            &file(),
        )
        .unwrap();
        crate::pipeline::cli_binding("bilibili:BV1xx", &cfg, "Lecture")
    };
    vec![
        ("desktop-online", desktop(&online)),
        ("desktop-local", desktop(&local)),
        ("cli-default", cli(Default::default())),
        (
            "cli-no-resume",
            cli(crate::options::RunOpts {
                out: Some("/elsewhere".into()),
                no_resume: true,
                asr_api_key: Some("secret-cli".into()),
                ..Default::default()
            }),
        ),
    ]
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/identity")
        .join(format!("{name}.json"))
}

#[test]
fn task_identity_bindings_match_saved_snapshots() {
    for (name, mut binding) in bindings() {
        // The form that identities hash; see `digest::json_digest`.
        binding.sort_all_objects();
        let text = String::from_utf8(serde_json::to_vec_pretty(&binding).unwrap()).unwrap();
        assert!(!text.contains("secret"), "{name} carries a credential");
        if std::env::var_os("COURSE2MD_WRITE_IDENTITY_FIXTURES").is_some() {
            std::fs::write(fixture(name), &text).unwrap();
        }
        assert_eq!(
            text,
            std::fs::read_to_string(fixture(name)).unwrap(),
            "{name}"
        );
    }
}

/// Adding a backup service and running a task again continues it.
#[test]
fn backup_services_do_not_change_a_tasks_identity() {
    let source = ("https://www.bilibili.com/video/BV1xx", "bilibili:BV1xx");
    let plain = request(source.0, source.1, file());
    let mut backed = plain.clone();
    backed.config.llm.backups = vec![c2m_config::llm_settings::BackupService {
        base_url: "https://backup.example/v1".into(),
        api_key: "secret-backup".into(),
        model: "backup".into(),
        ..Default::default()
    }];
    backed
        .service_versions
        .insert(crate::dispatch::backup_name("llm", 1), "service-v9".into());
    let binding = |request: &execution::Request| {
        let cfg = request.resolve().unwrap();
        request.binding(&cfg).unwrap()
    };
    assert_eq!(binding(&plain), binding(&backed));
}
