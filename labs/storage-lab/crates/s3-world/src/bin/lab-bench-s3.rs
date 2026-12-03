//! The bench driver with the S3 world added.

use lab_bench::cli;
use std::process::ExitCode;

fn main() -> ExitCode {
    cli::run_main(
        vec![Box::new(lab_stub::Stub::default())],
        vec![cli::mem_world(), lab_s3_world::s3_backend()],
    )
}
