//! `lab-matrix run` gives the table. `lab-matrix cell` is one row of it.
//!
//! `run` ends with 0 only when every row is Pass, with 1 when one is not, and
//! with 2 when the plan is wrong.

use clap::{Args, Parser, Subcommand, ValueEnum};
use lab_conformance::Outcome;
use lab_facade::CrashModel;
use lab_matrix::{Cell, Place, Plan, WRONG_CELL, run, run_cell, table};
use std::process::ExitCode;
use std::time::Duration;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    what: What,
}

#[derive(Subcommand)]
enum What {
    /// Runs candidates on one place and prints the table.
    Run(RunArgs),
    /// Runs one row. `run` starts it.
    #[command(hide = true)]
    Cell(CellArgs),
}

#[derive(Args)]
struct RunArgs {
    #[arg(long)]
    place: Place,
    /// A candidate to run. Can be given again. None: all.
    #[arg(long)]
    candidate: Vec<String>,
    /// A property to run. Can be given again. None: all of the place.
    #[arg(long)]
    property: Vec<String>,
    /// The full scale.
    #[arg(long)]
    full: bool,
    /// The seconds that each candidate has.
    #[arg(long, default_value_t = 300)]
    limit_s: u64,
    /// The rows that run at the same time.
    #[arg(long, default_value_t = 1)]
    jobs: usize,
}

#[derive(Clone, Copy, ValueEnum)]
enum Model {
    #[value(name = "DirtyWindow")]
    DirtyWindow,
    #[value(name = "AckDurable")]
    AckDurable,
}

#[derive(Args)]
struct CellArgs {
    #[arg(long)]
    place: Place,
    #[arg(long)]
    candidate: String,
    #[arg(long)]
    property: String,
    #[arg(long)]
    model: Model,
    #[arg(long)]
    full: bool,
}

fn run_plan(a: RunArgs) -> Result<bool, String> {
    let plan = Plan {
        place: a.place,
        candidates: a.candidate,
        properties: a.property,
        full: a.full,
        limit: Duration::from_secs(a.limit_s),
        jobs: a.jobs,
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let rows = run(&plan, &exe)?;
    println!("{}", table(&rows));
    Ok(rows.iter().all(|r| r.outcome == Outcome::Pass))
}

fn run_one(a: CellArgs) -> Result<bool, String> {
    run_cell(&Cell {
        candidate: a.candidate,
        place: a.place,
        property: a.property,
        model: match a.model {
            Model::DirtyWindow => CrashModel::DirtyWindow,
            Model::AckDurable => CrashModel::AckDurable,
        },
        full: a.full,
    })
    .map(|()| true)
}

fn main() -> ExitCode {
    let got = match Cli::parse().what {
        What::Run(a) => run_plan(a),
        What::Cell(a) => run_one(a),
    };
    match got {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(WRONG_CELL)
        }
    }
}
