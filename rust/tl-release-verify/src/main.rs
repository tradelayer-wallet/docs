//! `tl-release-verify check <manifest> <dir> [artifact ...]`
//! `tl-release-verify make <dir> <artifact ...>`
//!
//! `check` hashes the listed artifacts (and any extra artifacts named on the command
//! line, which are reported as unlisted) relative to `<dir>`; exit 0 only if all match.
//! `make` prints a manifest for the named artifacts.
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;
use std::process::ExitCode;
use tl_release_verify::{
    hash_safe_file, hex, parse_manifest, read_manifest_bounded, render_manifest, safe_path, Entry,
    Outcome, MAX_ENTRIES,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") if args.len() >= 3 => {
            let text = match read_manifest_bounded(Path::new(&args[1])) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("manifest: {e}");
                    return ExitCode::from(2);
                }
            };
            let entries = match parse_manifest(&text) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("manifest: {e}");
                    return ExitCode::from(2);
                }
            };
            let dir = Path::new(&args[2]);
            let mut present = BTreeMap::new();
            for entry in &entries {
                if !safe_path(&entry.path) {
                    eprintln!("refusing unsafe path {:?}", entry.path);
                    return ExitCode::from(2);
                }
                match hash_safe_file(dir, &entry.path) {
                    Ok(d) => {
                        present.insert(entry.path.clone(), d);
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => {
                        eprintln!("{}: {e}", entry.path);
                        return ExitCode::from(2);
                    }
                }
            }
            for name in &args[3..] {
                if !safe_path(name) {
                    eprintln!("refusing unsafe path {name:?}");
                    return ExitCode::from(2);
                }
                if present.contains_key(name) {
                    continue;
                }
                match hash_safe_file(dir, name) {
                    Ok(d) => {
                        present.insert(name.clone(), d);
                    }
                    Err(e) => {
                        eprintln!("{name}: {e}");
                        return ExitCode::from(2);
                    }
                }
            }
            let report = tl_release_verify::verify(&entries, &present);
            for (path, outcome) in &report.results {
                match outcome {
                    Outcome::Ok => println!("OK        {path}"),
                    Outcome::Missing => println!("MISSING   {path}"),
                    Outcome::Mismatch { actual } => {
                        println!("MISMATCH  {path} (actual {})", hex(actual))
                    }
                }
            }
            for path in &report.unlisted {
                println!("UNLISTED  {path}");
            }
            if report.all_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Some("make") if args.len() >= 3 => {
            if args.len() - 2 > MAX_ENTRIES {
                eprintln!("too many artifacts (max {MAX_ENTRIES})");
                return ExitCode::from(2);
            }
            let dir = Path::new(&args[1]);
            let mut entries = Vec::new();
            let mut seen = BTreeSet::new();
            for name in &args[2..] {
                if !safe_path(name) {
                    eprintln!("refusing unsafe path {name:?}");
                    return ExitCode::from(2);
                }
                if !seen.insert(name.as_str()) {
                    eprintln!("duplicate artifact path {name:?}");
                    return ExitCode::from(2);
                }
                match hash_safe_file(dir, name) {
                    Ok(sha256) => entries.push(Entry {
                        path: name.clone(),
                        sha256,
                    }),
                    Err(e) => {
                        eprintln!("{name}: {e}");
                        return ExitCode::from(2);
                    }
                }
            }
            print!("{}", render_manifest(&entries));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("usage: tl-release-verify check <manifest> <dir> [artifact ...]");
            eprintln!("       tl-release-verify make <dir> <artifact ...>");
            ExitCode::from(2)
        }
    }
}
