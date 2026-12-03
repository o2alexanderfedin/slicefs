//! The table and the CSV row of a run. `scripts/baseline/tolerance.py` reads
//! the CSV, so the columns and the name rule are the ones of that script. A
//! test compares them with the text of the script.

use crate::{Failure, Run, io};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// The first columns of the CSV.
pub const FIXED_COLUMNS: [&str; 18] = [
    "job",
    "place",
    "cache",
    "seq",
    "attempt",
    "started_utc",
    "rev",
    "product_code",
    "bin_sha256",
    "host_load1_before",
    "host_load1_after",
    "vm_load1_before",
    "vm_load1_after",
    "foreign_before",
    "foreign_after",
    "driver_status",
    "rc",
    "log",
];

/// The last part of a metric name.
const SUFFIXES: [&str; 8] = ["count", "bytes", "mb", "pct", "per_s", "s", "ns", "info"];

/// One number of the report.
#[derive(Clone, Debug)]
pub struct Metric {
    /// The name, by the rule of tolerance.py.
    pub name: String,
    /// The value.
    pub value: f64,
}

impl Metric {
    /// A metric.
    pub fn new(name: impl Into<String>, value: f64) -> Metric {
        Metric {
            name: name.into(),
            value,
        }
    }

    /// Times have 6 digits after the point. A number that is whole has none.
    fn text(&self) -> String {
        if matches!(group(&self.name), "cpu" | "wall") {
            format!("{:.6}", self.value)
        } else {
            format!("{}", self.value)
        }
    }
}

/// The name rule of tolerance.py.
pub fn valid_name(name: &str) -> bool {
    let front = SUFFIXES
        .iter()
        .find_map(|s| name.strip_suffix(s)?.strip_suffix('_'));
    front.is_some_and(|f| {
        f.starts_with(|c: char| c.is_ascii_lowercase())
            && f.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

/// The group of a name, as tolerance.py gives it.
fn group(name: &str) -> &'static str {
    if name.ends_with("_info") {
        "info"
    } else if name.contains("cpu") {
        "cpu"
    } else if ["_count", "_bytes", "_mb", "_pct"]
        .iter()
        .any(|s| name.ends_with(s))
    {
        "count"
    } else {
        "wall"
    }
}

/// The table: counts, then CPU time, then wall time, then other facts.
pub fn table(metrics: &[Metric]) -> String {
    let wide = metrics.iter().map(|m| m.name.len()).max().unwrap_or(0);
    let mut out = String::new();
    for g in ["count", "cpu", "wall", "info"] {
        for m in metrics.iter().filter(|m| group(&m.name) == g) {
            out.push_str(&format!("{:wide$}  {}\n", m.name, m.text()));
        }
    }
    out
}

/// The end of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Every check holds.
    Ok,
    /// A check does not hold or a call failed.
    Fail,
    /// The candidate does not offer a call that the workload needs.
    Unsupported,
}

impl Status {
    /// The word of the report.
    pub fn word(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Fail => "fail",
            Status::Unsupported => "unsupported",
        }
    }

    /// The exit code. 2 is for wrong arguments.
    pub fn code(self) -> u8 {
        match self {
            Status::Ok => 0,
            Status::Fail => 1,
            Status::Unsupported => 3,
        }
    }
}

/// The facts of a row that are not metrics.
#[derive(Clone, Debug)]
pub struct Row {
    /// `lab-<workload>`.
    pub job: String,
    /// The backend with its latency.
    pub place: String,
    /// warm, cold or warmup.
    pub cache: &'static str,
    /// The number of the run.
    pub seq: u32,
    /// The try of this number.
    pub attempt: u32,
    /// The start, by `utc`.
    pub started: String,
    /// The revision of the code.
    pub rev: String,
    /// What was run. Every row of a file has the same text here.
    pub log: String,
}

impl Row {
    /// The fixed columns. What the driver does not know stays empty.
    fn cells(&self, status: Status) -> [String; FIXED_COLUMNS.len()] {
        FIXED_COLUMNS.map(|name| match name {
            "job" => self.job.clone(),
            "place" => self.place.clone(),
            "cache" => self.cache.to_string(),
            "seq" => self.seq.to_string(),
            "attempt" => self.attempt.to_string(),
            "started_utc" => self.started.clone(),
            "rev" => self.rev.clone(),
            "driver_status" => status.word().to_string(),
            "rc" => status.code().to_string(),
            "log" => self.log.clone(),
            _ => String::new(),
        })
    }
}

/// True when a text needs no quotes in a CSV cell.
pub fn plain_cell(text: &str) -> bool {
    !text.contains([',', '"', '\n', '\r'])
}

/// Says if a row of this run fits into the file, before the run starts. A
/// file holds one kind of run: tolerance.py matches rows only by job and
/// place, so another candidate or size in the file would not be seen.
pub fn check_csv(path: &Path, row: &Row) -> Run<()> {
    let Some((_, first)) = head_of(path)? else {
        return Ok(());
    };
    let at = FIXED_COLUMNS.len() - 1;
    match first.as_deref().map(|l| l.split(',').nth(at)) {
        None => Ok(()),
        Some(Some(log)) if log == row.log => Ok(()),
        Some(log) => Err(Failure::Usage(format!(
            "the rows of the CSV file are of another run: {:?}, not {:?}",
            log.unwrap_or(""),
            row.log
        ))),
    }
}

/// Adds a row. A run that ended early has no metrics: their cells stay
/// empty, and it does not start a new file.
pub fn append_csv(path: &Path, row: &Row, status: Status, metrics: &[Metric]) -> Run<()> {
    let names = metrics.iter().map(|m| m.name.as_str());
    let header: Vec<&str> = FIXED_COLUMNS.iter().copied().chain(names).collect();
    let header = header.join(",");
    let mut cells = row.cells(status).to_vec();
    cells.extend(metrics.iter().map(Metric::text));
    let mut text = String::new();
    match head_of(path)? {
        Some((old, _)) if old == header => {}
        Some((old, _)) if metrics.is_empty() => {
            cells.resize(old.split(',').count(), String::new());
        }
        Some(_) => {
            return Err(Failure::Usage(
                "the CSV file has other columns than this run".into(),
            ));
        }
        None if metrics.is_empty() => return Ok(()),
        None => text = format!("{header}\n"),
    }
    text.push_str(&cells.join(","));
    text.push('\n');
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(io("the CSV file"))?;
    f.write_all(text.as_bytes()).map_err(io("the CSV file"))
}

/// The header and the first row of a file, or `None` when there is no file
/// or no text in it.
fn head_of(path: &Path) -> Run<Option<(String, Option<String>)>> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io("the CSV file")(e)),
    };
    let mut lines = BufReader::new(file).lines();
    let mut next = || lines.next().transpose().map_err(io("the CSV file"));
    match next()? {
        None => Ok(None),
        Some(header) => Ok(Some((header, next()?))),
    }
}

/// The time now as tolerance.py reads it.
pub fn utc_now() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    utc(now.map_or(0, |d| d.as_secs()))
}

/// Seconds since 1970 as a date and a time.
fn utc(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Years start in March here, so the leap day is the last day.
    let days = days + 719_468;
    let era = days / 146_097;
    let doe = days % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest / 60 % 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of the script that reads the CSV.
    fn script() -> String {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../scripts/baseline/tolerance.py"
        );
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn the_columns_are_those_of_the_script() {
        let script = script();
        let list = script.split("FIXED_COLUMNS = [").nth(1).unwrap();
        let list = list.split(']').next().unwrap();
        let names: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
        assert_eq!(names, FIXED_COLUMNS);
    }

    #[test]
    fn the_name_rule_is_that_of_the_script() {
        let rule = format!(
            "METRIC_RE = re.compile(r\"^[a-z][a-z0-9_]*_({})$\")",
            SUFFIXES.join("|")
        );
        assert!(script().contains(&rule));
        for good in ["wall_s", "a_info", "x1_y_per_s", "req_put_count"] {
            assert!(valid_name(good), "{good}");
        }
        for bad in ["wall", "_s", "s", "Wall_s", "1a_s", "a.b_count", "a_"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn counts_come_before_cpu_and_cpu_before_wall() {
        let names = ["wall_s", "a_info", "cpu_s", "x_count", "read_bytes"];
        let text = table(&names.map(|n| Metric::new(n, 1.0)));
        let order: Vec<&str> = text.lines().map(|l| l.split(' ').next().unwrap()).collect();
        assert_eq!(
            order,
            ["x_count", "read_bytes", "cpu_s", "wall_s", "a_info"]
        );
    }

    #[test]
    fn a_time_has_the_form_of_the_script() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc(1_796_288_523), "2026-12-03T09:02:03Z");
    }
}
