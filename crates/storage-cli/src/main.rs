//! `slicefs-store`: puts directories and files into a shared store under a
//! name, and gets them back. Many of these can run at the same time, on many
//! hosts. See `docs/design/storage-many-writers.md`.

use clap::{Args, Parser, Subcommand};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use storage::SharedDir;
use storage_engine::build::{
    BuildRefs, DIR, FILE, get_dir, keep_alive, put_dir, put_stream, read_stream,
};
use storage_engine::{CollectOptions, Collected, Error, Reader, Result, Store, Writer, collect};
use storage_s3::{Login, S3Config, S3Store};

const HELP: &str = "\
The store:
  s3://BUCKET/PREFIX    Amazon S3, or a server that speaks S3
  /some/directory       a directory of a local disk (not of a network disk)

The login for S3 is the standard one of AWS: the variables AWS_ACCESS_KEY_ID and
AWS_SECRET_ACCESS_KEY, a profile (AWS_PROFILE), SSO, web identity, a container or
an instance. The region is AWS_REGION, the profile, or --region.

A killed upload can leave parts in a bucket when other programs use multipart
uploads. Set the lifecycle rule AbortIncompleteMultipartUpload for the bucket,
longer than your longest upload (7 days is a good value). This tool sends each
pack with one request, and it does not set the rule.

A name is made one time. After a delete it is free again when a collector that
runs for the time of --name-grace (24 hours by default) has seen its tombstone,
and each writer of that time has ended. Use gc --for to run that long.";

#[derive(Parser)]
#[command(name = "slicefs-store", version, about = "A shared store of named builds", after_help = HELP)]
struct Cli {
    #[command(flatten)]
    at: At,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct At {
    /// s3://BUCKET/PREFIX or a directory
    #[arg(long, env = "SLICEFS_STORE")]
    store: String,
    /// The region of the bucket
    #[arg(long)]
    region: Option<String>,
    /// The URL of an S3 server that is not Amazon
    #[arg(long)]
    endpoint: Option<String>,
    /// Put the bucket into the path of the URL, not into the name of the host
    #[arg(long)]
    path_style: bool,
    /// Plain HTTP also to another host: anybody on the way can read and change
    /// the data
    #[arg(long)]
    allow_http: bool,
    /// A file with more certificates to trust
    #[arg(long)]
    ca_file: Option<PathBuf>,
    /// A directory for temporary files
    #[arg(long)]
    scratch: Option<PathBuf>,
    /// After so many seconds with no sign of life a process counts as dead. All
    /// users of a store take the same value
    #[arg(long, default_value_t = 900, value_parser = clap::value_parser!(u64).range(1..))]
    expire: u64,
}

#[derive(Subcommand)]
enum Command {
    /// Put a directory, a file or the standard input (-) under a name
    Put { name: String, path: PathBuf },
    /// Get a name back as a directory, a file or the standard output (-)
    Get {
        name: String,
        path: PathBuf,
        /// Write nothing to the store. A delete of the name can then end the get
        #[arg(long)]
        read_only: bool,
    },
    /// Make the bucket of an s3:// store. A bucket that is there already is not
    /// an error
    MakeBucket,
    /// List names
    List {
        /// Only names that start with this
        #[arg(default_value = "")]
        prefix: String,
        /// Only names after this one
        #[arg(long)]
        after: Option<String>,
        /// The most names (default: all)
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Delete a name. `gc` then frees the space
    Delete { name: String },
    /// Free the space that no name needs
    Gc {
        /// Seconds between the choice and the delete
        #[arg(long, default_value_t = 0)]
        grace: u64,
        /// Seconds before a deleted name is free again, on the clock of this
        /// process
        #[arg(long, default_value_t = 24 * 60 * 60)]
        name_grace: u64,
        /// Go on with rounds for so many seconds
        #[arg(long, default_value_t = 0)]
        r#for: u64,
    },
}

/// The bucket and the prefix of an S3 address.
fn s3_address(store: &str) -> Option<std::result::Result<(String, String), String>> {
    let rest = store.strip_prefix("s3://")?;
    Some(match rest.trim_end_matches('/').split_once('/') {
        Some((bucket, prefix)) if !bucket.is_empty() && !prefix.is_empty() => {
            Ok((bucket.to_string(), prefix.to_string()))
        }
        _ => Err("an S3 store is s3://BUCKET/PREFIX".to_string()),
    })
}

/// Makes the bucket of an s3:// store (the emulators of the tests start with none).
fn make_bucket(at: &At) -> Result<()> {
    match s3_address(&at.store) {
        Some(Err(why)) => Err(Error::BadInput(why)),
        Some(Ok((bucket, prefix))) => Ok(connect(at, bucket, prefix)?.create_bucket()?),
        None => unreachable!("main refuses a store that is not s3://"),
    }
}

fn connect(at: &At, bucket: String, prefix: String) -> Result<S3Store> {
    Ok(S3Store::connect(S3Config {
        endpoint: at.endpoint.clone(),
        region: at.region.clone(),
        bucket,
        prefix,
        login: Login::Chain,
        path_style: at.path_style,
        allow_http: at.allow_http,
        ca_file: at.ca_file.clone(),
        page: 1000,
    })?)
}

fn open(at: &At) -> Result<Store> {
    let scratch = || {
        let dir = at.scratch.clone();
        dir.unwrap_or_else(|| std::env::temp_dir().join("slicefs-store"))
    };
    let mut store = match s3_address(&at.store) {
        Some(Err(why)) => return Err(Error::BadInput(why)),
        Some(Ok((bucket, prefix))) => {
            let s3 = Arc::new(connect(at, bucket, prefix)?);
            Store::new(s3.clone(), s3, scratch())
        }
        None if at.store.contains("://") => {
            return Err(Error::BadInput("a store is s3://… or a directory".into()));
        }
        None => {
            let dir = Path::new(&at.store);
            let d = Arc::new(SharedDir::open(dir)?);
            // On the disk of the store: the system folder can be in RAM.
            let scratch = at.scratch.clone();
            Store::new(d.clone(), d, scratch.unwrap_or_else(|| dir.join("scratch")))
        }
    };
    let t = &mut store.t;
    t.expire = Duration::from_secs(at.expire);
    t.renew = t.renew.min(t.expire / 10);
    t.poll = t.poll.min(t.expire / 20);
    Ok(store)
}

fn put(store: &Store, name: &str, path: &Path) -> Result<()> {
    // A name that is taken is found before the work.
    match store.tag(name) {
        Err(Error::NotFound) => {}
        Ok(_) => return Err(Error::NameTaken),
        Err(e) => return Err(e),
    }
    let w = Writer::open(store)?;
    let done = keep_alive(&*store.clock, store.t.renew, &|| w.renew(), || {
        let (root, kind) = if path == Path::new("-") {
            (put_stream(&w, &mut io::stdin().lock())?.0, FILE)
        } else if fs::metadata(path)?.is_dir() {
            (put_dir(&w, path)?, DIR)
        } else {
            (put_stream(&w, &mut File::open(path)?)?.0, FILE)
        };
        let mut done = w.publish(name, root, kind, b"");
        for _ in 0..5 {
            if !matches!(done, Err(Error::Unfinished(_))) {
                break;
            }
            std::thread::sleep(store.t.poll);
            done = w.publish(name, root, kind, b"");
        }
        done.map(|_| ())
    });
    let closed = w.close();
    done?;
    match closed {
        // The name is there. The lease ends by itself.
        Err(e) => {
            eprintln!("slicefs-store: {name} is stored; the end of the lease failed: {e}");
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

fn get(store: &Store, name: &str, path: &Path, read_only: bool) -> Result<()> {
    let r = Reader::open_tag(store, name, !read_only)?;
    let done = keep_alive(&*store.clock, store.t.renew, &|| r.renew(), || {
        let root = r.commit().root;
        match r.commit().kind {
            DIR => get_dir(&r, &root, path, 16),
            FILE if path == Path::new("-") => {
                let mut out = io::stdout().lock();
                read_stream(&r, &root, &mut |part| Ok(out.write_all(part)?))?;
                Ok(out.flush()?)
            }
            FILE => {
                let mut out = File::create_new(path)?;
                let got = read_stream(&r, &root, &mut |part| Ok(out.write_all(part)?));
                if got.is_err() {
                    // Half a file must not look like a whole one.
                    fs::remove_file(path)?;
                }
                got.map(|_| ())
            }
            _ => Err(Error::BadInput("this build is of another program".into())),
        }
    });
    let closed = r.close();
    done?;
    if let Err(e) = closed {
        eprintln!("slicefs-store: {name} was read; the end of the lease failed: {e}");
    }
    Ok(())
}

fn list(store: &Store, prefix: &str, after: Option<&str>, limit: Option<usize>) -> Result<()> {
    const PAGE: usize = 1000;
    let mut after = after.map(str::to_string);
    let mut left = limit.unwrap_or(usize::MAX);
    let mut out = io::BufWriter::new(io::stdout().lock());
    while left > 0 {
        let page = store.list_tags(prefix, after.as_deref(), left.min(PAGE))?;
        for name in &page {
            writeln!(out, "{name}")?;
        }
        if page.len() < left.min(PAGE) {
            break;
        }
        left -= page.len();
        after = page.last().cloned();
    }
    Ok(out.flush()?)
}

fn gc(store: &Store, grace: u64, name_grace: u64, stay: u64) -> Result<()> {
    const ROUNDS: usize = 8;
    let o = CollectOptions {
        grace: Duration::from_secs(grace),
        tombstone_grace: Duration::from_secs(name_grace),
        ..CollectOptions::default()
    };
    let mut all = Collected::default();
    let start = store.clock.now();
    let mut round = 0;
    loop {
        round += 1;
        let more = round < ROUNDS || store.clock.now() - start < Duration::from_secs(stay);
        if !more {
            break;
        }
        let c = collect(store, &BuildRefs, &o)?;
        all.packs += c.packs;
        all.bytes += c.bytes;
        all.copied += c.copied;
        all.expired += c.expired;
        all.tombstones += c.tombstones;
        (all.damaged, all.missing) = (c.damaged, c.missing);
        // A copy or a delete can make more to do.
        if c.packs == 0 && c.expired == 0 {
            match store.clock.now() - start < Duration::from_secs(stay) {
                true => store.clock.sleep(store.t.poll),
                false => break,
            }
        }
    }
    println!(
        "{} packs with {} bytes deleted, {} bytes copied, {} dead processes, {} names free again",
        all.packs, all.bytes, all.copied, all.expired, all.tombstones
    );
    if all.damaged > 0 || all.missing > 0 {
        let what = format!("{} packs, {} objects are missing", all.damaged, all.missing);
        return Err(Error::Corrupt(what));
    }
    Ok(())
}

fn run(cli: &Cli) -> Result<()> {
    if matches!(cli.command, Command::MakeBucket) {
        return make_bucket(&cli.at);
    }
    let store = open(&cli.at)?;
    match &cli.command {
        Command::Put { name, path } => put(&store, name, path),
        Command::Get {
            name,
            path,
            read_only,
        } => get(&store, name, path, *read_only),
        Command::List {
            prefix,
            after,
            limit,
        } => list(&store, prefix, after.as_deref(), *limit),
        Command::Delete { name } => store.delete_tag(name),
        Command::Gc {
            grace,
            name_grace,
            r#for,
        } => gc(&store, *grace, *name_grace, *r#for),
        Command::MakeBucket => unreachable!("handled before the store opens"),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if matches!(cli.command, Command::MakeBucket) && !cli.at.store.starts_with("s3://") {
        eprintln!("slicefs-store: make-bucket needs an s3:// store");
        return ExitCode::from(2);
    }
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("slicefs-store: {e}");
            // So that a script can tell them apart.
            ExitCode::from(match e {
                Error::NameTaken => 3,
                Error::NotFound => 4,
                Error::LeaseLost | Error::CollectorBusy => 5,
                _ => 1,
            })
        }
    }
}
