//! `gen_assets`: the shell completions and the man pages of `slicefs`, made
//! from the clap definition of the command line (`slicefs_cli::cli::Cli`).
//! The release runs it once (`scripts/release/assets.sh`) and packs its
//! output into every archive (#190).
//!
//! Usage: `cargo run -p slicefs-cli --example gen_assets -- OUT`
//!
//! It writes:
//! - `OUT/completions/slicefs.bash`, `OUT/completions/_slicefs` (zsh),
//!   `OUT/completions/slicefs.fish`
//! - `OUT/slicefs.1`: the page of the program, with the list of the
//!   subcommands
//! - `OUT/man/slicefs-<subcommand>.1`: one page per subcommand (also the
//!   subcommands of `root` and `pin`)
//!
//! Exit status: 0 done, 1 a write failed, 2 a usage error.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use clap::CommandFactory;
use clap_complete::Shell;
use slicefs_cli::cli::Cli;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(out), None) = (args.next(), args.next()) else {
        eprintln!("usage: gen_assets OUT");
        return ExitCode::from(2);
    };
    match write_assets(Path::new(&out)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gen_assets: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Write the completions and the man pages into `out`.
fn write_assets(out: &Path) -> std::io::Result<()> {
    let completions = out.join("completions");
    let man = out.join("man");
    fs::create_dir_all(&completions)?;
    fs::create_dir_all(&man)?;
    let mut cmd = Cli::command();
    for shell in [Shell::Bash, Shell::Zsh, Shell::Fish] {
        clap_complete::generate_to(shell, &mut cmd, "slicefs", &completions)?;
    }
    // slicefs.1 and one page per subcommand (slicefs-mount.1, ...); the page
    // of the program goes to the top of the archive.
    clap_mangen::generate_to(Cli::command(), &man)?;
    fs::rename(man.join("slicefs.1"), out.join("slicefs.1"))
}

#[cfg(test)]
mod tests {
    use super::write_assets;
    use clap::CommandFactory;
    use slicefs_cli::cli::Cli;

    /// The page of the program names every subcommand, every subcommand has
    /// its own page, and the three completion files are not empty.
    #[test]
    fn assets_name_every_subcommand() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path();
        write_assets(out).unwrap();

        let page = std::fs::read_to_string(out.join("slicefs.1")).unwrap();
        let cmd = Cli::command();
        let names: Vec<&str> = cmd.get_subcommands().map(|c| c.get_name()).collect();
        assert!(names.len() >= 9, "subcommands of the Cli: {names:?}");
        for name in &names {
            assert!(page.contains(name), "slicefs.1 does not name the subcommand {name}");
            let sub = out.join("man").join(format!("slicefs-{name}.1"));
            assert!(sub.is_file(), "no page {}", sub.display());
        }

        for file in ["slicefs.bash", "_slicefs", "slicefs.fish"] {
            let path = out.join("completions").join(file);
            let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            assert!(len > 0, "empty or missing completion file {}", path.display());
        }
    }
}
