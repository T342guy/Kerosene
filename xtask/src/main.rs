// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Repository chores, as `cargo xtask <task>`.
//!
//! ```text
//! cargo xtask bundle              # target/bundle/kerosene: the crate that is published
//! cargo xtask bundle --out <dir>
//! cargo xtask publish --dry-run   # check, bundle, and publish -- without the upload
//! cargo xtask publish             # check, bundle, and publish
//! cargo xtask layers              # every crate depends only on the layers below it
//! cargo xtask bench               # build, play and draw two levels, and time it all
//! ```

mod bundle;
mod layers;
mod publish;
mod rewrite;

/// The repository: the directory above this crate.
pub fn repo_root() -> anyhow::Result<std::path::PathBuf> {
    use anyhow::Context;
    Ok(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("xtask is inside the repository")?
        .to_path_buf())
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("bundle") => bundle::run(&args[1..]),
        Some("publish") => publish::run(&args[1..]),
        Some("layers") => layers::run(&args[1..]),
        Some("bench") => bench(&args[1..]),
        // Asking is not a mistake: the usage, on stdout, and success.
        Some("help" | "--help" | "-h") => {
            println!("{USAGE}");
            Ok(())
        }
        Some(other) => {
            eprintln!("unknown task {other:?}\n\n{USAGE}");
            std::process::exit(2)
        }
        None => {
            eprintln!("{USAGE}");
            std::process::exit(2)
        }
    }
}

/// Build what is measured, optimised, and hand over to the program that
/// measures it: `tools/kerosene-tools/examples/bench.rs`.
fn bench(args: &[String]) -> anyhow::Result<()> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let run = |words: &[&str], rest: &[String]| -> anyhow::Result<()> {
        let status = std::process::Command::new(&cargo)
            .args(words)
            .args(rest)
            .current_dir(repo_root()?)
            .status()?;
        anyhow::ensure!(status.success(), "cargo {} failed", words.join(" "));
        Ok(())
    };
    run(
        &[
            "build",
            "--release",
            "-p",
            "kerosene-runtime",
            "-p",
            "kerosene-tools",
        ],
        &[],
    )?;
    run(
        &[
            "run",
            "--release",
            "-p",
            "kerosene-tools",
            "--example",
            "bench",
            "--",
        ],
        args,
    )
}

const USAGE: &str = "usage: cargo xtask bundle [--out <dir>]
       cargo xtask publish [--dry-run] [--yes]
       cargo xtask layers
       cargo xtask bench [--out FILE] [--compare FILE] [--no-build]
                         [--no-frames] [--content DIR --map NAME]
                         [--exe FILE]

bundle   assemble the one `kerosene` crate crates.io gets, from the workspace
publish  check the release, bundle it and publish it to crates.io
layers   check that every crate depends only on the layers below it
bench    build, play and draw some levels, and report how long it all took";
