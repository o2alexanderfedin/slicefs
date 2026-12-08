//! SliceFS binary entry point: the composition root.
//!
//! [`slicefs_cli::run_main`] parses the arguments, builds the one `Config`
//! from the flags, the variables `SLICEFS_*` and the file of `--config`,
//! builds the one `App` with [`slicefs_cli::default_app`], and runs the
//! command. A program that embeds SliceFS calls `run_main` with its own `App`.

fn main() {
    slicefs_cli::run_main(slicefs_cli::default_app);
}
