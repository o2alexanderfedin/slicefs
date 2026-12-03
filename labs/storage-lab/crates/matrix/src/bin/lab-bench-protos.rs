//! The bench driver on a real directory and on S3, with the three prototypes.

use lab_bench::cli;
use std::process::ExitCode;

fn main() -> ExitCode {
    cli::run_main(
        lab_matrix::CANDIDATES
            .iter()
            .filter_map(|name| lab_matrix::candidate(name))
            .collect(),
        vec![
            lab_local_world::local_backend(),
            lab_s3_world::s3_backend(),
        ],
    )
}
