//! [`SlotReservation`]: the next free upload slot of a writer, kept for one
//! caller (plan 71-16, review WR-01 of Phase 71).
//!
//! The cut of a `root commit` on a mount runs under the exclusive gate, so
//! it must not wait for a slot (D-15): it hands back at once and tries again
//! later, outside the gate. Writers that fill the slots again before each
//! try then keep the cut busy for as long as the store makes progress. A
//! reservation is the cure:
//!
//! - The caller makes one reservation for its whole retry (DI: no global
//!   state) and enters its owner scope ([`SlotReservation::enter`]) on the
//!   thread of each try. A thread that is in the scope is the owner.
//! - A put of the owner that hands back in the wait for a slot (all slots of
//!   its kind are taken) registers the reservation in the writer, in the same
//!   hold of the lock of the slots. So no other put can take the next free
//!   slot between the look and the reservation. The reservation keeps the
//!   kind of that put (`large` or not).
//! - While it is registered, a put or a flush that is not the owner sees one
//!   slot fewer of that kind. The owner sees all slots. So the next slot that
//!   frees stays free for the owner.
//! - It ends at [`SlotReservation::release`], at the drop of the reservation
//!   (also at a panic), and when the front of the writer closes. Each end
//!   wakes the waiters for a slot. It never makes a wait longer: no new wait
//!   and no new timer. With two slots of a kind or more, other writers keep
//!   at least one slot. With one slot, they wait until the reservation ends.
//! - One reservation of a kind for each writer: a second owner does not
//!   register, and its put hands back as before.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::{Arc, PoisonError, Weak};

// The lock of a claim: a loom lock under `--cfg loom` (the models at the end
// of this file), else the std lock.
#[cfg(loom)]
use loom::sync::Mutex;
#[cfg(not(loom))]
use std::sync::Mutex;

/// The writer side of a reservation (the `Core` of a writer; a model in the
/// loom tests). It ends each reservation of a claim in its slots.
pub(crate) trait Keeper: Send + Sync {
    /// Ends each reservation of `claim` in these slots, as an event of the
    /// slot wait: the change, then the event count, then the wake, with no
    /// lost wake. The caller holds no lock of the keeper.
    fn unreserve(&self, claim: &Arc<Claim>);
}

/// The address of the data of a keeper (its identity; a pointer to a
/// `dyn` value also holds a vtable, which is not a part of the identity).
fn addr(k: &Arc<dyn Keeper>) -> *const () {
    Arc::as_ptr(k).cast::<()>()
}

/// The shared part of a reservation: the writer that has it now.
pub(crate) struct Claim {
    /// The writer whose slots keep this reservation (set when a put of the
    /// owner registers it). A weak link: the reservation does not keep a
    /// writer alive. The lock is never held while the slot lock is taken.
    at: Mutex<Option<Weak<dyn Keeper>>>,
}

impl Claim {
    /// Notes that the writer `keeper` keeps this reservation. The caller
    /// holds the slot lock of `keeper`; this takes only the lock of `at`.
    /// False when another writer keeps it: then `keeper` must not register
    /// it.
    pub(crate) fn note(&self, keeper: &Arc<dyn Keeper>) -> bool {
        let mut at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        match at.as_ref().and_then(Weak::upgrade) {
            Some(other) if addr(&other) != addr(keeper) => false,
            _ => {
                *at = Some(Arc::downgrade(keeper));
                true
            }
        }
    }
}

/// The reservation of each kind of slot of one writer (index 0: the slots of
/// the packs of many objects, 1: the large slots). It lives under the slot
/// lock of the writer (`Flight::reserved`).
#[derive(Default)]
pub(crate) struct Book([Option<Arc<Claim>>; 2]);

impl Book {
    /// True when a reservation of the kind `large` keeps one slot from the
    /// calling thread: one is registered, and the thread is not its owner.
    pub(crate) fn keeps(&self, large: bool) -> bool {
        self.0[usize::from(large)].as_ref().is_some_and(|c| !owns(c))
    }

    /// True when a reservation of the kind `large` is registered.
    pub(crate) fn is_registered(&self, large: bool) -> bool {
        self.0[usize::from(large)].is_some()
    }

    /// Registers `claim` for the kind `large` in the slots of `keeper`,
    /// when that kind has no reservation and no other writer keeps `claim`.
    /// The caller holds the slot lock of `keeper` and found no free slot of
    /// that kind. No wake: a reservation only keeps a slot.
    pub(crate) fn register(&mut self, large: bool, claim: Arc<Claim>, keeper: &Arc<dyn Keeper>) {
        let k = usize::from(large);
        if self.0[k].is_none() && claim.note(keeper) {
            self.0[k] = Some(claim);
        }
    }

    /// Ends each reservation of `claim`; true when one ended. The caller
    /// holds the slot lock, and on true counts an event and wakes the slot
    /// waiters.
    pub(crate) fn end(&mut self, claim: &Arc<Claim>) -> bool {
        let mut ended = false;
        for r in &mut self.0 {
            if r.as_ref().is_some_and(|c| Arc::ptr_eq(c, claim)) {
                *r = None;
                ended = true;
            }
        }
        ended
    }

    /// Ends all reservations (the front closes). The caller wakes the slot
    /// waiters.
    pub(crate) fn clear(&mut self) {
        self.0 = [None, None];
    }
}

#[cfg(not(loom))]
thread_local! {
    /// The reservation of the calling thread (see [`SlotReservation::enter`]).
    static OWNER: RefCell<Option<Arc<Claim>>> = const { RefCell::new(None) };
}

// A loom model runs its threads on one OS thread: the value of each model
// thread is a loom thread local.
#[cfg(loom)]
loom::thread_local! {
    static OWNER: RefCell<Option<Arc<Claim>>> = RefCell::new(None);
}

/// The reservation of the calling thread, if it is in an owner scope.
pub(crate) fn current() -> Option<Arc<Claim>> {
    OWNER.with(|o| o.borrow().clone())
}

/// True when the calling thread is in the owner scope of `claim`.
pub(crate) fn owns(claim: &Arc<Claim>) -> bool {
    OWNER.with(|o| o.borrow().as_ref().is_some_and(|c| Arc::ptr_eq(c, claim)))
}

/// The next free upload slot of a writer, kept for the owner (see the module
/// doc). The value comes from the caller; it is not a setting of the store.
#[doc(hidden)]
pub struct SlotReservation {
    claim: Arc<Claim>,
}

impl SlotReservation {
    /// A reservation that no writer keeps yet.
    #[allow(clippy::new_without_default, reason = "a reservation is made on purpose, one for each retry")]
    pub fn new() -> SlotReservation {
        SlotReservation { claim: Arc::new(Claim { at: Mutex::new(None) }) }
    }

    /// Start the owner scope on the calling thread. The scope is RAII: its
    /// drop gives back the scope before it, also at a panic. Scopes nest. A
    /// scope stays on its thread.
    pub fn enter(&self) -> OwnerScope {
        OwnerScope { before: OWNER.with(|o| o.replace(Some(Arc::clone(&self.claim)))), _thread: PhantomData }
    }

    /// Ends the reservation: the writer that keeps it gives its slot to all
    /// puts again, and wakes the waiters for a slot. Nothing happens when no
    /// writer keeps it. A later put of the owner can register it again.
    pub fn release(&self) {
        let at = self.claim.at.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(keeper) = at.and_then(|w| w.upgrade()) {
            keeper.unreserve(&self.claim);
        }
    }
}

impl Drop for SlotReservation {
    fn drop(&mut self) {
        self.release();
    }
}

/// The owner scope of a [`SlotReservation`] on one thread.
#[doc(hidden)]
#[must_use = "the drop of the scope ends the owner scope"]
pub struct OwnerScope {
    /// The reservation of the thread before this scope.
    before: Option<Arc<Claim>>,
    /// The value is a value of the thread: the scope stays on its thread.
    _thread: PhantomData<*const ()>,
}

impl Drop for OwnerScope {
    fn drop(&mut self) {
        let before = self.before.take();
        OWNER.with(|o| *o.borrow_mut() = before);
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;

    #[test]
    fn a_thread_owns_a_reservation_only_in_its_scope() {
        let r = SlotReservation::new();
        assert!(!owns(&r.claim));
        assert!(current().is_none());
        {
            let _scope = r.enter();
            assert!(owns(&r.claim));
            let other = std::thread::scope(|s| s.spawn(|| owns(&r.claim)).join().unwrap());
            assert!(!other, "the scope stays on its thread");
        }
        assert!(!owns(&r.claim));
    }

    #[test]
    fn scopes_nest_and_give_back_the_scope_before_them() {
        let (a, b) = (SlotReservation::new(), SlotReservation::new());
        let _outer = a.enter();
        {
            let _inner = b.enter();
            assert!(owns(&b.claim) && !owns(&a.claim));
        }
        assert!(owns(&a.claim) && !owns(&b.claim));
    }

    #[test]
    fn a_release_of_a_reservation_that_no_writer_keeps_does_nothing() {
        let r = SlotReservation::new();
        r.release();
        assert!(r.claim.at.lock().unwrap().is_none());
    }
}

/// Loom models of the slot reservation (plan 71-18). Run only with
/// `--cfg loom` (`scripts/safety/model.sh`). loom waits never time out, so a
/// lost wake is a deadlock that loom reports.
///
/// The models run the code of this file as it is: [`SlotReservation`] (its
/// release and its drop), the owner scope, [`Claim::note`] and [`Book`].
/// The writer side is [`ModelCore`], a small copy of the rules of `Core`
/// that this file does not own: the slot lock is held from the check to the
/// wait (`Writer::slot_turn`), and each end of a reservation, each upload
/// end and the close change the state, count an event, let the lock go and
/// then wake all waiters (`Core::unreserve`, `Writer::set_closing`).
#[cfg(all(test, loom))]
mod loom_tests {
    use super::*;
    use loom::sync::Condvar;

    /// The slots of the kind of the models: one.
    const SLOTS: usize = 1;

    /// The slot state of a writer under its slot lock (`Flight`).
    #[derive(Default)]
    struct Slots {
        taken: usize,
        book: Book,
        events: u64,
    }

    /// The writer side of the models (see the module doc).
    struct ModelCore {
        flight: Mutex<Slots>,
        slot: Condvar,
    }

    impl Keeper for ModelCore {
        fn unreserve(&self, claim: &Arc<Claim>) {
            let mut fl = self.flight.lock().unwrap();
            if fl.book.end(claim) {
                fl.events += 1;
                drop(fl);
                self.slot.notify_all();
            }
        }
    }

    impl ModelCore {
        /// A writer whose `taken` slots hold uploads.
        fn new(taken: usize) -> Arc<ModelCore> {
            Arc::new(ModelCore { flight: Mutex::new(Slots { taken, ..Slots::default() }), slot: Condvar::new() })
        }

        /// A put of a thread that is not the owner: it waits, with the lock
        /// held from the check to the wait, until a slot is free for it,
        /// and takes it.
        fn take_slot(&self) {
            let mut fl = self.flight.lock().unwrap();
            while fl.taken + usize::from(fl.book.keeps(false)) >= SLOTS {
                fl = self.slot.wait(fl).unwrap();
            }
            fl.taken += 1;
        }

        /// An upload ends: its slot is free, an event, a wake.
        fn upload_end(&self) {
            let mut fl = self.flight.lock().unwrap();
            fl.taken -= 1;
            fl.events += 1;
            drop(fl);
            self.slot.notify_all();
        }

        /// The front closes (`Writer::set_closing(true)`): no reservation
        /// stays, an event, a wake.
        fn close(&self) {
            let mut fl = self.flight.lock().unwrap();
            fl.book.clear();
            fl.events += 1;
            drop(fl);
            self.slot.notify_all();
        }

        /// The hand-back of a put of the calling thread in `slot_turn`: no
        /// slot is free, and the thread is in an owner scope, so the
        /// reservation of the scope registers in the same hold of the lock.
        fn hand_back(self: &Arc<Self>) {
            let mut fl = self.flight.lock().unwrap();
            if fl.taken >= SLOTS
                && let Some(claim) = current()
            {
                let keeper: Arc<dyn Keeper> = Arc::clone(self) as Arc<dyn Keeper>;
                fl.book.register(false, claim, &keeper);
            }
        }

        fn registered(&self) -> bool {
            self.flight.lock().unwrap().book.is_registered(false)
        }
    }

    /// How a model ends the reservation.
    #[derive(Clone, Copy)]
    enum End {
        Release,
        Drop,
        Close,
    }

    /// The owner registered its reservation while the one slot holds an
    /// upload. Then, in all orders: the upload ends, a writer that is not
    /// the owner waits for the slot, and the reservation ends by `end`. The
    /// writer always gets the slot (an end that does not wake it is a
    /// deadlock), and no reservation stays.
    fn a_writer_gets_the_kept_slot_when(end: End) {
        loom::model(move || {
            let core = ModelCore::new(1);
            let r = SlotReservation::new();
            {
                let _owner = r.enter();
                core.hand_back();
            }
            assert!(core.registered(), "the hand-back of the owner registered its reservation");
            let writer = {
                let core = Arc::clone(&core);
                loom::thread::spawn(move || core.take_slot())
            };
            let upload = {
                let core = Arc::clone(&core);
                loom::thread::spawn(move || core.upload_end())
            };
            let r = match end {
                End::Release => {
                    r.release();
                    Some(r)
                }
                End::Drop => {
                    drop(r);
                    None
                }
                End::Close => {
                    core.close();
                    Some(r)
                }
            };
            writer.join().unwrap();
            upload.join().unwrap();
            assert!(!core.registered(), "a reservation stayed after its end");
            assert_eq!(core.flight.lock().unwrap().taken, 1, "the writer has the slot");
            // A release after the end (the drop of a released or closed
            // reservation) changes nothing.
            drop(r);
            assert!(!core.registered());
        });
    }

    #[test]
    fn loom_a_release_wakes_the_writer_that_waits_for_the_kept_slot() {
        a_writer_gets_the_kept_slot_when(End::Release);
    }

    #[test]
    fn loom_the_drop_of_a_reservation_wakes_the_writer_that_waits_for_the_kept_slot() {
        a_writer_gets_the_kept_slot_when(End::Drop);
    }

    #[test]
    fn loom_the_close_of_the_front_wakes_the_writer_that_waits_for_the_kept_slot() {
        a_writer_gets_the_kept_slot_when(End::Close);
    }

    /// Two owners hand back at the same time in one writer, and both keep
    /// their reservation: exactly one registers, in all orders. After both
    /// reservations dropped, a writer gets the slot when the upload ends.
    #[test]
    fn loom_one_reservation_of_a_kind_for_each_writer() {
        loom::model(|| {
            let core = ModelCore::new(1);
            let owner = |core: Arc<ModelCore>| {
                loom::thread::spawn(move || {
                    let r = SlotReservation::new();
                    {
                        let _owner = r.enter();
                        core.hand_back();
                    }
                    let mine = core.flight.lock().unwrap().book.0[0].as_ref().is_some_and(|c| Arc::ptr_eq(c, &r.claim));
                    let noted = r.claim.at.lock().unwrap().is_some();
                    assert_eq!(mine, noted, "a claim is noted only by the writer that registered it");
                    // The reservation lives on until both owners are checked.
                    (mine, r)
                })
            };
            let (a, b) = (owner(Arc::clone(&core)), owner(Arc::clone(&core)));
            let ((a, ra), (b, rb)) = (a.join().unwrap(), b.join().unwrap());
            assert!(a ^ b, "exactly one reservation of the kind registers in one writer (a {a}, b {b})");
            drop((ra, rb));
            assert!(!core.registered(), "the drop of the owners left a reservation");
            core.upload_end();
            core.take_slot();
        });
    }
}
