//! Binary version and runtime-current doctor checks.

use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct BinaryDoctorReport {
    pub(super) current_exe: String,
    pub(super) path_cortex: Option<String>,
    pub(super) repo_version: String,
    pub(super) container_version: Option<String>,
    pub(super) runtime_current: Option<bool>,
    pub(super) runtime_current_error: Option<String>,
}

impl BinaryDoctorReport {
    pub fn collect() -> Self {
        let current_exe = std::env::current_exe()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|error| format!("unknown: {error}"));
        let path_cortex = command_stdout("sh", &["-c", "command -v cortex"]);
        let container_version =
            command_stdout("docker", &["exec", "cortex", "cortex", "--version"]);
        let (runtime_current, runtime_current_error) = runtime_current_status();
        Self {
            current_exe,
            path_cortex,
            repo_version: env!("CARGO_PKG_VERSION").to_string(),
            container_version,
            runtime_current,
            runtime_current_error,
        }
    }

    pub(super) fn runtime_error_count(&self) -> u64 {
        if self.runtime_current == Some(false) {
            1
        } else {
            0
        }
    }

    pub fn render_text(&self) {
        println!("current_exe: {}", self.current_exe);
        println!(
            "path_cortex: {}",
            self.path_cortex.as_deref().unwrap_or("-")
        );
        println!("repo_version: {}", self.repo_version);
        println!(
            "container_version: {}",
            self.container_version.as_deref().unwrap_or("-")
        );
        println!(
            "runtime_current: {}",
            self.runtime_current
                .map(|value| value.to_string())
                .unwrap_or_else(|| "-".to_string())
        );
        if let Some(error) = &self.runtime_current_error {
            println!("runtime_current_error: {}", error);
        }
    }
}

pub async fn run_binary_doctor(json: bool) -> Result<()> {
    let report = BinaryDoctorReport::collect();
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        report.render_text();
    }
    if report.runtime_current == Some(false) {
        anyhow::bail!("running cortex container is not current");
    }
    Ok(())
}

pub(super) fn runtime_current_status() -> (Option<bool>, Option<String>) {
    let Some(script) = runtime_current_script_path() else {
        return (
            None,
            Some("scripts/check-runtime-current.sh not found".into()),
        );
    };
    match crate::env::command("bash").arg(script).output() {
        Ok(output) if output.status.success() => (Some(true), None),
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            (
                Some(false),
                Some(format!("{stdout}{stderr}").trim().to_string()),
            )
        }
        Err(error) => (None, Some(error.to_string())),
    }
}

pub(super) fn runtime_current_script_path() -> Option<std::path::PathBuf> {
    if let Some(path) = crate::env::var_os("CORTEX_RUNTIME_CHECK_SCRIPT")
        .map(std::path::PathBuf::from)
        .filter(|path| path.exists())
    {
        return Some(path);
    }

    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        candidates.push(exe_dir.join("scripts/check-runtime-current.sh"));
        candidates.push(exe_dir.join("../scripts/check-runtime-current.sh"));
        candidates.push(exe_dir.join("../../scripts/check-runtime-current.sh"));
        candidates.push(exe_dir.join("../../../scripts/check-runtime-current.sh"));
    }
    candidates.push(std::path::PathBuf::from("scripts/check-runtime-current.sh"));

    candidates.into_iter().find(|path| path.exists())
}

pub(super) fn command_stdout(command: &str, args: &[&str]) -> Option<String> {
    crate::env::command(command)
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|value| !value.is_empty())
}
