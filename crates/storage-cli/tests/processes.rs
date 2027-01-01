//! Real processes on one store: many writers, collectors and readers, and some
//! of them are killed. At the end each name is whole or gone, and the space of
//! what is not needed is free.
//!
//! The normal run is short and on a directory. By hand:
//! `PROCESS_SECONDS=120 cargo test -p storage-cli --features live-s3-tests --test processes -- --exact an_s3_server`
//! with the variables S3_LANE_ENDPOINT, S3_LANE_ACCESS_KEY and
//! S3_LANE_SECRET_KEY for an S3 server.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use storage_engine::conformance::Rng;

struct Place {
    store: String,
    args: Vec<String>,
    env: Vec<(&'static str, String)>,
    scratch: PathBuf,
    expire: u64,
}

impl Place {
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_slicefs-store"));
        c.args(["--store", &self.store, "--scratch"])
            .arg(&self.scratch)
            .args(["--expire", &self.expire.to_string()])
            .args(&self.args)
            .args(args)
            .envs(self.env.iter().map(|(k, v)| (*k, v.as_str())))
            .stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn good(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{args:?}: {err}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// Starts a process. It can be killed after a time. `None`: it was.
    fn maybe_killed(&self, args: &[&str], kill: Option<Duration>) -> Option<Output> {
        let mut c = self.command(args);
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        // In a coverage run, a process writes its profile when it exits. A kill
        // during that write leaves a short file, and the merge of all profiles
        // then fails. So a process that can be killed writes its profile into
        // the scratch folder of this test, outside the files that are merged.
        if kill.is_some() && std::env::var_os("LLVM_PROFILE_FILE").is_some() {
            fs::create_dir_all(&self.scratch).unwrap();
            c.env("LLVM_PROFILE_FILE", self.scratch.join("killed-%p-%m.profraw"));
        }
        let mut child: Child = c.spawn().unwrap();
        if let Some(after) = kill {
            let start = Instant::now();
            while start.elapsed() < after {
                if child.try_wait().unwrap().is_some() {
                    return Some(child.wait_with_output().unwrap());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            // This is our own child, which was not waited for.
            child.kill().unwrap();
            let out = child.wait_with_output().unwrap();
            // It can have ended before the kill.
            return out.status.success().then_some(out);
        }
        Some(child.wait_with_output().unwrap())
    }
}

fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).unwrap() {
            let path = e.unwrap().path();
            match path.is_dir() {
                true => todo.push(path),
                false => {
                    let name = path.strip_prefix(dir).unwrap().display().to_string();
                    out.insert(name, fs::read(path).unwrap());
                }
            }
        }
    }
    out
}

/// Inputs that share most of their files.
fn inputs(dir: &Path, n: u64) -> Vec<PathBuf> {
    (0..n)
        .map(|i| {
            let d = dir.join(format!("in{i}"));
            for f in 0..6u64 {
                let sub = d.join(format!("d{}", f % 2));
                fs::create_dir_all(&sub).unwrap();
                // Some are in all inputs, some in a few, one only here.
                let seed = if f < 3 { f } else { f * 100 + i % f };
                fs::write(sub.join(format!("f{f}")), Rng::new(seed).bytes(30_000)).unwrap();
            }
            fs::write(d.join("own"), format!("input {i}")).unwrap();
            d
        })
        .collect()
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The most time with no first put, or with no first read after the first
/// put: then the run is hung. A put or a get of this test takes much less
/// than a second on a host that is not busy.
const STALL: Duration = Duration::from_secs(120);

/// Waits until `puts`, and then `reads`, is more than zero. `Err` tells the
/// step that did not occur in `STALL`.
fn wait_for_work(puts: &AtomicU64, reads: &AtomicU64) -> Result<(), String> {
    for (what, count) in [("put", puts), ("read", reads)] {
        let start = Instant::now();
        while count.load(Ordering::Relaxed) == 0 {
            if start.elapsed() > STALL {
                return Err(format!("no {what} in {} s: the run is hung", STALL.as_secs()));
            }
            // real time: event poll: the first put or read of the processes
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

fn run(place: &Place, dir: &Path, time: Duration, writers: u64) {
    let inputs = inputs(dir, 24);
    let want: Vec<_> = inputs.iter().map(|d| tree(d)).collect();
    // The input of each name with an Ok, and the names that were killed.
    let made: Mutex<BTreeMap<String, usize>> = Mutex::default();
    let unsure: Mutex<BTreeMap<String, BTreeSet<usize>>> = Mutex::default();
    let wrong: Mutex<Vec<String>> = Mutex::default();
    let stop = AtomicBool::new(false);
    let [puts, kills, taken, reads, rounds] = std::array::from_fn::<_, 5, _>(|_| AtomicU64::new(0));
    let one = |c: &AtomicU64| c.fetch_add(1, Ordering::Relaxed);
    let bad = |what: String| wrong.lock().unwrap().push(what);
    let hung = std::thread::scope(|sc| {
        for k in 0..writers {
            let (inputs, made, unsure, stop) = (&inputs, &made, &unsure, &stop);
            let (puts, kills, taken, bad, one) = (&puts, &kills, &taken, &bad, &one);
            sc.spawn(move || {
                let mut rng = Rng::new(1000 + k);
                let mut n = 0;
                while !stop.load(Ordering::SeqCst) {
                    n += 1;
                    // Some names are wanted by all.
                    let name = match rng.below(3) {
                        0 => format!("shared/{}", rng.below(200)),
                        _ => format!("own/{k}/{n}"),
                    };
                    let i = rng.below(inputs.len() as u64) as usize;
                    let path = inputs[i].to_str().unwrap();
                    let kill = (rng.below(4) == 0).then(|| Duration::from_millis(rng.below(400)));
                    match place.maybe_killed(&["put", &name, path], kill) {
                        None => {
                            one(kills);
                            unsure.lock().unwrap().entry(name).or_default().insert(i);
                        }
                        Some(o) if o.status.success() => {
                            one(puts);
                            if made.lock().unwrap().insert(name.clone(), i).is_some() {
                                bad(format!("{name} has two winners"));
                            }
                        }
                        Some(o) => match o.status.code() {
                            Some(3) => drop(one(taken)),
                            // It was too slow for the short time of the test.
                            Some(5) => {}
                            _ => bad(format!("put {name}: {}", text(&o))),
                        },
                    }
                }
            });
        }
        for k in 0..2 {
            let (stop, rounds, kills, bad, one) = (&stop, &rounds, &kills, &bad, &one);
            sc.spawn(move || {
                let mut rng = Rng::new(2000 + k);
                while !stop.load(Ordering::SeqCst) {
                    let kill = (rng.below(3) == 0).then(|| Duration::from_millis(rng.below(3000)));
                    match place.maybe_killed(&["gc"], kill) {
                        None => drop(one(kills)),
                        Some(o) if o.status.success() => drop(one(rounds)),
                        Some(o) if o.status.code() == Some(5) => {}
                        Some(o) => bad(format!("gc: {}", text(&o))),
                    }
                }
            });
        }
        for k in 0..3 {
            let (made, stop, want) = (&made, &stop, &want);
            let (reads, bad, one) = (&reads, &bad, &one);
            sc.spawn(move || {
                let mut rng = Rng::new(3000 + k);
                let mut n = 0;
                while !stop.load(Ordering::SeqCst) {
                    n += 1;
                    let out = place.run(&["list", "", "--limit", "500"]);
                    let names = String::from_utf8(out.stdout).unwrap();
                    let names: Vec<&str> = names.lines().collect();
                    if names.is_empty() {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    let name = names[rng.below(names.len() as u64) as usize];
                    let to = dir.join(format!("out{k}-{n}"));
                    let o = place.run(&["get", name, to.to_str().unwrap()]);
                    if !o.status.success() {
                        bad(format!("get {name}: {}", text(&o)));
                        continue;
                    }
                    one(reads);
                    let got = tree(&to);
                    let known = made.lock().unwrap().get(name).copied();
                    let same = match known {
                        Some(i) => got == want[i],
                        // Its writer has not told us yet, or was killed.
                        None => want.contains(&got),
                    };
                    if !same {
                        bad(format!("{name} has wrong content"));
                    }
                    fs::remove_dir_all(to).unwrap();
                }
            });
        }
        std::thread::sleep(time);
        // The end depends on the work done, not on the time alone (#538): on
        // a busy host a process is slow, and a run of `time` can end with no
        // read. The stop comes before a failed wait, so the threads end.
        let hung = wait_for_work(&puts, &reads);
        stop.store(true, Ordering::SeqCst);
        hung
    });
    let n = |c: &AtomicU64| c.load(Ordering::Relaxed);
    println!(
        "{} puts, {} taken, {} killed, {} reads, {} collections",
        n(&puts),
        n(&taken),
        n(&kills),
        n(&reads),
        n(&rounds)
    );
    if let Err(e) = hung {
        panic!("{e}");
    }
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} errors: {wrong:#?}", wrong.len());
    assert!(n(&puts) > 0 && n(&reads) > 0);
    place.good(&["gc"]);
    let listed = place.good(&["list"]);
    let listed: BTreeSet<&str> = listed.lines().collect();
    let made = made.into_inner().unwrap();
    let unsure = unsure.into_inner().unwrap();
    let check = |name: &str| {
        let to = dir.join("check");
        place.good(&["get", name, to.to_str().unwrap()]);
        let got = tree(&to);
        fs::remove_dir_all(&to).unwrap();
        match made.get(name) {
            Some(i) => assert!(got == want[*i], "{name}"),
            None => assert!(unsure[name].iter().any(|i| got == want[*i]), "{name}"),
        }
    };
    for name in made.keys() {
        assert!(listed.contains(name.as_str()), "{name} is lost");
    }
    // A delete of half of the names takes nothing from the others.
    for (k, name) in listed.iter().enumerate() {
        match k % 2 {
            0 => drop(place.good(&["delete", name])),
            _ => check(name),
        }
    }
    place.good(&["gc"]);
    for name in listed.iter().skip(1).step_by(2).take(40) {
        check(name);
    }
    for name in listed.iter().skip(1).step_by(2) {
        place.good(&["delete", name]);
    }
    place.good(&["gc"]);
    assert_eq!(place.good(&["list"]), "");
}

fn seconds(normal: u64) -> Duration {
    let s = std::env::var("PROCESS_SECONDS").ok();
    Duration::from_secs(s.and_then(|s| s.parse().ok()).unwrap_or(normal))
}

fn directory(time: Duration, writers: u64) {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let place = Place {
        store: store.to_str().unwrap().to_string(),
        args: Vec::new(),
        env: Vec::new(),
        scratch: dir.path().join("scratch"),
        expire: 4,
    };
    run(&place, dir.path(), time, writers);
    // Nothing is left but tombstones. The `pack/<h2>` folders stay empty.
    let count = |d: &str| fs::read_dir(store.join(d)).unwrap().count();
    let packs: usize = fs::read_dir(store.join("pack"))
        .unwrap()
        .map(|sub| fs::read_dir(sub.unwrap().path()).unwrap().count())
        .sum();
    assert_eq!((packs, count("lease")), (0, 0));
}

#[test]
fn a_directory() {
    directory(seconds(4), 6);
}

#[test]
#[cfg(feature = "extended-tests")]
fn a_directory_with_many_writers() {
    directory(seconds(60), 16);
}

#[test]
#[cfg(feature = "live-s3-tests")]
fn an_s3_server() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let dir = tempfile::tempdir().unwrap();
    let id = Rng::new(std::process::id().into()).number();
    let bucket = "storage-s3";
    let config = storage_s3::S3Config {
        endpoint: Some(var("S3_LANE_ENDPOINT")),
        region: Some("us-east-1".into()),
        bucket: bucket.into(),
        prefix: "x".into(),
        login: storage_s3::Login::Keys {
            access_key: var("S3_LANE_ACCESS_KEY"),
            secret_key: var("S3_LANE_SECRET_KEY"),
        },
        path_style: true,
        allow_http: false,
        ca_file: None,
        page: 1000,
    };
    let s = storage_s3::S3Store::connect(config).unwrap();
    s.create_bucket().unwrap();
    let place = Place {
        store: format!("s3://{bucket}/builds/{id:016x}"),
        args: vec!["--path-style".into()],
        env: vec![
            ("AWS_ENDPOINT_URL_S3", var("S3_LANE_ENDPOINT")),
            ("AWS_ACCESS_KEY_ID", var("S3_LANE_ACCESS_KEY")),
            ("AWS_SECRET_ACCESS_KEY", var("S3_LANE_SECRET_KEY")),
            ("AWS_REGION", "us-east-1".into()),
        ],
        scratch: dir.path().join("scratch"),
        expire: 10,
    };
    run(&place, dir.path(), seconds(60), 16);
}

#[test]
fn the_commands() {
    let dir = tempfile::tempdir().unwrap();
    let p = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
    let place = Place {
        store: p("store"),
        args: Vec::new(),
        env: Vec::new(),
        scratch: dir.path().join("scratch"),
        expire: 60,
    };
    let data = Rng::new(1).bytes(300_000);
    fs::write(p("file"), &data).unwrap();
    place.good(&["put", "a/file", &p("file")]);
    place.good(&["put", "a/other", &p("file")]);
    place.good(&["put", "b", &p("file")]);
    place.good(&["get", "a/file", &p("back")]);
    assert_eq!(fs::read(p("back")).unwrap(), data);
    let out = place.run(&["get", "b", "-", "--read-only"]);
    assert_eq!(out.stdout, data);
    // The standard input.
    let mut c = place.command(&["put", "piped", "-"]);
    c.stdin(fs::File::open(p("file")).unwrap());
    assert!(c.status().unwrap().success());
    assert_eq!(place.run(&["get", "piped", "-"]).stdout, data);
    assert_eq!(place.good(&["list", "a/"]), "a/file\na/other\n");
    assert_eq!(place.good(&["list", "--limit", "2"]), "a/file\na/other\n");
    assert_eq!(place.good(&["list", "--after", "a/other"]), "b\npiped\n");
    let code = |args: &[&str]| place.run(args).status.code();
    assert_eq!(code(&["put", "b", &p("file")]), Some(3));
    assert_eq!(code(&["get", "none", &p("x")]), Some(4));
    assert_eq!(
        code(&["get", "b", &p("back")]),
        Some(1),
        "nothing is written over"
    );
    assert_eq!(code(&["delete", "none"]), Some(4));
    assert_eq!(code(&["put", "c", &p("none")]), Some(1));
    place.good(&["delete", "b"]);
    assert_eq!(code(&["get", "b", &p("x")]), Some(4));
    assert_eq!(
        code(&["put", "b", &p("file")]),
        Some(3),
        "not free before the grace"
    );
    let freed = place.good(&["gc", "--name-grace", "0"]);
    assert!(freed.contains("1 names free again"), "{freed}");
    place.good(&["put", "b", &p("file")]);
    assert_eq!(place.run(&["get", "b", "-"]).stdout, data);
    place.good(&["gc"]);
    assert_eq!(place.run(&["get", "piped", "-"]).stdout, data);
    for bad in ["s3://", "s3://bucket", "ftp://x/y"] {
        let wrong = Place {
            store: bad.into(),
            ..Place {
                store: String::new(),
                args: Vec::new(),
                env: Vec::new(),
                scratch: dir.path().join("scratch"),
                expire: 60,
            }
        };
        assert_eq!(wrong.run(&["list"]).status.code(), Some(1), "{bad}");
    }
    let help = place.good(&["--help"]);
    assert!(help.contains("AbortIncompleteMultipartUpload"));
}
