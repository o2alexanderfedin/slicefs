//! The sizes of the workloads. Each one is an option, so a changed plan
//! needs no code change.

use clap::ValueEnum;

/// How large a run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Scale {
    /// The same code on little data. Its numbers are not kept.
    Smoke,
    /// The sizes of the plan.
    Full,
}

macro_rules! sizes {
    ($($name:ident: $full:expr, $smoke:expr, $doc:literal;)*) => {
        /// The sizes of one run.
        #[derive(Clone, Debug)]
        pub struct Sizes {
            $(#[doc = $doc] pub $name: u64,)*
        }

        /// The options that change a size.
        #[derive(Clone, Debug, Default, clap::Args)]
        pub struct SizeArgs {
            $(#[doc = $doc] #[arg(long, value_name = "N")] pub $name: Option<u64>,)*
        }

        impl SizeArgs {
            /// The sizes of a scale, with the changes of the options.
            pub fn sizes(&self, scale: Scale) -> Sizes {
                let full = scale == Scale::Full;
                Sizes {
                    $($name: self.$name.unwrap_or(if full { $full } else { $smoke }),)*
                }
            }

            /// The options that were given, for the log column.
            pub fn changed(&self) -> String {
                let mut out = String::new();
                $(if let Some(n) = self.$name {
                    out.push_str(&format!(" {}={n}", stringify!($name)));
                })*
                out
            }
        }
    };
}

sizes! {
    seed: 37, 37, "The seed of the data and of the choices";
    files: 2_000, 20, "W1: the random files";
    file_min: 4 << 10, 4 << 10, "W1: the smallest random file";
    file_max: 1 << 20, 64 << 10, "W1: the largest random file";
    big_files: 2, 1, "W1: the big random files";
    big_bytes: 256 << 20, 2 << 20, "W1: the bytes of a big file";
    reads: 20_000, 200, "W2: the reads";
    read_min: 4 << 10, 4 << 10, "W2: the smallest range";
    read_max: 128 << 10, 128 << 10, "W2: the largest range";
    writes: 5_000, 100, "W3: the writes";
    write_bytes: 4 << 10, 4 << 10, "W3: the bytes of a write";
    commit_every: 50, 50, "W3: the writes of a commit";
    chunks: 1_000, 1_000, "N1: the chunks of put and read";
    chunk_bytes: 8 << 10, 8 << 10, "N1: the bytes of a chunk";
    objects: 1_000_000, 2_000, "N1: the objects of the sweep";
    packs: 100, 1, "N1: the packs of the compaction";
    pack_bytes: 4 << 20, 4 << 20, "N1: the bytes of a pack";
    ref_changes: 100, 5, "D3: the ref changes";
    payload_bytes: 800_000, 800_000, "D3: the bytes of a head payload";
    rounds: 50, 3, "W5: the rounds";
    crash_seed: 3_737_373_737_373_737, 3_737_373_737_373_737, "W5: the seed";
    kill_ms: 2_000, 200, "W5: the most milliseconds before the kill of a child";
}

/// The sizes that a run may have. A larger buffer would break the bound of
/// the memory.
const BUFFER_MAX: u64 = 16 << 20;

impl Sizes {
    /// Says what is wrong.
    pub fn check(&self) -> Result<(), String> {
        let rules = [
            (
                0 < self.file_min && self.file_min <= self.file_max,
                "0 < file-min <= file-max",
            ),
            (
                self.read_min <= self.read_max && self.read_max <= BUFFER_MAX,
                "read-min <= read-max <= 16 MiB",
            ),
            (
                (8..=BUFFER_MAX).contains(&self.write_bytes)
                    && self.commit_every > 0
                    && self.commit_every <= BUFFER_MAX / self.write_bytes,
                "8 <= write-bytes, 0 < commit-every, and a commit is at most 16 MiB",
            ),
            (
                (16..=BUFFER_MAX / 256).contains(&self.chunk_bytes)
                    && self.chunks <= BUFFER_MAX / self.chunk_bytes
                    && self.chunk_bytes <= self.pack_bytes,
                "16 <= chunk-bytes <= 64 KiB, at most pack-bytes, and all chunks are at most 16 MiB",
            ),
            (
                (8..=BUFFER_MAX).contains(&self.payload_bytes),
                "8 <= payload-bytes <= 16 MiB",
            ),
        ];
        match rules.iter().find(|(holds, _)| !holds) {
            Some((_, rule)) => Err(format!("a size breaks the rule {rule}")),
            None => Ok(()),
        }
    }
}
