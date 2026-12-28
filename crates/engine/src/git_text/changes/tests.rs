use super::*;

fn file(path: &str) -> File {
    File {
        path: path.into(),
        old: None,
        lines: Some((1, 1)),
    }
}

fn reason(path: &str) -> Option<&'static str> {
    left_out(&file(path), &HashSet::new())
}

#[test]
fn files_that_hold_secrets_are_never_shown() {
    for path in [
        ".env",
        "apps/web/.env.production",
        "prod.env",
        ".npmrc",
        "deploy/ID_RSA",
        "id_ed25519.old",
        "certs/server.pem",
        "certs/server.key",
        "android/upload.jks",
        "home/.aws/config",
        ".kube/config",
        "infra/prod.tfvars",
        "config/secrets.yml",
        "credentials.json",
        "service-account-prod.json",
    ] {
        assert_eq!(reason(path), Some("private, not shown"), "{path}");
    }
    for path in [
        ".env.example",
        "src/environment.rs",
        "src/secrets.rs",
        "src/credentials/store.ts",
        "docs/keys.md",
    ] {
        assert_eq!(reason(path), None, "{path}");
    }
    // Renaming one away doesn't make what it held public.
    let renamed = File {
        old: Some(".env".into()),
        ..file("settings.txt")
    };
    assert_eq!(
        left_out(&renamed, &HashSet::new()),
        Some("private, not shown")
    );
}

#[test]
fn lockfiles_generated_and_binary_files_are_only_named() {
    assert_eq!(reason("Cargo.lock"), Some("lockfile"));
    assert_eq!(reason("web/package-lock.json"), Some("lockfile"));
    assert_eq!(reason("go.sum"), Some("lockfile"));
    assert_eq!(reason("public/app.min.js"), Some("generated"));
    assert_eq!(reason("vendor/lib/a.go"), Some("generated"));
    assert_eq!(reason("src/block.rs"), None);
    let marked = HashSet::from(["api/types.ts".to_owned()]);
    assert_eq!(left_out(&file("api/types.ts"), &marked), Some("generated"));
    let image = File {
        lines: None,
        ..file("logo.png")
    };
    assert_eq!(image.line(left_out(&image, &marked)), "logo.png (binary)\n");
}

#[test]
fn numstat_reads_renames_binaries_and_odd_names() {
    let files = parse_numstat("3\t1\ta b\tc.rs\0-\t-\tlogo.png\x000\t0\t\0old.rs\0new.rs\0");
    let lines: Vec<String> = files.iter().map(|file| file.line(None)).collect();
    assert_eq!(
        lines,
        [
            "a b\tc.rs +3 -1\n",
            "logo.png\n",
            "old.rs -> new.rs +0 -0\n"
        ]
    );
}

fn patch(name: &str, lines: usize) -> String {
    let mut patch = format!("diff --git a/{name} b/{name}\n@@ -0,0 +1,{lines} @@\n");
    for line in 0..lines {
        patch.push_str(&format!("+{name} line {line}\n"));
    }
    patch
}

#[test]
fn a_big_file_never_hides_the_small_ones() {
    let small = patch("small.rs", 3);
    let whole = format!(
        "{}{small}{}",
        patch("big.rs", 5_000),
        patch("other.rs", 5_000)
    );
    let fitted = fit(&whole, 4_000);
    assert!(fitted.len() < 4_200, "{}", fitted.len());
    assert!(fitted.contains(&small));
    assert!(fitted.contains("+big.rs line 0\n") && fitted.contains("+other.rs line 0\n"));
    assert_eq!(fitted.matches(" more lines]\n").count(), 2);
    // Nothing is cut when everything fits.
    assert_eq!(fit(&small, 4_000), small);
}

#[test]
fn a_file_cannot_pass_its_own_text_off_as_another_file() {
    let patch = "diff --git a/a b/a\n@@ -0,0 +1 @@\n+diff --git a/.env b/.env\n";
    assert_eq!(split_files(patch).len(), 1);
}

#[test]
fn keys_inside_ordinary_files_are_left_out() {
    let key = "diff --git a/a.txt b/a.txt\n+-----BEGIN RSA PRIVATE KEY-----\n+MIIE\n";
    let token = "diff --git a/b.rs b/b.rs\n+let t = \"ghp_abcdefghij0123456789ABCD\";\n";
    let fitted = fit(&format!("{key}{token}"), 4_000);
    assert_eq!(
        fitted,
        "diff --git a/b.rs b/b.rs\n+let t = \"[redacted]\";\n"
    );
}

#[test]
fn long_lines_are_cut_at_a_character() {
    let long = format!("diff --git a/a b/a\n+{}\n", "é".repeat(5_000));
    let fitted = fit(&long, 4_000);
    assert!(fitted.ends_with("é…\n"));
    assert!(fitted.chars().count() < 500);
}
