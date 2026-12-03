//! One row, in a process of its own.

use crate::worlds::{Place, lab};
use lab_conformance::{Outcome, Scale, all};
use lab_facade::CrashModel;

/// The start of the line that has the result.
pub(crate) const MARK: &str = "LAB-MATRIX-RESULT ";

/// What a row runs.
#[derive(Clone, Debug)]
pub struct Cell {
    pub candidate: String,
    pub place: Place,
    pub property: String,
    pub model: CrashModel,
    /// `Scale::Full`.
    pub full: bool,
}

pub(crate) fn model_name(m: CrashModel) -> &'static str {
    match m {
        CrashModel::DirtyWindow => "DirtyWindow",
        CrashModel::AckDurable => "AckDurable",
    }
}

/// The word of an outcome and its reason.
pub(crate) fn parts(o: &Outcome) -> (&'static str, &str) {
    match o {
        Outcome::Pass => ("Pass", ""),
        Outcome::Fail(why) => ("Fail", why),
        Outcome::NotRun(why) => ("NotRun", why),
    }
}

fn say(o: &Outcome) {
    let (word, why) = parts(o);
    // A property can print text with no line end.
    println!("\n{MARK}{word} {}", why.replace('\n', " / "));
}

fn no_world(why: String) -> ! {
    say(&Outcome::NotRun(format!("no world: {why}")));
    std::process::exit(0);
}

/// Runs the row and prints its result.
pub fn run_cell(c: &Cell) -> Result<(), String> {
    let scale = match c.full {
        true => Scale::Full,
        false => Scale::Small,
    };
    let lab = lab(c.place, &c.candidate, scale, no_world)
        .ok_or_else(|| format!("no candidate {}", c.candidate))?;
    let p = all()
        .into_iter()
        .find(|p| p.name == c.property)
        .ok_or_else(|| format!("no property {}", c.property))?;
    if !lab.models(&p).contains(&c.model) {
        return Err(format!("{} does not run under {:?}", c.property, c.model));
    }
    say(&(p.run)(&lab, c.model));
    Ok(())
}

/// The result in the output of a row.
pub(crate) fn result_of(out: &str) -> Option<Outcome> {
    let line = out.lines().rev().find_map(|l| l.strip_prefix(MARK))?;
    let (word, why) = line.split_once(' ')?;
    match word {
        "Pass" => Some(Outcome::Pass),
        "Fail" => Some(Outcome::Fail(why.into())),
        "NotRun" => Some(Outcome::NotRun(why.into())),
        _ => None,
    }
}
