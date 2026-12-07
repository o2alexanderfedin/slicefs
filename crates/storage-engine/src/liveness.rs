//! The liveness proof of a lease (issue #313).
//!
//! A lease keeps up to three digests, so that a later open of the same branch
//! can tell that the old writer is dead, with no wait:
//!
//! | row | condition | result |
//! |-----|-----------|--------|
//! | 1 | `kernel_file` is equal: same running kernel, same lock file, and the opener holds its flock | the old writer is dead: take at once |
//! | 2 | `machine` is present and equal on both sides, `kernel` is not equal: same machine, other boot | the open of a branch watches the record for one renew and one poll, then takes; the collector waits `expire` |
//! | 3 | anything else | wait `expire`, or force |
//!
//! The digests are keyed BLAKE3 digests (`derive_key` mode, one context string
//! for each digest), salted with the id of the store and the name of the
//! branch. Nothing raw (machine id, boot id, device, inode) leaves the process:
//! not in the store, not in a log, not in an error text, not in a `Debug` text.
//! This code reads no environment variable; the caller gives the machine id.

use std::fmt;
use std::io::Read;
use std::path::Path;

/// Context of the digest of the machine.
const MACHINE: &str = "slicefs 2026 lease liveness v1 machine";
/// Context of the digest of the running kernel.
const KERNEL: &str = "slicefs 2026 lease liveness v1 kernel";
/// Context of the digest of the running kernel and the lock file.
const KERNEL_FILE: &str = "slicefs 2026 lease liveness v1 kernel-file";

/// The most bytes that this code reads from a file of ids.
const MOST: u64 = 64;

/// The ids of the host that the proof needs. Only the process knows them.
#[derive(Clone, PartialEq, Eq)]
pub struct HostIds {
    machine: Option<[u8; 16]>,
    boot: Option<[u8; 16]>,
}

impl HostIds {
    /// The given ids (a test, or a caller that has its own source).
    pub fn new(machine: Option<[u8; 16]>, boot: Option<[u8; 16]>) -> HostIds {
        HostIds { machine, boot }
    }

    /// No ids: no lease gets a proof, and no lease is proven dead.
    pub fn none() -> HostIds {
        HostIds::new(None, None)
    }

    /// The ids that the system gives: Linux `/etc/machine-id` (else
    /// `/var/lib/dbus/machine-id`) and `/proc/sys/kernel/random/boot_id`;
    /// macOS the platform UUID and `kern.bootsessionuuid`. A missing source
    /// gives no id. Another OS gives none.
    pub fn system() -> HostIds {
        #[cfg(target_os = "linux")]
        {
            HostIds {
                machine: machine_from_files(&[Path::new("/etc/machine-id"), Path::new("/var/lib/dbus/machine-id")]),
                boot: boot_from_file(Path::new("/proc/sys/kernel/random/boot_id")),
            }
        }
        #[cfg(target_os = "macos")]
        {
            HostIds { machine: macos::machine(), boot: macos::boot() }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            HostIds::none()
        }
    }

    /// The same ids, with `machine` as the machine id.
    pub fn with_machine(mut self, machine: [u8; 16]) -> HostIds {
        self.machine = Some(machine);
        self
    }

    /// The same ids, with no machine id.
    pub fn without_machine(mut self) -> HostIds {
        self.machine = None;
        self
    }

    /// The same ids, with no boot id.
    pub fn without_boot(mut self) -> HostIds {
        self.boot = None;
        self
    }

    /// The machine id, for a test home of this crate.
    #[cfg(feature = "conformance")]
    pub(crate) fn machine_bytes(&self) -> Option<[u8; 16]> {
        self.machine
    }

    /// There is a machine id.
    pub fn has_machine(&self) -> bool {
        self.machine.is_some()
    }

    /// There is a boot id.
    pub fn has_boot(&self) -> bool {
        self.boot.is_some()
    }

    /// A machine id from the text of a file such as `/etc/machine-id`: 32 hex
    /// digits and at most one newline at the end. An empty text,
    /// `uninitialized`, all zero, another length or a character that is not a
    /// hex digit gives `None`.
    pub fn parse_machine(text: &[u8]) -> Option<[u8; 16]> {
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        if text.len() != 32 {
            return None;
        }
        let id = hex16(text.iter().copied())?;
        id.iter().any(|b| *b != 0).then_some(id)
    }

    /// A boot id from the text of a UUID (`8-4-4-4-12` hex digits, and at most
    /// one newline at the end). Anything else, or all zero, gives `None`.
    pub fn parse_boot(text: &[u8]) -> Option<[u8; 16]> {
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        if text.len() != 36 || [8, 13, 18, 23].iter().any(|&i| text[i] != b'-') {
            return None;
        }
        let id = hex16(text.iter().copied().filter(|b| *b != b'-'))?;
        id.iter().any(|b| *b != 0).then_some(id)
    }
}

/// 32 hex digits as 16 bytes.
fn hex16(digits: impl Iterator<Item = u8>) -> Option<[u8; 16]> {
    let mut out = [0u8; 16];
    let mut n = 0;
    for (i, d) in digits.enumerate() {
        let v = match d {
            b'0'..=b'9' => d - b'0',
            b'a'..=b'f' => d - b'a' + 10,
            b'A'..=b'F' => d - b'A' + 10,
            _ => return None,
        };
        let byte = out.get_mut(i / 2)?;
        *byte = (*byte << 4) | v;
        n = i + 1;
    }
    (n == 32).then_some(out)
}

/// The first bytes of a file (at most [`MOST`]), or `None` when it cannot be read.
pub fn read_small(path: &Path) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    std::fs::File::open(path).ok()?.take(MOST).read_to_end(&mut out).ok()?;
    Some(out)
}

/// The machine id of the first file in `paths` that holds a valid one.
pub fn machine_from_files(paths: &[&Path]) -> Option<[u8; 16]> {
    paths.iter().find_map(|p| HostIds::parse_machine(&read_small(p)?))
}

/// The boot id in the file `path`.
pub fn boot_from_file(path: &Path) -> Option<[u8; 16]> {
    HostIds::parse_boot(&read_small(path)?)
}

impl fmt::Debug for HostIds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let word = |x: &Option<[u8; 16]>| if x.is_some() { "present" } else { "absent" };
        write!(f, "HostIds {{ machine: {}, boot: {} }}", word(&self.machine), word(&self.boot))
    }
}

/// What a lease can prove about its writer. The digests are made again by the
/// opener and compared; they say nothing to a reader of the store.
#[derive(Clone, PartialEq, Eq)]
pub struct Alive {
    /// Boot id, device and inode of the lock file, store, branch.
    pub(crate) kernel_file: [u8; 32],
    /// Boot id, store, branch.
    pub(crate) kernel: [u8; 32],
    /// Machine id, store, branch. Only when the writer had a machine id.
    pub(crate) machine: Option<[u8; 32]>,
}

/// A digest of the fields, each with its length in front.
fn digest(context: &str, fields: &[&[u8]]) -> [u8; 32] {
    let mut h = blake3::Hasher::new_derive_key(context);
    for f in fields {
        h.update(&(f.len() as u64).to_le_bytes());
        h.update(f);
    }
    *h.finalize().as_bytes()
}

impl Alive {
    /// The proof of a writer on this host. `file` is the device and the inode
    /// of the lock file whose flock the caller holds. No boot id, no lock file
    /// id or no store id gives no proof at all; no machine id gives no
    /// `machine` digest.
    pub fn of(ids: &HostIds, file: Option<(u64, u64)>, store_id: Option<[u8; 16]>, branch: &str) -> Option<Alive> {
        let (boot, (dev, ino), store) = (ids.boot?, file?, store_id?);
        let branch = branch.as_bytes();
        Some(Alive {
            kernel_file: digest(KERNEL_FILE, &[&boot, &dev.to_le_bytes(), &ino.to_le_bytes(), &store, branch]),
            kernel: digest(KERNEL, &[&boot, &store, branch]),
            machine: ids.machine.map(|m| digest(MACHINE, &[&m, &store, branch])),
        })
    }
}

impl fmt::Debug for Alive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Alive {{ machine: {} }}", if self.machine.is_some() { "present" } else { "absent" })
    }
}

/// What a lease says about its writer, seen from the opener.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Row 1: the same kernel and lock file: the writer is dead.
    SameKernel,
    /// Row 2: the same machine, other boot: dead when the record does not change
    /// for one renew and one poll.
    Restarted,
    /// Row 3: no proof.
    Unknown,
}

/// Compares the proof of the old lease with the proof of the opener.
pub fn judge(old: Option<&Alive>, new: Option<&Alive>) -> Verdict {
    let (Some(old), Some(new)) = (old, new) else {
        return Verdict::Unknown;
    };
    if old.kernel_file == new.kernel_file {
        return Verdict::SameKernel;
    }
    match (&old.machine, &new.machine) {
        (Some(a), Some(b)) if a == b && old.kernel != new.kernel => Verdict::Restarted,
        _ => Verdict::Unknown,
    }
}

/// The lock files of this machine that prove the leases of one store that are
/// not in a branch journal: the hold of a reader, a writer of tags, and a
/// branch writer that has no journal lock. Each such lease gets a lock file
/// `<dir>/lease+<id>.lock` (see [`LOCK_PREFIX`]); the owner holds its flock from before the lease record
/// is written until after it is removed, and the proof of the lease is
/// [`Alive::of`] that file, with the id of the lease in place of a branch name.
/// A process that is killed lets the flock go. A collector of this machine
/// that then takes the flock and makes the same digest knows that the owner is
/// dead (row 1), with no wait for `expire`. Any other lease (also row 2, the
/// same machine after another boot) waits for `expire`, as before.
/// The start of the name of the lock file of a lease. A branch key has only
/// `a-z 0-9 _ - .` and `%XX`, so no journal lock of a branch (`<key>.lock` in
/// the same folder) has this name. The files are in the folder itself, not in
/// a folder of their own: a lease that ends removes its file, so a command
/// that only reads a store (the source of `rehash`) leaves no new entry.
pub const LOCK_PREFIX: &str = "lease+";

pub struct LeaseHome {
    dir: std::path::PathBuf,
    ids: HostIds,
    store_id: [u8; 16],
}

/// The flock of the lock file of one lease. Dropping it lets the flock go and
/// keeps the file, so that a collector can still prove the lease dead;
/// [`LeaseLock::remove`] also removes the file (after the lease record is gone).
pub struct LeaseLock {
    _file: std::fs::File,
    path: std::path::PathBuf,
}

impl LeaseLock {
    /// Removes the lock file, then lets the flock go.
    pub fn remove(self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl LeaseHome {
    /// The lock files in `dir`, for the store with the id `store_id`.
    pub fn new(dir: &Path, ids: HostIds, store_id: [u8; 16]) -> LeaseHome {
        LeaseHome { dir: dir.to_path_buf(), ids, store_id }
    }

    fn path(&self, id: storage::WriterId) -> std::path::PathBuf {
        self.dir.join(format!("{LOCK_PREFIX}{id}.lock"))
    }

    fn proof(&self, id: storage::WriterId, file: &std::fs::File) -> Option<Alive> {
        use std::os::unix::fs::MetadataExt;
        // From the handle that holds the flock, not from the path.
        let m = file.metadata().ok()?;
        Alive::of(&self.ids, Some((m.dev(), m.ino())), Some(self.store_id), &id.to_string())
    }

    /// Makes the lock file of the new lease `id`, takes its flock, and gives
    /// the proof of the lease. `None` (no proof, the lease is judged by time as
    /// before) when the file cannot be made or locked, or the host has no boot id.
    pub fn take(&self, id: storage::WriterId) -> Option<(LeaseLock, Alive)> {
        std::fs::create_dir_all(&self.dir).ok()?;
        let path = self.path(id);
        let file = std::fs::File::create(&path).ok()?;
        file.try_lock().ok()?;
        match self.proof(id, &file) {
            Some(alive) => Some((LeaseLock { _file: file, path }, alive)),
            None => {
                drop(file);
                let _ = std::fs::remove_file(&path);
                None
            }
        }
    }

    /// Judges the lease `id` with the proof `alive` by its lock file on this
    /// machine. `SameKernel` and `Restarted` come with the flock of the file:
    /// the collector ends the lease (row 2 only after `expire`), then removes
    /// the file, so no stale file stays after a reboot. A file that is not
    /// there, whose flock is held (a live owner), or with no proof is `Unknown`.
    pub fn judge(&self, id: storage::WriterId, alive: Option<&Alive>) -> (Verdict, Option<LeaseLock>) {
        let Some(old) = alive else {
            return (Verdict::Unknown, None);
        };
        let path = self.path(id);
        let Ok(file) = std::fs::File::open(&path) else {
            return (Verdict::Unknown, None);
        };
        if file.try_lock().is_err() {
            return (Verdict::Unknown, None);
        }
        let mine = self.proof(id, &file);
        match judge(Some(old), mine.as_ref()) {
            Verdict::Unknown => (Verdict::Unknown, None),
            v => (v, Some(LeaseLock { _file: file, path })),
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::HostIds;

    /// `kern.bootsessionuuid`: a UUID text that is new at each boot.
    pub(super) fn boot() -> Option<[u8; 16]> {
        let mut buf = [0u8; 64];
        let mut len = buf.len();
        // SAFETY: the name is a NUL-ended text, `buf` is valid for `len` bytes
        // and `len` is a valid place for the size; no new value is set.
        let rc = unsafe { libc::sysctlbyname(c"kern.bootsessionuuid".as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
        if rc != 0 {
            return None;
        }
        let text = buf.get(..len)?;
        let end = text.iter().position(|b| *b == 0).unwrap_or(text.len());
        HostIds::parse_boot(&text[..end])
    }

    /// The IOPlatformUUID, as `gethostuuid` gives it.
    pub(super) fn machine() -> Option<[u8; 16]> {
        let mut id = [0u8; 16];
        let wait = libc::timespec { tv_sec: 5, tv_nsec: 0 };
        // SAFETY: `id` is valid for 16 bytes, and `wait` is a valid timespec
        // that lives through the call.
        let rc = unsafe { libc::gethostuuid(id.as_mut_ptr(), &wait) };
        (rc == 0 && id.iter().any(|b| *b != 0)).then_some(id)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn macos_has_a_machine_id() {
            let ours = machine().expect("a platform UUID");
            let out = std::process::Command::new("ioreg").args(["-rd1", "-c", "IOPlatformExpertDevice"]).output().expect("ioreg runs");
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let line = text.lines().find(|l| l.contains("IOPlatformUUID")).expect("a line with the UUID");
            let uuid = line.split('"').nth(3).expect("a quoted value");
            let theirs = HostIds::parse_boot(uuid.as_bytes()).expect("a UUID");
            // A compare of booleans: a failure prints no id.
            assert!(ours == theirs, "gethostuuid and ioreg differ");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: [u8; 16] = [0x11; 16];
    const BOOT: [u8; 16] = [0x22; 16];
    const STORE: [u8; 16] = [0x33; 16];

    fn alive(ids: &HostIds) -> Alive {
        Alive::of(ids, Some((7, 9)), Some(STORE), "b").expect("a proof")
    }

    #[test]
    fn the_three_digests_are_32_bytes_and_differ() {
        let a = alive(&HostIds::new(Some(M), Some(BOOT)));
        let m = a.machine.expect("a machine digest");
        assert!(a.kernel_file != a.kernel && a.kernel != m && a.kernel_file != m);
        assert_eq!(a.kernel_file.len(), 32);
    }

    #[test]
    fn the_kernel_digests_do_not_depend_on_the_machine_id() {
        let with = alive(&HostIds::new(Some(M), Some(BOOT)));
        let other = alive(&HostIds::new(Some([0x99; 16]), Some(BOOT)));
        let none = alive(&HostIds::new(None, Some(BOOT)));
        assert!(with.kernel_file == other.kernel_file && with.kernel == other.kernel);
        assert!(with.kernel_file == none.kernel_file && with.kernel == none.kernel);
        assert!(with.machine != other.machine);
    }

    #[test]
    fn presence_follows_the_ids() {
        let ids = HostIds::new(Some(M), Some(BOOT));
        assert!(Alive::of(&HostIds::new(Some(M), None), Some((1, 2)), Some(STORE), "b").is_none(), "no boot id");
        assert!(Alive::of(&ids, Some((1, 2)), None, "b").is_none(), "no store id");
        assert!(Alive::of(&ids, None, Some(STORE), "b").is_none(), "no lock file id");
        assert!(Alive::of(&HostIds::new(None, Some(BOOT)), Some((1, 2)), Some(STORE), "b").unwrap().machine.is_none());
        assert!(Alive::of(&ids, Some((1, 2)), Some(STORE), "b").unwrap().machine.is_some());
    }

    #[test]
    fn digests_differ_for_two_stores_and_two_branches() {
        let ids = HostIds::new(Some(M), Some(BOOT));
        let a = Alive::of(&ids, Some((7, 9)), Some(STORE), "b").unwrap();
        let other_store = Alive::of(&ids, Some((7, 9)), Some([0x44; 16]), "b").unwrap();
        let other_branch = Alive::of(&ids, Some((7, 9)), Some(STORE), "c").unwrap();
        for x in [&other_store, &other_branch] {
            assert!(a.kernel_file != x.kernel_file && a.kernel != x.kernel && a.machine != x.machine);
        }
        // The length of the branch name is part of the input: "ab"+"c" is not "a"+"bc".
        let ab = Alive::of(&ids, Some((7, 9)), Some(STORE), "ab").unwrap();
        assert!(ab.kernel != a.kernel);
        let other_file = Alive::of(&ids, Some((7, 10)), Some(STORE), "b").unwrap();
        assert!(a.kernel_file != other_file.kernel_file && a.kernel == other_file.kernel);
    }

    #[test]
    fn a_lease_of_another_store_or_branch_never_matches() {
        let ids = HostIds::new(Some(M), Some(BOOT));
        let old = Alive::of(&ids, Some((7, 9)), Some(STORE), "b").unwrap();
        let other_store = Alive::of(&ids, Some((7, 9)), Some([0x44; 16]), "b").unwrap();
        let other_branch = Alive::of(&ids, Some((7, 9)), Some(STORE), "c").unwrap();
        assert_eq!(judge(Some(&old), Some(&other_store)), Verdict::Unknown);
        assert_eq!(judge(Some(&old), Some(&other_branch)), Verdict::Unknown);
        assert_eq!(judge(Some(&old), Some(&old)), Verdict::SameKernel);
    }

    #[test]
    fn judge_follows_the_rows() {
        let a = |m: Option<[u8; 16]>, boot: [u8; 16], file: (u64, u64)| Alive::of(&HostIds::new(m, Some(boot)), Some(file), Some(STORE), "b").unwrap();
        let old = a(Some(M), BOOT, (7, 9));
        // Row 1, with and without a machine id on either side.
        assert_eq!(judge(Some(&old), Some(&a(Some(M), BOOT, (7, 9)))), Verdict::SameKernel);
        assert_eq!(judge(Some(&old), Some(&a(None, BOOT, (7, 9)))), Verdict::SameKernel);
        assert_eq!(judge(Some(&a(None, BOOT, (7, 9))), Some(&old)), Verdict::SameKernel);
        // Row 2: same machine, other boot.
        assert_eq!(judge(Some(&old), Some(&a(Some(M), [0x23; 16], (7, 9)))), Verdict::Restarted);
        assert_eq!(judge(Some(&old), Some(&a(Some(M), [0x23; 16], (8, 1)))), Verdict::Restarted);
        // Row 3: same boot, other lock file (a copy); another machine; a machine id on one side only.
        assert_eq!(judge(Some(&old), Some(&a(Some(M), BOOT, (7, 10)))), Verdict::Unknown);
        assert_eq!(judge(Some(&old), Some(&a(Some([0x55; 16]), [0x23; 16], (7, 9)))), Verdict::Unknown);
        assert_eq!(judge(Some(&old), Some(&a(None, [0x23; 16], (7, 9)))), Verdict::Unknown);
        assert_eq!(judge(Some(&a(None, [0x23; 16], (7, 9))), Some(&old)), Verdict::Unknown);
        // No proof on a side.
        assert_eq!(judge(None, Some(&old)), Verdict::Unknown);
        assert_eq!(judge(Some(&old), None), Verdict::Unknown);
    }

    #[test]
    fn a_machine_id_text_is_32_hex_digits() {
        let ok = b"0123456789abcdef0123456789ABCDEF";
        assert!(HostIds::parse_machine(ok).is_some());
        assert!(HostIds::parse_machine(&[ok.as_slice(), b"\n"].concat()).is_some());
        assert_eq!(HostIds::parse_machine(b"00112233445566778899aabbccddeeff"), Some([0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]));
        for bad in [
            b"".as_slice(),
            b"\n",
            b"uninitialized\n",
            b"00000000000000000000000000000000\n",
            b"0123456789abcdef0123456789abcde",
            b"0123456789abcdef0123456789abcdef0",
            b"0123456789abcdef0123456789abcdeg",
            b"0123456789abcdef0123456789abcdef\n\n",
            b"0123456789abcdef0123456789abcdef \n",
        ] {
            assert!(HostIds::parse_machine(bad).is_none(), "{:?}", String::from_utf8_lossy(bad).len());
        }
    }

    #[test]
    fn a_boot_id_text_is_a_uuid() {
        assert!(HostIds::parse_boot(b"0123abcd-0123-4567-89ab-0123456789ab\n").is_some());
        for bad in [
            b"".as_slice(),
            b"0123abcd012345678-9ab-0123456789ab\n",
            b"0123abcd-0123-4567-89ab-0123456789a",
            b"00000000-0000-0000-0000-000000000000",
            b"0123abcd-0123-4567-89ab-0123456789ag",
            b"0123456789abcdef0123456789abcdef",
        ] {
            assert!(HostIds::parse_boot(bad).is_none(), "{:?}", String::from_utf8_lossy(bad).len());
        }
    }

    #[test]
    fn the_files_are_read_in_order_and_cut_short() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (dir.path().join("a"), dir.path().join("b"), dir.path().join("missing"));
        std::fs::write(&a, b"uninitialized\n").unwrap();
        std::fs::write(&b, b"0123456789abcdef0123456789abcdef\n").unwrap();
        assert_eq!(machine_from_files(&[&c, &a, &b]), HostIds::parse_machine(b"0123456789abcdef0123456789abcdef"));
        assert!(machine_from_files(&[&c, &a]).is_none());
        // A big file is cut at 64 bytes and does not read as an id.
        std::fs::write(&a, vec![b'a'; 100_000]).unwrap();
        assert_eq!(read_small(&a).unwrap().len() as u64, MOST);
        assert!(machine_from_files(&[&a]).is_none());
        std::fs::write(&c, b"0123abcd-0123-4567-89ab-0123456789ab\n").unwrap();
        assert!(boot_from_file(&c).is_some());
        assert!(boot_from_file(&dir.path().join("none")).is_none());
    }

    #[test]
    fn the_debug_text_holds_no_input() {
        let ids = HostIds::new(Some([0xab; 16]), Some([0xcd; 16]));
        let a = Alive::of(&ids, Some((0xabab_abab, 0xcdcd_cdcd)), Some([0xef; 16]), "b").unwrap();
        for text in [format!("{ids:?}"), format!("{a:?}"), format!("{ids:#?}"), format!("{a:#?}")] {
            let low = text.to_lowercase();
            for hex in ["ab", "cd", "ef"] {
                assert!(!low.contains(&hex.repeat(4)), "a byte of an input is in a Debug text");
            }
        }
        assert!(format!("{ids:?}").contains("present"));
        assert!(format!("{:?}", HostIds::none()).contains("absent"));
    }

    #[test]
    fn the_system_has_a_boot_id() {
        // No assert on the machine id: a container can have none.
        let ids = HostIds::system();
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            assert!(ids.has_boot(), "the system gives no boot id");
        }
    }

    #[test]
    fn the_ids_can_be_changed() {
        let ids = HostIds::new(None, Some(BOOT)).with_machine(M);
        assert!(ids.has_machine() && ids.has_boot());
        assert!(!ids.clone().without_machine().has_machine());
        assert!(!ids.without_boot().has_boot());
    }
}
