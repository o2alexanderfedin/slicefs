//! The command line. Another binary adds its own candidates and worlds with
//! [`run_main`].
//!
//! Exit codes: 0 every check holds; 1 a check does not hold or a call
//! failed; 2 wrong arguments; 3 the candidate does not offer a call.

use crate::config::{Scale, SizeArgs};
use crate::latency::LatencyWorld;
use crate::report::{self, Row, Status};
use crate::workloads::{self, Ctx, Workload};
use crate::{Failure, Run, crash_loop};
use clap::{Parser, ValueEnum};
use lab_facade::{Candidate, CrashModel, ErrorKind, World, WorldSpec};
use lab_world::FaultWorld;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// What a backend gets to make its world.
#[derive(Clone, Debug)]
pub struct WorldArgs {
    /// The crash model. A world on real storage has its own.
    pub model: CrashModel,
    /// The seed of the run.
    pub seed: u64,
    /// Payload bytes go to a temporary file.
    pub payload_on_disk: bool,
    /// The values of `--backend-opt`.
    pub opts: BTreeMap<String, String>,
}

/// Makes the world of one run. A backend on real storage gives the same
/// store for the same arguments each time.
pub type MakeWorld = dyn Fn(&WorldArgs) -> Result<Arc<dyn World>, String>;

/// One backend.
pub struct Backend {
    /// The name on the command line.
    pub name: &'static str,
    /// Makes the world.
    pub make: Box<MakeWorld>,
}

/// The fault world in memory.
pub fn mem_world() -> Backend {
    Backend {
        name: "mem",
        make: Box::new(|a| {
            if let Some(key) = a.opts.keys().next() {
                return Err(format!("the backend mem has no option {key}"));
            }
            let spec = WorldSpec {
                model: a.model,
                payload_on_disk: a.payload_on_disk,
                seed: a.seed,
            };
            let world: Arc<dyn World> = FaultWorld::new(spec, None, None);
            Ok(world)
        }),
    }
}

#[derive(Parser)]
#[command(name = "lab-bench", about = "The bench driver of the storage lab")]
enum Cli {
    /// Runs one workload once and prints its report
    Run(Box<RunArgs>),
}

#[derive(Clone, Copy, ValueEnum)]
enum Model {
    Ack,
    Dirty,
}

#[derive(Clone, Copy, ValueEnum)]
enum Cache {
    Warm,
    Cold,
    Warmup,
}

#[derive(clap::Args)]
struct RunArgs {
    /// The design under test
    #[arg(long)]
    candidate: String,
    /// Where it runs
    #[arg(long)]
    backend: String,
    /// What the backend needs, as key=value
    #[arg(long, value_name = "KEY=VALUE")]
    backend_opt: Vec<String>,
    /// The crash model of a backend in memory
    #[arg(long)]
    model: Model,
    #[arg(long)]
    workload: Workload,
    #[arg(long)]
    scale: Scale,
    /// A tree of files that W1 seeds too
    #[arg(long, value_name = "DIR")]
    tree: Option<PathBuf>,
    /// Extra milliseconds for each blob and ref request
    #[arg(long, value_name = "N", default_value_t = 0)]
    latency_ms: u64,
    /// The number of the run in its cache class
    #[arg(long, default_value_t = 1)]
    seq: u32,
    /// The try of this number
    #[arg(long, default_value_t = 1)]
    attempt: u32,
    /// The cache class. The driver does not drop a cache
    #[arg(long, default_value = "warm")]
    cache: Cache,
    /// Adds a row to this file
    #[arg(long, value_name = "FILE")]
    csv: Option<PathBuf>,
    /// The revision of the code, for the CSV
    #[arg(long, default_value = "")]
    rev: String,
    /// A shell command between the set-up and the measured part, for
    /// example a cache drop
    #[arg(long, value_name = "COMMAND")]
    after_setup: Option<String>,
    /// The payload of a world in memory goes to a temporary file
    #[arg(long)]
    payload_on_disk: bool,
    /// Runs the script of one W5 round and ends. The driver starts itself
    /// with this
    #[arg(long, hide = true, value_name = "N")]
    child_round: Option<u64>,
    #[command(flatten)]
    sizes: SizeArgs,
}

/// Runs the program with these candidates and backends.
pub fn run_main(candidates: Vec<Box<dyn Candidate>>, worlds: Vec<Backend>) -> ExitCode {
    let code = run_from(
        std::env::args_os().collect(),
        &candidates,
        &worlds,
        &mut std::io::stdout(),
    );
    ExitCode::from(code)
}

/// [`run_main`] with the arguments (the first is the program) and the output
/// given. The report goes to `out`, an error to the standard error.
pub fn run_from(
    args: Vec<OsString>,
    candidates: &[Box<dyn Candidate>],
    worlds: &[Backend],
    out: &mut dyn Write,
) -> u8 {
    let Cli::Run(a) = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() { 2 } else { 0 };
        }
    };
    match run(&a, &args, candidates, worlds, out) {
        Ok(status) => status.code(),
        Err(e) => {
            eprintln!("error: {e}");
            2
        }
    }
}

fn usage(why: impl Into<String>) -> Failure {
    Failure::Usage(why.into())
}

/// Finds a name in a list.
fn find<'a, T: ?Sized + 'a>(
    what: &str,
    name: &str,
    list: impl Iterator<Item = (&'a str, &'a T)>,
) -> Run<&'a T> {
    let mut known = Vec::new();
    for (n, t) in list {
        if n == name {
            return Ok(t);
        }
        known.push(n);
    }
    Err(usage(format!(
        "no {what} {name}; there is {}",
        known.join(", ")
    )))
}

/// Runs and reports. An error is a wrong argument.
fn run(
    a: &RunArgs,
    args: &[OsString],
    candidates: &[Box<dyn Candidate>],
    worlds: &[Backend],
    out: &mut dyn Write,
) -> Run<Status> {
    let list = candidates.iter().map(|c| (c.name(), &**c));
    let candidate = find("candidate", &a.candidate, list)?;
    let backend = find("backend", &a.backend, worlds.iter().map(|w| (w.name, w)))?;
    let sizes = a.sizes.sizes(a.scale);
    sizes.check().map_err(usage)?;
    let mut opts = BTreeMap::new();
    for o in &a.backend_opt {
        let (k, v) = o
            .split_once('=')
            .ok_or_else(|| usage(format!("--backend-opt {o} has no =")))?;
        opts.insert(k.to_string(), v.to_string());
    }
    let world = WorldArgs {
        model: match a.model {
            Model::Ack => CrashModel::AckDurable,
            Model::Dirty => CrashModel::DirtyWindow,
        },
        seed: sizes.seed,
        payload_on_disk: a.payload_on_disk,
        opts,
    };
    let latency_on = Arc::new(AtomicBool::new(true));
    let make = || -> Run<Arc<dyn World>> {
        let world = (backend.make)(&world).map_err(Failure::Usage)?;
        Ok(match a.latency_ms {
            0 => world,
            ms => LatencyWorld::switched(world, Duration::from_millis(ms), latency_on.clone()),
        })
    };
    if let Some(round) = a.child_round {
        crash_loop::child(candidate, &make()?, sizes.crash_seed, round, out)?;
        return Ok(Status::Ok);
    }
    // The child of a W5 round is this program with the same arguments.
    let spawn = |round: u64| -> Run<Command> {
        let program = std::env::current_exe().map_err(crate::io("this program"))?;
        let mut c = Command::new(program);
        c.args(&args[1..])
            .arg("--child-round")
            .arg(round.to_string());
        Ok(c)
    };
    let row = row(a, backend);
    if ![&row.log, &row.rev, &row.place]
        .iter()
        .all(|t| report::plain_cell(t))
    {
        return Err(usage("a text for the CSV has a comma or a quote"));
    }
    if let Some(csv) = &a.csv {
        report::check_csv(csv, &row)?;
    }
    let ctx = Ctx {
        candidate,
        make: &make,
        latency_on: latency_on.clone(),
        sizes,
        tree: a.tree.clone(),
        after_setup: a.after_setup.clone(),
        spawn: &spawn,
    };
    let (status, metrics, why) = match workloads::run(&ctx, a.workload) {
        Ok(o) => match o.bad {
            None => (Status::Ok, o.metrics, None),
            Some(why) => (Status::Fail, o.metrics, Some(why)),
        },
        Err(e @ Failure::Usage(_)) => return Err(e),
        Err(Failure::Store(e)) if e.kind == ErrorKind::Unsupported => {
            (Status::Unsupported, Vec::new(), Some(e.to_string()))
        }
        Err(e) => (Status::Fail, Vec::new(), Some(e.to_string())),
    };
    if let Some(why) = why {
        eprintln!("{}: {why}", status.word());
    }
    let mut text = format!(
        "{} {} place={} cache={} seq={}\n",
        row.job, row.log, row.place, row.cache, row.seq
    );
    text.push_str(&report::table(&metrics));
    text.push_str(&format!("status={}\n", status.word()));
    out.write_all(text.as_bytes())
        .map_err(crate::io("the output"))?;
    if let Some(csv) = &a.csv {
        report::append_csv(csv, &row, status, &metrics)?;
    }
    Ok(status)
}

fn row(a: &RunArgs, backend: &Backend) -> Row {
    let model = match a.model {
        Model::Ack => "ack",
        Model::Dirty => "dirty",
    };
    let scale = match a.scale {
        Scale::Smoke => "smoke",
        Scale::Full => "full",
    };
    let tree = if a.tree.is_some() { "yes" } else { "no" };
    Row {
        job: format!("lab-{}", a.workload.name()),
        place: match a.latency_ms {
            0 => backend.name.to_string(),
            ms => format!("{}-{ms}ms", backend.name),
        },
        cache: match a.cache {
            Cache::Warm => "warm",
            Cache::Cold => "cold",
            Cache::Warmup => "warmup",
        },
        seq: a.seq,
        attempt: a.attempt,
        started: report::utc_now(),
        rev: a.rev.clone(),
        log: format!(
            "candidate={} model={model} scale={scale} tree={tree}{}",
            a.candidate,
            a.sizes.changed()
        ),
    }
}
