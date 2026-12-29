use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use tl_release_verify::{
    ct_eq, hash_safe_file, hex, parse_manifest, read_manifest_bounded, render_manifest, safe_path,
    sha256, verify, Entry, Hasher, ManifestError, Outcome, MAX_MANIFEST_BYTES,
};

const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

#[test]
fn sha256_known_answers() {
    assert_eq!(hex(&sha256(b"abc")), ABC);
    assert_eq!(
        hex(&sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    let mut h = Hasher::new();
    h.update(b"a");
    h.update(b"bc");
    assert_eq!(hex(&h.finish()), ABC);
}

#[test]
fn parses_gnu_text_and_binary_lines() {
    let m = format!("{ABC}  a.txt\n\n{ABC} *dir/b c.exe\r\n");
    let e = parse_manifest(&m).unwrap();
    assert_eq!(e.len(), 2);
    assert_eq!(e[0].path, "a.txt");
    assert_eq!(e[1].path, "dir/b c.exe");
    assert_eq!(
        render_manifest(&e),
        format!("{ABC} *a.txt\n{ABC} *dir/b c.exe\n")
    );
    assert_eq!(parse_manifest(&render_manifest(&e)).unwrap(), e);
}

#[test]
fn malformed_manifests_are_refused() {
    let up = ABC.to_uppercase();
    let cases = [
        (format!("{ABC} a.txt\n"), ManifestError::Syntax(1)),
        (format!("{}  a.txt\n", &ABC[..63]), ManifestError::Syntax(1)),
        (format!("{up}  a.txt\n"), ManifestError::Syntax(1)),
        (format!("{ABC}  ../a.txt\n"), ManifestError::BadPath(1)),
        (format!("{ABC}  /etc/passwd\n"), ManifestError::BadPath(1)),
        (format!("{ABC}  a/./b\n"), ManifestError::BadPath(1)),
        (format!("{ABC}  a\\b\n"), ManifestError::BadPath(1)),
        (format!("{ABC}  -rf\n"), ManifestError::BadPath(1)),
        (format!("{ABC}  a\n{ABC}  a\n"), ManifestError::Duplicate(2)),
        ("\n\n".to_string(), ManifestError::Empty),
        ("garbage\n".to_string(), ManifestError::Syntax(1)),
    ];
    for (text, err) in cases {
        assert_eq!(parse_manifest(&text), Err(err), "{text:?}");
    }
    assert!(safe_path("TradeLayer-Wallet-Setup-0.1.exe"));
    assert!(!safe_path(""));
    assert!(!safe_path(&"a".repeat(256)));
}

#[test]
fn verify_reports_missing_mismatch_and_unlisted() {
    let e = vec![
        Entry {
            path: "a".into(),
            sha256: sha256(b"abc"),
        },
        Entry {
            path: "b".into(),
            sha256: sha256(b"b"),
        },
        Entry {
            path: "c".into(),
            sha256: sha256(b"c"),
        },
    ];
    let mut present = BTreeMap::new();
    present.insert("a".to_string(), sha256(b"abc"));
    present.insert("b".to_string(), sha256(b"tampered"));
    present.insert("extra.exe".to_string(), sha256(b"x"));
    let r = verify(&e, &present);
    assert_eq!(r.results[0].1, Outcome::Ok);
    assert_eq!(
        r.results[1].1,
        Outcome::Mismatch {
            actual: sha256(b"tampered")
        }
    );
    assert_eq!(r.results[2].1, Outcome::Missing);
    assert_eq!(r.unlisted, ["extra.exe"]);
    assert!(!r.all_ok());
    present.remove("extra.exe");
    present.insert("b".to_string(), sha256(b"b"));
    present.insert("c".to_string(), sha256(b"c"));
    assert!(verify(&e, &present).all_ok());
}

#[test]
fn committed_manifest_matches_the_downloads_in_this_repository() {
    let book = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../_book");
    let text = std::fs::read_to_string(book.join("RELEASES.sha256")).unwrap();
    let entries = parse_manifest(&text).unwrap();
    let mut present = BTreeMap::new();
    for e in &entries {
        // Git LFS pointer files or blob-filtered clones would not match; skip absent.
        if let Ok(bytes) = std::fs::read(book.join(&e.path)) {
            present.insert(e.path.clone(), sha256(&bytes));
        }
    }
    let report = verify(&entries, &present);
    for (path, outcome) in &report.results {
        assert!(
            matches!(outcome, Outcome::Ok | Outcome::Missing),
            "{path}: {outcome:?}"
        );
    }
    assert_eq!(entries.len(), 2);
}

fn temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "tl-release-verify-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn empty_manifest_does_not_fail_open_and_ct_eq_checks_all_bytes() {
    let report = verify(&[], &BTreeMap::new());
    assert!(!report.all_ok());

    let a = sha256(b"release-artifact");
    assert!(ct_eq(&a, &a));
    for idx in [0usize, 15, 31] {
        let mut b = a;
        b[idx] ^= 1;
        assert!(!ct_eq(&a, &b));
    }
}

#[test]
fn safe_path_rejects_windows_devices_trailing_dots_and_subpath_hyphens() {
    for bad in [
        "NUL",
        "nul.txt",
        "CON",
        "prn.exe",
        "AUX",
        "COM1",
        "LPT9.zip",
        "dir/NUL",
        "a.txt.",
        "dir./file.txt",
        "...",
        "dir/-rf",
    ] {
        assert!(!safe_path(bad), "{bad:?}");
    }
}

#[test]
fn bounded_manifest_reader_and_safe_file_hasher_enforce_limits_and_types() {
    let dir = temp_dir("bounds");
    let big = dir.join("big.sha256");
    std::fs::write(&big, vec![b'a'; MAX_MANIFEST_BYTES + 1]).unwrap();
    assert!(read_manifest_bounded(&big).is_err());

    let sub = dir.join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("ok.bin"), b"abc").unwrap();
    assert_eq!(hex(&hash_safe_file(&dir, "sub/ok.bin").unwrap()), ABC);
    // Directory is not a regular file.
    assert!(hash_safe_file(&dir, "sub").is_err());
    // Unsafe path rejected inside hash_safe_file too.
    assert!(hash_safe_file(&dir, "../outside").is_err());

    // Symlink escape check (tested whenever the OS allows creating symlinks).
    let outside = temp_dir("outside");
    let secret = outside.join("secret.txt");
    std::fs::write(&secret, b"secret").unwrap();
    let link = dir.join("escape.txt");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&secret, &link).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&secret, &link).is_ok();
    if linked {
        let err = hash_safe_file(&dir, "escape.txt").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    }

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn cli_refuses_unreadable_extra_artifacts_and_duplicate_make_paths() {
    let dir = temp_dir("cli");
    std::fs::write(dir.join("a.bin"), b"abc").unwrap();
    let manifest = dir.join("RELEASES.sha256");
    std::fs::write(&manifest, format!("{ABC} *a.bin\n")).unwrap();
    let bin = env!("CARGO_BIN_EXE_tl-release-verify");

    // Passing a missing extra artifact must NOT silently succeed.
    let status = Command::new(bin)
        .args([
            "check",
            manifest.to_str().unwrap(),
            dir.to_str().unwrap(),
            "ghost.bin",
        ])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));

    // `make` must refuse duplicate artifact paths.
    let status = Command::new(bin)
        .args(["make", dir.to_str().unwrap(), "a.bin", "a.bin"])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));

    // Clean check succeeds.
    let status = Command::new(bin)
        .args(["check", manifest.to_str().unwrap(), dir.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(status.success());

    let _ = std::fs::remove_dir_all(&dir);
}
