//! SliceFS binary entry point: the composition root.
//!
//! [`slicefs_cli::run_main`] parses the arguments, builds the one `Config`
//! from the flags, the variables `SLICEFS_*` and the file of `--config`,
//! builds the one `App` with [`slicefs_cli::default_app`], and runs the
//! command. A program that embeds SliceFS calls `run_main` with its own `App`.

/// On macOS, a block above the largest read buffer class is its own mmap,
/// so a freed big chunk buffer goes back to the system at once (the macOS
/// allocator kept them, plan 55-07). Linux glibc gets the same policy from
/// `alloc_tune::tune_at_start`. Only the binary sets a global allocator.
#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOC: slicefs_cli::alloc_tune::MapBig = slicefs_cli::alloc_tune::MapBig;

fn main() {
    slicefs_cli::run_main(slicefs_cli::default_app);
}
