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
use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::writer::Core;

/// The shared part of a reservation: the writer that has it now.
pub(crate) struct Claim {
    /// The writer whose slots keep this reservation (set when a put of the
    /// owner registers it). A weak link: the reservation does not keep a
    /// writer alive. The lock is never held while the slot lock is taken.
    at: Mutex<Option<Weak<Core>>>,
}

impl Claim {
    /// Notes that the writer `core` keeps this reservation. The caller
    /// holds the slot lock of `core`; this takes only the lock of `at`.
    /// False when another writer keeps it: then `core` must not register it.
    pub(crate) fn note(&self, core: &Arc<Core>) -> bool {
        let mut at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        match at.as_ref().and_then(Weak::upgrade) {
            Some(other) if !Arc::ptr_eq(&other, core) => false,
            _ => {
                *at = Some(Arc::downgrade(core));
                true
            }
        }
    }
}

thread_local! {
    /// The reservation of the calling thread (see [`SlotReservation::enter`]).
    static OWNER: RefCell<Option<Arc<Claim>>> = const { RefCell::new(None) };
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
        if let Some(core) = at.and_then(|w| w.upgrade()) {
            core.unreserve(&self.claim);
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

#[cfg(test)]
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
