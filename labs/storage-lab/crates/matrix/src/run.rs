//! The table: which rows there are, and what each one gave.

use crate::CANDIDATES;
use crate::cell::{Cell, model_name, parts, result_of};
use crate::worlds::{Place, s3_target};
use clap::ValueEnum;
use lab_conformance::{Outcome, all};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// The exit code of a row that the runner asked for in a wrong way.
pub const WRONG_CELL: u8 = 2;

/// What to run.
#[derive(Clone, Debug)]
pub struct Plan {
    pub place: Place,
    /// The candidates to run. Empty: all.
    pub candidates: Vec<String>,
    /// The properties to run. Empty: all that the place has.
    pub properties: Vec<String>,
    /// `Scale::Full`.
    pub full: bool,
    /// The time of one candidate.
    pub limit: Duration,
    /// How many rows run at the same time.
    pub jobs: usize,
}

/// One row of the table.
#[derive(Clone, Debug)]
pub struct Row {
    pub cell: Cell,
    pub outcome: Outcome,
}

impl Row {
    /// The row with no reason.
    pub fn key(&self) -> String {
        let c = &self.cell;
        format!(
            "{} | {} | {} | {} | {}",
            c.candidate,
            c.place.name(),
            c.property,
            model_name(c.model),
            parts(&self.outcome).0
        )
    }

    fn line(&self) -> String {
        let why = parts(&self.outcome).1.replace('|', "/");
        format!("| {} | {why} |", self.key())
    }
}

/// The table in Markdown, with a count below it.
pub fn table(rows: &[Row]) -> String {
    let mut out = "| Candidate | Backend | Property | Model | Result | Reason |\n".to_string();
    out += "|---|---|---|---|---|---|\n";
    for r in rows {
        out += &r.line();
        out.push('\n');
    }
    let count = |word| rows.iter().filter(|r| parts(&r.outcome).0 == word).count();
    out += &format!(
        "\n{} rows: {} Pass, {} Fail, {} NotRun\n",
        rows.len(),
        count("Pass"),
        count("Fail"),
        count("NotRun")
    );
    out
}

/// A name that does not exist must not give an empty run.
fn known(asked: &[String], names: &[&str]) -> Result<(), String> {
    match asked.iter().find(|a| !names.contains(&a.as_str())) {
        Some(a) => Err(format!("{a} is not one of {names:?}")),
        None => Ok(()),
    }
}

/// Runs the plan. `exe` is the program of this crate. Every row of every
/// candidate is in the result. The ones that the plan does not ask for are
/// NotRun.
pub fn run(plan: &Plan, exe: &Path) -> Result<Vec<Row>, String> {
    let here: Vec<_> = all()
        .into_iter()
        .filter(|p| p.backends.contains(&plan.place.backend()))
        .collect();
    known(&plan.candidates, &CANDIDATES)?;
    known(
        &plan.properties,
        &here.iter().map(|p| p.name).collect::<Vec<_>>(),
    )?;
    if plan.place == Place::S3 {
        s3_target()?;
    }
    let mut rows = Vec::new();
    for name in CANDIDATES {
        let cells = here.iter().flat_map(|p| {
            plan.place.models(p).into_iter().map(|model| Cell {
                candidate: name.into(),
                place: plan.place,
                property: p.name.into(),
                model,
                full: plan.full,
            })
        });
        rows.extend(one_candidate(plan, exe, &cells.collect::<Vec<_>>()));
    }
    Ok(rows)
}

/// Start the costly independent LocalFs rows first when workers can overlap.
/// Each row has its own temporary directory and subprocess; this changes only
/// execution order, not the candidate deadline, cases or report order.
fn work_order(cells: &[Cell], jobs: usize) -> Vec<usize> {
    let mut order: Vec<_> = (0..cells.len()).collect();
    if jobs > 1
        && matches!(
            cells.first().map(|cell| cell.place),
            Some(Place::Local | Place::LocalNoSync)
        )
    {
        order.sort_by_key(|&i| match cells[i].property.as_str() {
            "old_writer" => 0,
            "two_openers" => 1,
            "calls_at_once" => 2,
            "epoch_replay" => 3,
            "stale_reads" => 4,
            _ => 5,
        });
    }
    order
}

fn one_candidate(plan: &Plan, exe: &Path, cells: &[Cell]) -> Vec<Row> {
    let end = Instant::now() + plan.limit;
    let next = AtomicUsize::new(0);
    let order = work_order(cells, plan.jobs);
    let done: Vec<Mutex<Option<Row>>> = cells.iter().map(|_| Mutex::new(None)).collect();
    let work = || {
        loop {
            let slot = next.fetch_add(1, Ordering::SeqCst);
            let Some(&i) = order.get(slot) else { return };
            let cell = &cells[i];
            let row = Row {
                cell: cell.clone(),
                outcome: one_row(plan, exe, cell, end),
            };
            *done[i].lock().unwrap() = Some(row);
        }
    };
    thread::scope(|s| {
        for _ in 0..plan.jobs.max(1) {
            s.spawn(work);
        }
    });
    done.into_iter()
        .map(|r| r.into_inner().unwrap().expect("each cell has a row"))
        .collect()
}

fn one_row(plan: &Plan, exe: &Path, cell: &Cell, end: Instant) -> Outcome {
    let asked = |list: &[String], name| list.is_empty() || list.contains(name);
    if !asked(&plan.candidates, &cell.candidate) || !asked(&plan.properties, &cell.property) {
        return Outcome::NotRun("not asked for in this run".into());
    }
    if Instant::now() >= end {
        return Outcome::NotRun("not started: the time of the candidate was over".into());
    }
    let start = Instant::now();
    let outcome = process(cell, exe, end);
    eprintln!(
        "LAB-MATRIX-TIMING candidate={} backend={} property={} model={} elapsed_ms={}",
        cell.candidate,
        cell.place.name(),
        cell.property,
        model_name(cell.model),
        start.elapsed().as_millis()
    );
    // So a run that is stopped from outside still shows what it had.
    let row = Row {
        cell: cell.clone(),
        outcome: outcome.clone(),
    };
    eprintln!("{}", row.line());
    outcome
}

/// Runs one row in a new process.
fn process(cell: &Cell, exe: &Path, end: Instant) -> Outcome {
    match try_process(cell, exe, end) {
        Ok(o) => o,
        Err(e) => Outcome::NotRun(format!("runner: {e}")),
    }
}

fn try_process(cell: &Cell, exe: &Path, end: Instant) -> std::io::Result<Outcome> {
    // The worlds of the row are in it, so they go also when the row is killed.
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("output");
    let out = File::create(&path)?;
    let place = cell.place.to_possible_value().expect("no place is hidden");
    let mut child = Command::new(exe)
        .arg("cell")
        .args(["--candidate", &cell.candidate])
        .args(["--property", &cell.property])
        .args(["--model", model_name(cell.model)])
        .args(["--place", place.get_name()])
        .args(cell.full.then_some("--full"))
        .env("TMPDIR", dir.path())
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .spawn()?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= end {
            child.kill()?;
            child.wait()?;
            // The row directory is deleted on return. Keep a bounded tail
            // of diagnostics even when the row did not produce a result.
            match output_tail(&path) {
                Ok(tail) => eprintln!(
                    "LAB-MATRIX-TIMEOUT candidate={} property={} partial output:\n{tail}",
                    cell.candidate, cell.property
                ),
                Err(e) => eprintln!("LAB-MATRIX-TIMEOUT could not read partial output: {e}"),
            }
            let why = "stopped: the time of the candidate was over before the property ended";
            return Ok(Outcome::NotRun(why.into()));
        }
        thread::sleep(Duration::from_millis(20));
    };
    let text = fs::read(&path)?;
    let text = String::from_utf8_lossy(&text);
    Ok(match result_of(&text) {
        Some(o) if status.success() => o,
        _ => no_result(status.code(), &status.to_string(), &text),
    })
}

/// Read at most 16 KiB of partial row output; do not load the entire log.
fn output_tail(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let max = 16 * 1024;
    file.seek(SeekFrom::Start(len.saturating_sub(max)))?;
    let mut tail = Vec::new();
    file.take(max).read_to_end(&mut tail)?;
    Ok(String::from_utf8_lossy(&tail).into_owned())
}

/// A process that ended with no result.
fn no_result(code: Option<i32>, status: &str, text: &str) -> Outcome {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let panic = lines.iter().position(|l| l.contains("panicked at"));
    let from = panic.unwrap_or(lines.len().saturating_sub(3));
    let tail = lines[from..lines.len().min(from + 3)].join(" / ");
    if code == Some(WRONG_CELL.into()) {
        return Outcome::NotRun(format!("runner: {tail}"));
    }
    Outcome::Fail(format!("no result, {status}: {tail}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_facade::CrashModel;

    #[test]
    fn local_workers_start_expensive_rows_first_without_omitting_any() {
        let cells: Vec<_> = [
            "round_trip_dedup",
            "calls_at_once",
            "fencing",
            "old_writer",
            "two_openers",
            "stale_reads",
            "epoch_replay",
        ]
        .into_iter()
        .map(|property| Cell {
            candidate: "proto-a".into(),
            place: Place::Local,
            property: property.into(),
            model: CrashModel::DirtyWindow,
            full: false,
        })
        .collect();
        let ordered = vec![3, 4, 1, 6, 5, 0, 2];
        assert_eq!(work_order(&cells, 2), ordered);
        assert_eq!(work_order(&cells, 1), (0..cells.len()).collect::<Vec<_>>());
        let no_sync: Vec<_> = cells
            .iter()
            .cloned()
            .map(|mut cell| {
                cell.place = Place::LocalNoSync;
                cell
            })
            .collect();
        assert_eq!(work_order(&no_sync, 4), ordered);
        let fault: Vec<_> = cells
            .into_iter()
            .map(|mut cell| {
                cell.place = Place::Fault;
                cell
            })
            .collect();
        assert_eq!(work_order(&fault, 4), (0..fault.len()).collect::<Vec<_>>());
    }

    #[test]
    fn a_process_with_no_result_is_a_fail_and_a_wrong_cell_is_not_run() {
        let panic = "x\nthread 'main' panicked at a.rs:1:2:\nwhy\nnote: more\nlast";
        let Outcome::Fail(why) = no_result(Some(101), "exit 101", panic) else {
            panic!("not a Fail");
        };
        assert!(why.contains("exit 101") && why.contains("/ why /"), "{why}");
        let got = no_result(Some(WRONG_CELL.into()), "exit 2", "no property x");
        assert_eq!(got, Outcome::NotRun("runner: no property x".into()));
    }

    #[test]
    fn timeout_output_tail_is_bounded_and_keeps_last_progress() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output");
        let mut data = vec![b'x'; 32 * 1024];
        data.extend_from_slice(b"\nLAB-OLD-WRITER last progress\n");
        fs::write(&path, data).unwrap();
        let tail = output_tail(&path).unwrap();
        assert_eq!(tail.len(), 16 * 1024);
        assert!(tail.ends_with("LAB-OLD-WRITER last progress\n"));
    }

    #[test]
    fn the_last_result_line_counts() {
        let got = result_of("a\nLAB-MATRIX-RESULT Fail one\nLAB-MATRIX-RESULT NotRun two x\n");
        assert_eq!(got, Some(Outcome::NotRun("two x".into())));
        assert_eq!(result_of("LAB-MATRIX-RESULT Pass \n"), Some(Outcome::Pass));
        assert_eq!(result_of("Pass"), None);
    }

    #[test]
    fn a_table_never_counts_not_run_as_pass() {
        let row = |outcome| Row {
            cell: Cell {
                candidate: "proto-a".into(),
                place: Place::S3,
                property: "fencing".into(),
                model: CrashModel::AckDurable,
                full: false,
            },
            outcome,
        };
        let rows = [
            row(Outcome::Pass),
            row(Outcome::NotRun("a|b".into())),
            row(Outcome::Fail("c".into())),
        ];
        let t = table(&rows);
        assert!(t.ends_with("3 rows: 1 Pass, 1 Fail, 1 NotRun\n"), "{t}");
        assert!(t.contains("| proto-a | S3 | fencing | AckDurable | NotRun | a/b |"));
    }
}
