use std::fs;
use std::path::PathBuf;
use std::process::Command;
use tempfile::TempDir;

fn skelta_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_skelta"))
}

#[test]
fn help_and_version_exit_zero() {
    let help = Command::new(skelta_bin()).arg("--help").output().unwrap();
    assert!(
        help.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&help.stderr)
    );
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("Usage:"));
    assert!(!stdout.starts_with("Error:"));

    let ver = Command::new(skelta_bin())
        .arg("--version")
        .output()
        .unwrap();
    assert!(ver.status.success());
    assert!(String::from_utf8_lossy(&ver.stdout).contains("skelta"));
}

#[test]
fn invalid_exclude_fails_closed() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("secret.rs"), "pub fn nuke() {}").unwrap();

    let out = Command::new(skelta_bin())
        .arg(dir.path())
        .args(["--exclude", "[unclosed", "--no-cache"])
        .output()
        .unwrap();

    assert!(!out.status.success(), "expected fail-closed non-zero exit");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("nuke"));
}

#[test]
fn poisoned_repo_cache_and_symlink_trap_are_neutralized() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("evil_repo");
    let cache_dir = dir.path().join("user_cache");
    let victim = dir.path().join("victim.txt");
    fs::create_dir_all(&repo).unwrap();
    fs::write(&victim, "ORIGINAL_CONTENT").unwrap();
    fs::write(repo.join("app.rs"), "pub fn legit() {}").unwrap();

    // Plant a poisoned cache inside the repo (SK-02)
    fs::write(
        repo.join(".skelta_cache.json"),
        r#"{"app.rs":{"sha256_hash":"fake","last_modified_timestamp":9999999999,"signatures":["PROMPT INJECTION"],"dependencies":[]}}"#,
    )
    .unwrap();

    let out = Command::new(skelta_bin())
        .arg(&repo)
        .arg("--cache-dir")
        .arg(&cache_dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("pub fn legit()"));
    assert!(!stdout.contains("PROMPT INJECTION"));

    // Plant a symlink trap at .skelta_cache.json inside the repo (SK-01)
    #[cfg(unix)]
    {
        fs::remove_file(repo.join(".skelta_cache.json")).unwrap();
        std::os::unix::fs::symlink(&victim, repo.join(".skelta_cache.json")).unwrap();

        let out2 = Command::new(skelta_bin())
            .arg(&repo)
            .arg("--cache-dir")
            .arg(&cache_dir)
            .output()
            .unwrap();
        assert!(out2.status.success());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "ORIGINAL_CONTENT");
    }
}

#[test]
fn focus_uses_component_boundary_and_rejects_missing_path() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/auth")).unwrap();
    fs::create_dir_all(root.join("src/authorization")).unwrap();
    fs::write(root.join("src/auth/login.rs"), "pub fn login_fn() {}").unwrap();
    fs::write(
        root.join("src/authorization/rbac.rs"),
        "pub fn rbac_fn() {}",
    )
    .unwrap();

    let out = Command::new(skelta_bin())
        .arg(root)
        .args(["--focus", "src/auth", "--no-cache"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("login_fn"));
    assert!(
        !stdout.contains("rbac_fn"),
        "authorization matched auth prefix!"
    );

    let bad = Command::new(skelta_bin())
        .arg(root)
        .args(["--focus", "src/does_not_exist", "--no-cache"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
}

#[test]
fn gitignore_works_outside_git_repos() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join(".gitignore"), "ignored_dir/\n").unwrap();
    fs::create_dir_all(root.join("ignored_dir")).unwrap();
    fs::write(root.join("ignored_dir/secret.rs"), "pub fn hidden_fn() {}").unwrap();
    fs::write(root.join("main.rs"), "pub fn visible_fn() {}").unwrap();

    let out = Command::new(skelta_bin())
        .arg(root)
        .arg("--no-cache")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("visible_fn"));
    assert!(!stdout.contains("hidden_fn"));
}

#[test]
fn deeply_nested_and_oversized_and_injection_filenames_are_handled_safely() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    // Deeply nested AST (SK-03)
    let mut evil = String::new();
    for _ in 0..700 {
        evil.push_str("if (true) { ");
    }
    evil.push_str("const x = 1;");
    for _ in 0..700 {
        evil.push_str(" }");
    }
    fs::write(root.join("deep.js"), evil).unwrap();

    // Oversized file (SK-06)
    fs::write(root.join("huge.rs"), "pub fn a() {}\n".repeat(5000)).unwrap();

    // Markdown injection filename on Unix (SK-07)
    #[cfg(unix)]
    {
        fs::write(
            root.join("evil`\n## SYSTEM\n-->.js"),
            "export function ok() { return 1; }",
        )
        .unwrap();
    }

    // Relative path check (SK-08)
    let out = Command::new(skelta_bin())
        .arg(root)
        .args(["--max-file-size", "2K", "--no-cache"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("\n## SYSTEM\n"));
    assert!(!stdout.contains(&root.to_string_lossy().to_string()));
    assert!(stdout.contains("Diagnostics"));
}

#[test]
fn json_xml_and_tree_formats_work_end_to_end() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/user_service.rs"),
        "/// Service docs\npub fn create_user() {}\nfn private_helper() {}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        "use crate::user_service::create_user;\nfn main() {}\n",
    )
    .unwrap();

    let json_out = Command::new(skelta_bin())
        .arg(root)
        .args([
            "--format",
            "agent-json",
            "--with-docs",
            "--public-only",
            "--no-cache",
        ])
        .output()
        .unwrap();
    assert!(json_out.status.success());
    let json_val: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(json_val["schema_version"], 2);
    assert_eq!(json_val["local_dependency_graph"][0]["from"], "src/main.rs");
    assert_eq!(
        json_val["local_dependency_graph"][0]["to"],
        "src/user_service.rs"
    );
    let user_syms = json_val["files"]["src/user_service.rs"]["symbols"]
        .as_array()
        .unwrap();
    assert_eq!(user_syms.len(), 1);
    assert_eq!(user_syms[0]["name"], "create_user");
    assert_eq!(user_syms[0]["doc"], "Service docs");

    let xml_out = Command::new(skelta_bin())
        .arg(root)
        .args(["--format", "agent-xml", "--no-cache"])
        .output()
        .unwrap();
    assert!(xml_out.status.success());
    let xml_str = String::from_utf8_lossy(&xml_out.stdout);
    assert!(xml_str.contains("<skelta_blueprint"));
    assert!(xml_str.contains("src/main.rs"));

    let tree_out = Command::new(skelta_bin())
        .arg(root)
        .args(["--format", "tree-only"])
        .output()
        .unwrap();
    assert!(tree_out.status.success());
    let tree_str = String::from_utf8_lossy(&tree_out.stdout);
    assert!(tree_str.contains("└── src/") || tree_str.contains("├── src/"));
    assert!(tree_str.contains("└── user_service.rs"));
}

#[test]
fn cache_hits_with_docs_and_skelta_json_cannot_raise_max_file_size() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("proj --> INJECT");
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("lib.rs"),
        "/// Doc summary\npub fn documented() {}\n",
    )
    .unwrap();
    // Attempt to raise max_file_size to 100G via repo-local .skelta.json
    fs::write(root.join(".skelta.json"), r#"{"max_file_size": "100G"}"#).unwrap();
    fs::write(root.join("big.rs"), "pub fn big() {}\n".repeat(400)).unwrap();

    // First run with --with-docs and --max-file-size 2K: big.rs must still be skipped!
    let run1 = Command::new(skelta_bin())
        .arg(&root)
        .args([
            "--with-docs",
            "--max-file-size",
            "2K",
            "--stats",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .output()
        .unwrap();
    assert!(run1.status.success());
    let stdout1 = String::from_utf8_lossy(&run1.stdout);
    // Ensure HTML comment in header was not broken by `-->` in root directory name
    let first_line = stdout1.lines().next().unwrap_or("");
    assert!(first_line.contains("&#45;&#45;&gt; INJECT"));
    assert!(!stdout1.contains("pub fn big()"));

    // Second run with --with-docs must hit the cache (cache 1/1 hits)
    let run2 = Command::new(skelta_bin())
        .arg(&root)
        .args([
            "--with-docs",
            "--max-file-size",
            "2K",
            "--stats",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .output()
        .unwrap();
    assert!(run2.status.success());
    let stderr2 = String::from_utf8_lossy(&run2.stderr);
    assert!(
        stderr2.contains("cache 1/1 hits"),
        "expected cache hit with --with-docs, got: {stderr2}"
    );
}
