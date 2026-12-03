//! The bench driver with the stub on the world in memory.

use lab_bench::cli;
use std::process::ExitCode;

fn main() -> ExitCode {
    cli::run_main(
        vec![Box::new(lab_stub::Stub::default())],
        vec![cli::mem_world()],
    )
}
