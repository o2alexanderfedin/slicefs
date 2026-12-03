//! The bench driver on a real directory.

use lab_bench::cli;
use std::process::ExitCode;

fn main() -> ExitCode {
    cli::run_main(
        vec![Box::new(lab_stub::Stub::default())],
        vec![lab_local_world::local_backend()],
    )
}
