//! `crash_load`: the load and the oracle of the crash and soak tests
//! (Phase 28, CRSH-01). `scripts/docker-linux-test/crash.sh` runs it.
//!
//! - `plan`: the seed and the kill time of one round
//! - `init`: the model of an empty subtree
//! - `run`: one load process on its subtree of a live mount, with a journal
//!   outside the mount
//! - `check`: the subtree after a crash (or a clean unmount) against the
//!   journal and the model
//!
//! Exit status: 0 ok or pass, 1 the check failed, 2 a usage or input error,
//! 3 an operation failed in `run`.

mod check;
mod content;
mod journal;
mod load;
mod model;

use clap::{Parser, Subcommand, ValueEnum};
use content::splitmix;
use model::Model;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "crash_load", about = "Load and oracle of the SliceFS crash tests")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    Crashed,
    Clean,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print `round=R seed=<16 hex> kill_after_ms=<n>`.
    Plan {
        #[arg(long, value_parser = parse_hex)]
        base_seed: u64,
        #[arg(long)]
        round: u64,
        /// The largest kill time in ms (at least 3000).
        #[arg(long, default_value_t = 75000)]
        kill_max_ms: u64,
    },
    /// Write the model of an empty subtree.
    Init {
        #[arg(long)]
        model_out: PathBuf,
    },
    /// Run one load process until an operation fails, the stop file exists,
    /// or it is killed.
    Run {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        proc: u32,
        #[arg(long, value_parser = parse_hex)]
        seed: u64,
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        model_in: PathBuf,
        /// The written bytes per second of this process, in KiB.
        #[arg(long, default_value_t = 1024)]
        rate_kib: u64,
        #[arg(long)]
        stop_file: Option<PathBuf>,
    },
    /// Check a subtree against its journal and its model.
    Check {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        model_in: PathBuf,
        #[arg(long)]
        model_out: PathBuf,
        #[arg(long, value_enum)]
        mode: ModeArg,
    },
}

fn parse_hex(s: &str) -> Result<u64, String> {
    u64::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|e| format!("not a hex number: {s}: {e}"))
}

/// The seed of round `r` and its kill time in ms, uniform in [3000, max].
pub fn plan(base: u64, r: u64, max: u64) -> (u64, u64) {
    let seed = splitmix(base ^ splitmix(r));
    (seed, 3000 + splitmix(seed) % (max - 3000 + 1))
}

/// Reads a model file: the model and the BLAKE3 hex of the file bytes.
fn read_model(p: &Path) -> Result<(Model, String), String> {
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let m: Model = serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok((m, blake3::hash(&bytes).to_hex().to_string()))
}

fn write_model(p: &Path, m: &Model) -> Result<(), String> {
    let mut s = serde_json::to_string(m).map_err(|e| e.to_string())?;
    s.push('\n');
    std::fs::write(p, s).map_err(|e| format!("{}: {e}", p.display()))
}

/// The parent of `root` is a live mount: its device differs from the device
/// of its own parent.
fn on_live_mount(root: &Path) -> Result<(), String> {
    let mnt = root.parent().ok_or("the root has no parent")?;
    let up = mnt.parent().ok_or("the mount point has no parent")?;
    let dm = std::fs::metadata(mnt).map_err(|e| format!("{}: {e}", mnt.display()))?.dev();
    let du = std::fs::metadata(up).map_err(|e| format!("{}: {e}", up.display()))?.dev();
    if dm == du { Err(format!("{} is not a live mount", mnt.display())) } else { Ok(()) }
}

fn cmd_check(root: &Path, journal: &Path, model_in: &Path, model_out: &Path, mode: check::Mode) -> Result<u8, String> {
    on_live_mount(root)?;
    let text = std::fs::read_to_string(journal).map_err(|e| format!("{}: {e}", journal.display()))?;
    let j = journal::parse(&text).map_err(|e| format!("{}: {e}", journal.display()))?;
    let (m, hash) = read_model(model_in)?;
    if hash != j.model_hash {
        return Err(format!("{}: the hash {hash} is not the model of the journal ({})", model_in.display(), j.model_hash));
    }
    let out = check::check(root, &j, &m, mode)?;
    for l in out.lines(j.proc) {
        println!("{l}");
    }
    if !out.pass {
        return Ok(1);
    }
    write_model(model_out, out.model.as_ref().expect("a pass has a model"))?;
    Ok(0)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let r: Result<u8, String> = match cli.cmd {
        Cmd::Plan { base_seed, round, kill_max_ms } => {
            if kill_max_ms < 3000 {
                Err("--kill-max-ms must be at least 3000".into())
            } else {
                let (seed, kill) = plan(base_seed, round, kill_max_ms);
                println!("round={round} seed={seed:016x} kill_after_ms={kill}");
                Ok(0)
            }
        }
        Cmd::Init { model_out } => write_model(&model_out, &Model::empty()).map(|()| 0),
        Cmd::Run { root, proc, seed, journal, model_in, rate_kib, stop_file } => read_model(&model_in).map(|(model, model_hash)| {
            load::run(load::RunArgs { root: &root, proc, seed, journal: &journal, model, model_hash, rate_kib, stop_file: stop_file.as_deref() })
        }),
        Cmd::Check { root, journal, model_in, model_out, mode } => {
            let mode = match mode {
                ModeArg::Crashed => check::Mode::Crashed,
                ModeArg::Clean => check::Mode::Clean,
            };
            cmd_check(&root, &journal, &model_in, &model_out, mode)
        }
    };
    match r {
        Ok(c) => ExitCode::from(c),
        Err(e) => {
            eprintln!("crash_load: {e}");
            ExitCode::from(2)
        }
    }
}
