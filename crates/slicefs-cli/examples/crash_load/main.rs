//! `crash_load`: the load and the oracle of the crash and soak tests
//! (Phase 28, CRSH-01). `scripts/docker-linux-test/crash.sh` runs it.
//!
//! - `plan`: the seed and the kill time of one round
//! - `init`: the model of an empty subtree
//! - `run`: one load process on its subtree of a live mount, with a journal
//!   outside the mount
//! - `check`: the subtree after a crash (or a clean unmount) against the
//!   journal and the model
//! - `manifest`: one line per entry below a folder (path, type, size, BLAKE3)
//! - `refs`: the ref actor (Phase 36): the root and pin commands on the
//!   store of a live mount, with a journal outside the mount
//! - `refs-check`: the refs of an unmounted store after a crash against the
//!   journal and the model of the actor
//! - `watch`: wait for a live request of one command class in `ctl/` (the
//!   kill on sight)
//! - `live`: the labels of the live requests in `ctl/` of a crashed store
//!
//! Exit status: 0 ok or pass, 1 the check failed (or a command of `refs`
//! failed with a text that is not a `Gone` text), 2 a usage or input error,
//! 3 an operation failed in `run`, or the daemon is gone in `refs`, 4 no
//! request of the class ran before the limit of `watch`.

mod check;
mod content;
mod journal;
mod load;
mod model;
mod refs;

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
    /// Print `round=R seed=<16 hex> kill_after_ms=<n> kill=<time|sight>
    /// want=<class>` (the class of command that a kill on sight waits for).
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
    /// Print `<path>\t<d|f|other>\t<size or ->\t<BLAKE3 hex or ->` for each
    /// entry below DIR, sorted by path bytes.
    Manifest {
        #[arg(long)]
        dir: PathBuf,
    },
    /// Run the ref actor on the store of a live mount until the daemon is
    /// gone (exit 3) or a command fails (exit 3 for a `Gone` text, else 1).
    Refs {
        /// The `slicefs` binary.
        #[arg(long)]
        bin: PathBuf,
        #[arg(long)]
        store: PathBuf,
        #[arg(long, value_parser = parse_hex)]
        seed: u64,
        #[arg(long)]
        round: u64,
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        model_in: PathBuf,
        /// The name of the branch that the mount writes (the name of the host):
        /// the ref that `pin add --ref` and `root clone` name, and that `root
        /// log` reads before a commit.
        #[arg(long, default_value = "main")]
        main: String,
        /// The PID of the mount daemon; the actor checks it before each command.
        #[arg(long)]
        daemon_pid: u32,
        /// The target of the setup tag (its hex as `root list` prints it), a
        /// hash for `pin add <hash>`.
        #[arg(long)]
        tag_target: String,
    },
    /// Check the refs of an unmounted store against the journal (a journal
    /// that is not there is an empty one) and the model of the actor; print
    /// `refs-check: pass d=<n> s=<n> inflight=<label|-> refs=<n> linked=<n>`.
    RefsCheck {
        /// The `slicefs` binary.
        #[arg(long)]
        bin: PathBuf,
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        model_in: PathBuf,
        #[arg(long)]
        model_out: PathBuf,
        /// The name of the setup tag.
        #[arg(long)]
        tag_name: String,
        /// The first target of the setup tag (its hex as `root list` prints it).
        #[arg(long)]
        tag_target: String,
        /// The name of the branch that the mount writes (the name of the host).
        #[arg(long, default_value = "main")]
        main: String,
        /// A copy of the crashed store, made before the remount: the chain
        /// of main for the commit rule.
        #[arg(long)]
        crashed: Option<PathBuf>,
        /// The log of the mounts of the store (their stderr): the links
        /// `commit=<hash> parent=<hash>` of each commit, for the part of the
        /// chain of main that a GC freed.
        #[arg(long)]
        mount_log: Option<PathBuf>,
    },
    /// Poll DIR (the `ctl/` of a store) every 200 microseconds until a
    /// request of the class WANT runs; print its label and exit 0, or exit 4
    /// at the limit.
    Watch {
        #[arg(long)]
        ctl: PathBuf,
        /// commit, snapshot or any (only a commit goes through `ctl/`).
        #[arg(long)]
        want: String,
        #[arg(long, default_value_t = 20000)]
        limit_ms: u64,
    },
    /// Print the labels of the `<id>.running` files of DIR, one line,
    /// comma-separated (an empty line when none).
    Live {
        #[arg(long)]
        ctl: PathBuf,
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

/// The kill of a round: `time` (at the kill time) or `sight` (on sight of
/// a live ctl request after the kill time), half and half by the seed.
pub fn kill_kind(seed: u64) -> &'static str {
    if splitmix(seed ^ 0x6B69_6C6C_6B69_6E64) & 1 == 0 { "time" } else { "sight" }
}

/// The command class that a kill on sight of round `round` waits for: the
/// sight rounds of a base seed take the classes in turn
/// ([`refs::want_of`]). It depends only on the base seed and the round, so
/// `CRASH_ONLY=R` gives the class of round R of the full run.
pub fn want(base: u64, round: u64) -> &'static str {
    let before = (1..round).filter(|&r| kill_kind(plan(base, r, 3000).0) == "sight").count();
    refs::want_of(before as u64)
}

/// Reads a model file: the model and the BLAKE3 hex of the file bytes.
fn read_model(p: &Path) -> Result<(Model, String), String> {
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    parse_model(&bytes).map_err(|e| format!("{}: {e}", p.display()))
}

fn parse_model(bytes: &[u8]) -> Result<(Model, String), String> {
    let m: Model = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if m.version != 1 {
        return Err(format!("model version {} is not 1", m.version));
    }
    Ok((m, blake3::hash(bytes).to_hex().to_string()))
}

/// The journal and the model of a check; the model must have the hash that
/// the `H` record of the journal names.
fn check_inputs(journal_text: &str, model_bytes: &[u8]) -> Result<(journal::Journal, Model), String> {
    let j = journal::parse(journal_text)?;
    let (m, hash) = parse_model(model_bytes)?;
    if hash != j.model_hash {
        return Err(format!("the model-in hash {hash} is not the model of the journal ({})", j.model_hash));
    }
    Ok((j, m))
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
    let bytes = std::fs::read(model_in).map_err(|e| format!("{}: {e}", model_in.display()))?;
    let (j, m) = check_inputs(&text, &bytes).map_err(|e| format!("{} and {}: {e}", journal.display(), model_in.display()))?;
    let out = check::check(root, &j, &m, mode)?;
    if let Some(n) = journal::cut_note(&j) {
        println!("{n}");
    }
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
                println!("round={round} seed={seed:016x} kill_after_ms={kill} kill={} want={}", kill_kind(seed), want(base_seed, round));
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
        Cmd::Manifest { dir } => check::manifest(&dir).map_err(|e| format!("{}: {e}", dir.display())).map(|lines| {
            for l in lines {
                println!("{l}");
            }
            0
        }),
        Cmd::Refs { bin, store, seed, round, journal, model_in, main, daemon_pid, tag_target } => refs::run_actor(&refs::ActorArgs {
            bin: &bin,
            store: &store,
            seed,
            round,
            journal: &journal,
            model_in: &model_in,
            main: &main,
            daemon_pid,
            tag_target: &tag_target,
        }),
        Cmd::RefsCheck { bin, store, journal, model_in, model_out, tag_name, tag_target, main, crashed, mount_log } => refs::run_check(&refs::CheckArgs {
            bin: &bin,
            store: &store,
            journal: &journal,
            model_in: &model_in,
            model_out: &model_out,
            tag_name: &tag_name,
            tag_target: &tag_target,
            main: &main,
            crashed: crashed.as_deref(),
            mount_log: mount_log.as_deref(),
        }),
        Cmd::Watch { ctl, want, limit_ms } => Ok(match refs::watch(&ctl, &want, std::time::Duration::from_millis(limit_ms)) {
            Some(label) => {
                println!("{label}");
                0
            }
            None => 4,
        }),
        Cmd::Live { ctl } => {
            println!("{}", refs::running_labels(&ctl).join(","));
            Ok(0)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_with_another_hash_than_the_h_record_is_refused() {
        let m = serde_json::to_vec(&Model::empty()).unwrap();
        let hash = blake3::hash(&m).to_hex().to_string();
        let j = format!("H 1 proc=0 seed=0000000000000001 model={hash}\nS 1 create f1\n");
        assert!(check_inputs(&j, &m).is_ok());
        let mut other = m.clone();
        other.push(b'\n');
        assert!(check_inputs(&j, &other).unwrap_err().contains("is not the model of the journal"));
    }

    #[test]
    fn plan_is_seeded_and_in_range() {
        let (s1, k1) = plan(0x1234, 1, 75000);
        assert_eq!(plan(0x1234, 1, 75000), (s1, k1));
        assert_ne!(plan(0x1234, 2, 75000).0, s1);
        for r in 0..1000 {
            let (_, k) = plan(0xABCD, r, 8000);
            assert!((3000..=8000).contains(&k), "{k}");
        }
        assert_eq!(plan(7, 3, 3000).1, 3000);
    }

    /// Half of the rounds kill on sight of a live request (CONTEXT [Kill
    /// during a live request]).
    #[test]
    fn the_sight_rounds_take_the_classes_in_turn() {
        let base = 0x3604_0000_0000_0001;
        let sight: Vec<&str> = (1..=20).filter(|&r| kill_kind(plan(base, r, 75000).0) == "sight").map(|r| want(base, r)).collect();
        assert!(sight.len() >= 5, "{sight:?}");
        for (i, w) in sight.iter().enumerate() {
            assert_eq!(*w, refs::CLASSES[i % refs::CLASSES.len()], "{sight:?}");
        }
        // The seed of a round does not depend on the largest kill time.
        assert_eq!(plan(base, 7, 3000).0, plan(base, 7, 75000).0);
    }

    #[test]
    fn half_of_the_rounds_kill_on_sight() {
        let sight = (0..1000).filter(|&r| kill_kind(plan(0x1234_5678, r, 75000).0) == "sight").count();
        assert!((400..=600).contains(&sight), "{sight}");
    }
}
