//! The served `/install.ps1` against real Windows PowerShell: it must parse, and its `-DryRun`
//! mode must read and validate this site's `/downloads/desktop.json` without changing anything.
//! Skipped where Windows PowerShell is not available (Linux CI).

mod common;

use std::process::Command;

use common::TestHost;

fn windows_powershell() -> Option<&'static str> {
    if !cfg!(windows) {
        return None;
    }
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"])
        .status()
        .ok()
        .filter(|s| s.success())
        .map(|_| "powershell.exe")
}

async fn served_script(host: &TestHost) -> String {
    host.client
        .get(host.url("/install.ps1"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

fn run(shell: &str, script_path: &std::path::Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(shell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script_path)
        .args(args)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

#[tokio::test]
async fn parses_and_dry_runs_against_this_site() {
    let Some(shell) = windows_powershell() else {
        eprintln!("Windows PowerShell not available: skipping");
        return;
    };
    let host = TestHost::without_issuer().await;
    let dir = tempfile_dir();
    let path = dir.join("install.ps1");
    std::fs::write(&path, served_script(&host).await).unwrap();

    // Parse only: no syntax errors.
    let parse = format!(
        "$e = $null; [void][System.Management.Automation.Language.Parser]::ParseFile('{}', [ref]$null, [ref]$e); if ($e.Count) {{ $e | ForEach-Object {{ $_.ToString() }}; exit 1 }}",
        path.display()
    );
    let output = Command::new(shell)
        .args(["-NoProfile", "-NonInteractive", "-Command", &parse])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );

    let shell_owned = shell.to_owned();
    let path_owned = path.clone();
    let (ok, text) =
        tokio::task::spawn_blocking(move || run(&shell_owned, &path_owned, &["-DryRun"]))
            .await
            .unwrap();
    assert!(ok, "{text}");
    assert!(text.contains("Version 0.0.0-test"), "{text}");
    assert!(
        text.contains("tabellarius-0.0.0-test-win-x64.zip"),
        "{text}"
    );
    assert!(text.contains("Dry run finished"), "{text}");

    let shell_owned = shell.to_owned();
    let (ok, text) =
        tokio::task::spawn_blocking(move || run(&shell_owned, &path, &["-Uninstall", "-DryRun"]))
            .await
            .unwrap();
    assert!(ok, "{text}");
    assert!(text.contains("Dry run finished"), "{text}");
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn refuses_to_run_unless_rendered_by_a_site() {
    let Some(shell) = windows_powershell() else {
        eprintln!("Windows PowerShell not available: skipping");
        return;
    };
    let host = TestHost::without_issuer().await;
    let script = served_script(&host).await.replace(
        &format!("$ServerUrl = '{}'", host.base_url),
        "$ServerUrl = '{{SERVER_URL}}'",
    );
    let dir = tempfile_dir();
    let path = dir.join("install.ps1");
    std::fs::write(&path, script).unwrap();
    let shell_owned = shell.to_owned();
    let (ok, text) = tokio::task::spawn_blocking(move || run(&shell_owned, &path, &["-DryRun"]))
        .await
        .unwrap();
    assert!(!ok, "{text}");
    assert!(
        text.contains("not rendered by a Tabellarius website"),
        "{text}"
    );
    std::fs::remove_dir_all(dir).ok();
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tabellarius-install-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
