//! A profile warning on a concept must not replace that concept's stable-ID
//! scan error. Both findings are reported and `okf validate` exits 1.
//! Port of okf-core `test_validate_profile_warning_keeps_missing_stable_id_error`.

use std::fs;
use std::process::Command;

#[test]
fn validate_profile_warning_keeps_missing_stable_id_error() {
    let root = std::env::temp_dir().join(format!("okf-ccp-1329-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(&root).unwrap();

    let config_path = root.join("okf-core.toml");
    fs::write(
        &config_path,
        format!(
            "[profiles.strict]\noptional_frontmatter = []\n\n[bundles.default]\nbundle_root = \"{}\"\nprofile = \"strict\"\nstable_id_field = \"id\"\n",
            root.display()
        ),
    )
    .unwrap();
    let concept = root.join("note.md");
    fs::write(
        &concept,
        "---\ntype: concept\ncustom_field: extra\n---\nBody\n",
    )
    .unwrap();
    let concept = fs::canonicalize(&concept).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_okf"))
        .args(["validate", "--config"])
        .arg(&config_path)
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();

    let expected = format!(
        r#"{{
  "bundle": "default",
  "findings": {{
    "{path}": [
      {{
        "severity": "error",
        "message": "Scan error (stable-id-missing): Missing required stable ID field 'id'",
        "field": null,
        "line": null
      }},
      {{
        "severity": "warning",
        "message": "Unknown frontmatter field: custom_field",
        "field": "custom_field",
        "line": null
      }}
    ]
  }}
}}"#,
        path = concept.display()
    );

    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert_eq!(stdout.trim_end(), expected);
    assert!(stderr.contains("1 errors, 1 warnings"), "stderr:\n{stderr}");

    let _ = fs::remove_dir_all(&root);
}
