//! A research-only view of the existing product modules and entry helpers.
//! All implementations remain in src; this does not change the product entry.
include!("../../src/main.rs");

#[allow(unused_imports, private_interfaces)]
pub(crate) mod shared {
    macro_rules! module_view {
        ($($name:ident),* $(,)?) => {
            $(pub(crate) mod $name { pub(crate) use super::super::$name::*; })*
        };
    }
    module_view!(
        api,
        application,
        auth,
        batching,
        benchmark,
        cache,
        catalog,
        compare,
        config,
        diagnostics,
        discovery,
        domain,
        download,
        evaluation,
        fit_plan,
        integrity,
        hardware,
        local_tls,
        models,
        onnx_service,
        operation,
        platform,
        process_env,
        process_identity,
        recommendation,
        resources,
        runtime,
        safe_fs,
        security_policy,
        service,
        task_evidence,
        task_feedback,
        task_input,
        task_split,
        tasks,
        tui,
        worker_sandbox,
        worker_io,
        execution,
    );

    pub(crate) fn benchmark_request(model: &str) -> serde_json::Value {
        super::application::benchmark_request(model)
    }
    pub(crate) fn benchmark_request_sha256(model: &str) -> String {
        super::application::benchmark_request_sha256(model)
    }
    pub(crate) fn benchmark_profile(model: &str) -> (&'static str, &'static str) {
        super::application::benchmark_profile(model)
    }
    pub(crate) fn executable_sha256() -> anyhow::Result<String> {
        super::application::executable_sha256()
    }
    pub(crate) fn read_server(
        path: &std::path::Path,
    ) -> anyhow::Result<Option<super::application::ManagedServer>> {
        super::application::read_server(path)
    }
    pub(crate) fn owned_process(
        state: &super::application::ManagedServer,
        cache_dir: &std::path::Path,
    ) -> anyhow::Result<bool> {
        super::application::owned_process(state, cache_dir)
    }
    pub(crate) fn ensure_record_inactive(
        state: &super::application::ManagedServer,
    ) -> anyhow::Result<()> {
        super::application::ensure_record_inactive(state)
    }
    pub(crate) async fn healthy(
        cache: &std::path::Path,
        port: u16,
        model: &str,
    ) -> anyhow::Result<serde_json::Value> {
        super::application::healthy(cache, port, model).await
    }
    pub(crate) fn write_json(
        path: &std::path::Path,
        value: &impl serde::Serialize,
    ) -> anyhow::Result<()> {
        super::application::write_json(path, value)
    }
    pub(crate) fn stop(config: &super::config::AppConfig) -> anyhow::Result<()> {
        super::application::stop(config)
    }
    pub(crate) async fn up(config: &super::config::AppConfig) -> anyhow::Result<()> {
        super::application::up(config).await
    }
    pub(crate) fn local_benchmarks(
        config: &super::config::AppConfig,
        hardware: &super::hardware::Hardware,
    ) -> serde_json::Map<String, serde_json::Value> {
        super::local_benchmarks(config, hardware)
    }
}
