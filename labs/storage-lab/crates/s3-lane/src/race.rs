//! The create-if-absent race: many threads create one key at the same time.
//!
//! A server passes a round if exactly one thread stores its body, every other
//! thread gets 412 or 409, and the stored object is the body of the winner.

use std::fmt;
use std::io::{Error, ErrorKind, Read, Result as IoResult, Write};
use std::sync::Barrier;

use crate::{LaneError, PutOutcome, S3Lane};

/// Size of one race.
#[derive(Clone, Copy, Debug)]
pub struct RaceConfig {
    pub rounds: u64,
    pub threads: u64,
    pub body_len: u64,
}

/// How a correct race ended. The losers are counted by status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RaceReport {
    pub rounds: u64,
    pub lost_412: u64,
    pub lost_409: u64,
}

/// Why a round did not pass.
#[derive(Debug)]
pub enum RoundFault {
    NoWinner,
    /// The numbers of the threads that were told that they won.
    ManyWinners(Vec<usize>),
    /// A thread got no clear answer, so the round proves nothing.
    Unclear {
        thread: usize,
        error: LaneError,
    },
}

/// The one winner of a round, as `(thread, etag)`. It is an error if there is
/// not exactly one winner, or if any thread got no clear answer.
pub fn check_round(
    outcomes: Vec<Result<PutOutcome, LaneError>>,
) -> Result<(usize, String), RoundFault> {
    let mut winners = Vec::new();
    let mut unclear = None;
    for (thread, outcome) in outcomes.into_iter().enumerate() {
        match outcome {
            Ok(PutOutcome::Stored { etag }) => winners.push((thread, etag)),
            Ok(PutOutcome::PreconditionFailed | PutOutcome::Conflict) => {}
            Err(error) => {
                unclear.get_or_insert(RoundFault::Unclear { thread, error });
            }
        }
    }
    // Two winners is a fact, also when another thread got no clear answer.
    if winners.len() > 1 {
        return Err(RoundFault::ManyWinners(
            winners.into_iter().map(|w| w.0).collect(),
        ));
    }
    match (unclear, winners.pop()) {
        (Some(fault), _) => Err(fault),
        (None, Some(winner)) => Ok(winner),
        (None, None) => Err(RoundFault::NoWinner),
    }
}

/// A failed race: which key, and what went wrong.
#[derive(Debug)]
pub struct RaceFault {
    pub key: String,
    pub what: String,
}

impl fmt::Display for RaceFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "key {}: {}", self.key, self.what)
    }
}

/// Runs all rounds and stops at the first bad one. Keys start with `prefix`,
/// which must be new. A good round deletes its object.
pub fn run_race(lane: &S3Lane, prefix: &str, cfg: RaceConfig) -> Result<RaceReport, RaceFault> {
    let fault = |key: &str, what: String| RaceFault {
        key: key.into(),
        what,
    };
    if cfg.rounds == 0 || cfg.threads < 2 || cfg.body_len < 8 {
        return Err(fault(prefix, format!("{cfg:?} is not a race")));
    }
    let mut report = RaceReport::default();
    for round in 0..cfg.rounds {
        let key = format!("{prefix}/{round:06}");
        let seed = |thread: u64| (round << 16) | thread;
        let start = Barrier::new(cfg.threads as usize);
        let outcomes: Vec<_> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..cfg.threads)
                .map(|t| {
                    let (key, start) = (&key, &start);
                    s.spawn(move || {
                        let mut body = Pattern::new(seed(t));
                        start.wait();
                        lane.create(key, cfg.body_len, &mut body)
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });

        let count = |want| outcomes.iter().flatten().filter(|o| **o == want).count() as u64;
        let lost_412 = count(PutOutcome::PreconditionFailed);
        let lost_409 = count(PutOutcome::Conflict);
        let (winner, etag) =
            check_round(outcomes).map_err(|e| fault(&key, format!("round {round}: {e:?}")))?;
        check_stored(lane, &key, &etag, seed(winner as u64), cfg.body_len)
            .map_err(|e| fault(&key, format!("round {round}, winner {winner}: {e}")))?;
        lane.delete(&key).map_err(|e| fault(&key, e.to_string()))?;

        report.rounds += 1;
        report.lost_412 += lost_412;
        report.lost_409 += lost_409;
    }
    Ok(report)
}

/// The stored object must have the ETag, the length and the bytes of the winner.
fn check_stored(
    lane: &S3Lane,
    key: &str,
    etag: &str,
    seed: u64,
    len: u64,
) -> Result<(), LaneError> {
    let mut check = PatternCheck::new(seed);
    let got = lane.get_range(key, 0, len, &mut check)?;
    if got.etag != etag || got.bytes != len || got.object_len != len {
        return Err(LaneError::Input(format!(
            "stored object is {got:?}, but the winner wrote {len} bytes with ETag {etag}"
        )));
    }
    Ok(())
}

/// Endless bytes that depend on the seed and on the place, so a mix of two
/// bodies or a shifted body is seen.
pub struct Pattern {
    seed: u64,
    at: u64,
}

impl Pattern {
    pub fn new(seed: u64) -> Self {
        Self { seed, at: 0 }
    }

    /// SplitMix64 of the seed and the word number.
    fn word(&self, n: u64) -> [u8; 8] {
        let mut z = ((self.seed << 32) ^ n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)).to_le_bytes()
    }
}

impl Read for Pattern {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        let mut done = 0;
        while done < buf.len() {
            let word = self.word(self.at / 8);
            let part = &word[(self.at % 8) as usize..];
            let n = part.len().min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&part[..n]);
            done += n;
            self.at += n as u64;
        }
        Ok(done)
    }
}

/// A sink that fails at the first byte that differs from the pattern.
pub struct PatternCheck(Pattern);

impl PatternCheck {
    pub fn new(seed: u64) -> Self {
        Self(Pattern::new(seed))
    }
}

impl Write for PatternCheck {
    fn write(&mut self, buf: &[u8]) -> IoResult<usize> {
        let at = self.0.at;
        let mut want = vec![0u8; buf.len().min(crate::CHUNK)];
        self.0.read_exact(&mut want)?;
        match want.iter().zip(buf).position(|(a, b)| a != b) {
            Some(n) => Err(Error::new(
                ErrorKind::InvalidData,
                format!("wrong byte at {}", at + n as u64),
            )),
            None => Ok(want.len()),
        }
    }

    fn flush(&mut self) -> IoResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn won(etag: &str) -> Result<PutOutcome, LaneError> {
        Ok(PutOutcome::Stored { etag: etag.into() })
    }
    fn lost() -> Result<PutOutcome, LaneError> {
        Ok(PutOutcome::PreconditionFailed)
    }
    fn conflict() -> Result<PutOutcome, LaneError> {
        Ok(PutOutcome::Conflict)
    }
    fn status(code: u16) -> Result<PutOutcome, LaneError> {
        Err(LaneError::Status {
            code,
            detail: String::new(),
        })
    }

    #[test]
    fn one_winner_passes() {
        let (thread, etag) = check_round(vec![lost(), conflict(), won("e"), lost()]).unwrap();
        assert_eq!((thread, etag.as_str()), (2, "e"));
    }

    #[test]
    fn zero_winners_fail() {
        for round in [vec![lost(), conflict(), lost()], vec![]] {
            assert!(matches!(check_round(round), Err(RoundFault::NoWinner)));
        }
    }

    #[test]
    fn two_winners_fail() {
        match check_round(vec![won("a"), lost(), won("b")]) {
            Err(RoundFault::ManyWinners(w)) => assert_eq!(w, [0, 2]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_unclear_answer_is_not_a_loser() {
        for code in [400, 404, 500, 503] {
            assert!(matches!(
                check_round(vec![won("a"), lost(), status(code)]),
                Err(RoundFault::Unclear { thread: 2, .. })
            ));
        }
        assert!(matches!(
            check_round(vec![won("a"), Err(LaneError::Transport("reset".into()))]),
            Err(RoundFault::Unclear { thread: 1, .. })
        ));
        // An unclear answer does not hide two winners.
        assert!(matches!(
            check_round(vec![status(500), won("a"), won("b")]),
            Err(RoundFault::ManyWinners(_))
        ));
    }

    #[test]
    fn pattern_check_sees_the_wrong_body() {
        let body = |seed, len| {
            let mut v = vec![0u8; len];
            Pattern::new(seed).read_exact(&mut v).unwrap();
            v
        };
        let a = body(1, 200_000);
        PatternCheck::new(1).write_all(&a).unwrap();
        PatternCheck::new(2).write_all(&a).unwrap_err();
        // The head of one body and the tail of another.
        let mut mix = a[..150_000].to_vec();
        mix.extend(&body(2, 200_000)[150_000..]);
        PatternCheck::new(1).write_all(&mix).unwrap_err();
        // The same pattern, read in pieces of odd size.
        let mut check = PatternCheck::new(1);
        for piece in a.chunks(777) {
            check.write_all(piece).unwrap();
        }
    }
}
