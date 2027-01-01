// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// EXTERNAL.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c and external.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The signals between the CPUs of a machine.
//!
//! Each CPU has a [`Port`]. A different CPU puts a signal into the port, and does not change
//! the state of the CPU. The CPU that owns the port does the work between two instructions.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Work that a CPU must do before the next instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Starts the CPU, if it is stopped.
    Start,
    /// Stops the CPU.
    Stop,
    /// Does a restart interruption.
    Restart,
    /// Stops the CPU, and writes its registers to the usual place in main storage.
    StopAndStoreStatus,
    /// Does an initial CPU reset.
    InitialReset,
    /// Does a CPU reset.
    Reset,
    /// Changes the prefix. The parameter is the absolute address of the prefix area.
    SetPrefix(u64),
    /// Writes the registers to an absolute address.
    StoreStatus(u64),
    /// Writes the vector registers to an absolute address.
    StoreAdditionalStatus(u64),
    /// Writes the registers to two absolute addresses. The second area contains all
    /// floating-point registers.
    StoreExtendedStatus(u64, u64),
}

impl Order {
    /// Returns true if the CPU accepts the order when it did not complete a different one.
    fn is_reset(self) -> bool {
        matches!(self, Self::InitialReset | Self::Reset)
    }

    /// Returns true if the CPU accepts the order only in the stopped state.
    fn requires_stopped_cpu(self) -> bool {
        matches!(
            self,
            Self::SetPrefix(_)
                | Self::StoreStatus(_)
                | Self::StoreAdditionalStatus(_)
                | Self::StoreExtendedStatus(..)
        )
    }
}

/// The status bits that tell why a CPU did not accept a signal.
pub mod status {
    /// The CPU does not execute instructions.
    pub const NOT_RUNNING: u32 = 0x400;
    /// The signal is not permitted in the current state of the CPU.
    pub const INCORRECT_STATE: u32 = 0x200;
    /// The parameter is not correct.
    pub const INVALID_PARAMETER: u32 = 0x100;
    /// An external call is pending.
    pub const EXTERNAL_CALL_PENDING: u32 = 0x80;
    /// The CPU is stopped.
    pub const STOPPED: u32 = 0x40;
    /// The CPU does not have this function.
    pub const INVALID_ORDER: u32 = 0x02;
}

/// The response of the CPU that a signal addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    /// The CPU accepted the signal.
    Accepted,
    /// The CPU did not accept the signal, or the signal requests the status. See
    /// [`status`].
    Status(u32),
    /// The CPU did not complete an order from before.
    Busy,
    /// No CPU has this address.
    NotOperational,
}

impl Response {
    /// Makes a response from status bits.
    ///
    /// - `bits`: the status bits. The value zero means that the CPU accepted the signal.
    pub fn from_status(bits: u32) -> Self {
        if bits == 0 { Self::Accepted } else { Self::Status(bits) }
    }
}

/// The state that decides if a CPU accepts a conditional emergency signal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    /// The PSW prevents external or I/O interruptions, or it is a wait state with an
    /// address.
    pub is_receptive: bool,
    /// The CPU is in the wait state.
    pub is_waiting: bool,
    /// The numbers of the primary and the secondary address space.
    pub spaces: [u16; 2],
}

impl Activity {
    const RECEPTIVE: u64 = 1 << 32;
    const WAITING: u64 = 1 << 33;

    /// Puts the data into one number. Thus the CPU changes all of it at the same time.
    fn encode(self) -> u64 {
        let [primary, secondary] = self.spaces.map(u64::from);
        let flag = |is_on: bool, bit| if is_on { bit } else { 0 };
        flag(self.is_receptive, Self::RECEPTIVE)
            | flag(self.is_waiting, Self::WAITING)
            | primary << 16
            | secondary
    }

    /// Does the opposite of [`Activity::encode`].
    ///
    /// - `bits`: the number.
    fn decode(bits: u64) -> Self {
        Self {
            is_receptive: bits & Self::RECEPTIVE != 0,
            is_waiting: bits & Self::WAITING != 0,
            spaces: [(bits >> 16) as u16, bits as u16],
        }
    }

    /// Returns true if a CPU must accept a conditional emergency signal.
    ///
    /// - `space`: the address-space number in the signal.
    fn permits(self, space: u16) -> bool {
        self.is_receptive || !self.is_waiting && self.spaces.contains(&space)
    }
}

/// A bit for each type of signal in a mailbox. A CPU can thus examine its mailbox without a
/// lock.
mod flag {
    pub const ORDER: u8 = 1;
    pub const EMERGENCY: u8 = 2;
    pub const EXTERNAL_CALL: u8 = 4;
}

/// The data that a lock protects.
#[derive(Debug, Default)]
struct Contents {
    order: Option<Order>,
    /// The CPU does an order now.
    is_busy: bool,
    is_operating: bool,
    /// The addresses of the CPUs that sent an emergency signal.
    emergencies: BTreeSet<u16>,
    /// The address of the CPU that sent an external call.
    external_call: Option<u16>,
    /// A signal arrived after the last call of [`Port::acknowledge`].
    has_news: bool,
}

/// The signals to one CPU. Each CPU has its own host cache line.
#[derive(Debug, Default)]
#[repr(align(64))]
struct Mailbox {
    /// See [`flag`].
    flags: AtomicU8,
    /// See [`Activity::encode`].
    activity: AtomicU64,
    contents: Mutex<Contents>,
    arrived: Condvar,
}

impl Mailbox {
    /// Returns the data.
    fn lock(&self) -> MutexGuard<'_, Contents> {
        self.contents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the CPU that its mailbox contains a new signal.
    ///
    /// - `contents`: the data.
    /// - `flag`: the type of the signal, or zero.
    fn announce(&self, contents: &mut Contents, flag: u8) {
        self.flags.fetch_or(flag, Ordering::Release);
        contents.has_news = true;
        self.arrived.notify_all();
    }

    /// Removes a type of signal.
    ///
    /// - `flag`: the type.
    fn remove(&self, flag: u8) {
        self.flags.fetch_and(!flag, Ordering::Release);
    }
}

/// The CPUs that can send signals to each other.
#[derive(Debug, Default)]
pub struct SignalGroup {
    mailboxes: Mutex<BTreeMap<u16, Arc<Mailbox>>>,
}

impl SignalGroup {
    /// Adds a CPU to the group. It stays in the group until the caller drops the port. A new
    /// port with the same address replaces the old one.
    ///
    /// - `group`: the group.
    /// - `address`: the address of the CPU.
    pub fn join(group: &Arc<Self>, address: u16) -> Port {
        let mailbox = Arc::new(Mailbox::default());
        group.lock().insert(address, Arc::clone(&mailbox));
        Port { group: Arc::clone(group), address, mailbox }
    }

    /// Returns the mailboxes.
    fn lock(&self) -> MutexGuard<'_, BTreeMap<u16, Arc<Mailbox>>> {
        self.mailboxes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the addresses of the CPUs, in ascending sequence.
    pub fn addresses(&self) -> Vec<u16> {
        self.lock().keys().copied().collect()
    }

    /// Returns true if a CPU did not acknowledge its last signal.
    pub fn has_news(&self) -> bool {
        self.lock().values().any(|mailbox| mailbox.lock().has_news)
    }

    /// Ends the current call of [`Port::wait`] for each CPU.
    pub fn wake_all(&self) {
        for mailbox in self.lock().values() {
            mailbox.announce(&mut mailbox.lock(), 0);
        }
    }

    /// Sends an order from the operator.
    ///
    /// - `to`: the address of the CPU that must receive it.
    /// - `order`: the order. Its parameters must be correct.
    pub fn order(&self, to: u16, order: Order) -> Response {
        self.send(to, order.is_reset(), |mailbox, contents| {
            if order.requires_stopped_cpu() && contents.is_operating {
                return Response::Status(status::INCORRECT_STATE);
            }
            contents.order = Some(order);
            mailbox.announce(contents, flag::ORDER);
            Response::Accepted
        })
    }

    /// Returns true if a CPU is in the operating state. The result is `None` if the CPU does
    /// not exist.
    ///
    /// - `address`: the address of the CPU.
    pub fn is_operating(&self, address: u16) -> Option<bool> {
        self.lock().get(&address).map(|mailbox| mailbox.lock().is_operating)
    }

    /// Does a function with the mailbox of a CPU. The response is different if the CPU does
    /// not exist, or if it did not complete an order.
    ///
    /// - `address`: the address of the CPU.
    /// - `can_replace_order`: the function is also permitted if the CPU has an order.
    /// - `send`: the function.
    fn send(
        &self,
        address: u16,
        can_replace_order: bool,
        send: impl FnOnce(&Mailbox, &mut Contents) -> Response,
    ) -> Response {
        let Some(mailbox) = self.lock().get(&address).cloned() else {
            return Response::NotOperational;
        };
        let mut contents = mailbox.lock();
        if !can_replace_order && (contents.is_busy || contents.order.is_some()) {
            return Response::Busy;
        }
        send(&mailbox, &mut contents)
    }
}

/// The connection of one CPU to its [`SignalGroup`].
#[derive(Debug)]
pub struct Port {
    group: Arc<SignalGroup>,
    address: u16,
    mailbox: Arc<Mailbox>,
}

/// The functions that send a signal. In each of them, `to` is the address of the CPU that
/// must receive it. This can be the same CPU.
impl Port {
    /// Requests the status of a CPU.
    ///
    /// - `to`: see above.
    pub fn sense(&self, to: u16) -> Response {
        self.group.send(to, false, |_, contents| {
            let mut bits = 0;
            if contents.external_call.is_some() {
                bits |= status::EXTERNAL_CALL_PENDING;
            }
            if !contents.is_operating {
                bits |= status::STOPPED;
            }
            Response::from_status(bits)
        })
    }

    /// Examines if a CPU executes instructions.
    ///
    /// - `to`: see above.
    pub fn sense_running(&self, to: u16) -> Response {
        self.group.send(to, true, |_, contents| {
            Response::from_status(if contents.is_operating { 0 } else { status::NOT_RUNNING })
        })
    }

    /// Requests an external interruption. Only one of these signals can be pending.
    ///
    /// - `to`: see above.
    pub fn external_call(&self, to: u16) -> Response {
        self.group.send(to, false, |mailbox, contents| {
            if contents.external_call.is_some() {
                return Response::Status(status::EXTERNAL_CALL_PENDING);
            }
            contents.external_call = Some(self.address);
            mailbox.announce(contents, flag::EXTERNAL_CALL);
            Response::Accepted
        })
    }

    /// Requests an external interruption. One signal from each CPU can be pending.
    ///
    /// - `to`: see above.
    /// - `space`: if this is an address-space number, the CPU accepts the signal only in some
    ///   states. See [`Activity`].
    pub fn emergency(&self, to: u16, space: Option<u16>) -> Response {
        self.group.send(to, false, |mailbox, contents| {
            let activity = Activity::decode(mailbox.activity.load(Ordering::Acquire));
            if space.is_some_and(|space| !activity.permits(space)) {
                return Response::Status(status::INCORRECT_STATE);
            }
            contents.emergencies.insert(self.address);
            mailbox.announce(contents, flag::EMERGENCY);
            Response::Accepted
        })
    }

    /// Sends an order.
    ///
    /// - `to`: see above.
    /// - `order`: the order. Its parameters must be correct.
    pub fn order(&self, to: u16, order: Order) -> Response {
        self.group.order(to, order)
    }
}

/// The functions for the CPU that owns the port.
impl Port {
    /// Returns the address of the CPU.
    pub fn address(&self) -> u16 {
        self.address
    }

    /// Returns true if the CPU has an order.
    #[inline]
    pub fn has_order(&self) -> bool {
        self.has(flag::ORDER)
    }

    /// Returns true if an emergency signal is pending.
    #[inline]
    pub fn has_emergency(&self) -> bool {
        self.has(flag::EMERGENCY)
    }

    /// Returns true if an external call is pending.
    #[inline]
    pub fn has_external_call(&self) -> bool {
        self.has(flag::EXTERNAL_CALL)
    }

    /// Returns true if the mailbox contains a type of signal.
    ///
    /// - `flag`: the type.
    #[inline(always)]
    fn has(&self, flag: u8) -> bool {
        self.mailbox.flags.load(Ordering::Acquire) & flag != 0
    }

    /// Removes the order from the mailbox. The CPU is busy until it calls
    /// [`Port::complete_order`].
    pub fn take_order(&self) -> Option<Order> {
        let mut contents = self.mailbox.lock();
        self.mailbox.remove(flag::ORDER);
        let order = contents.order.take();
        contents.is_busy = order.is_some();
        order
    }

    /// Tells the other CPUs that the CPU completed its order.
    pub fn complete_order(&self) {
        self.mailbox.lock().is_busy = false;
    }

    /// Removes one emergency signal, and returns the address of its sender.
    pub fn take_emergency(&self) -> Option<u16> {
        let mut contents = self.mailbox.lock();
        let sender = contents.emergencies.pop_first();
        if contents.emergencies.is_empty() {
            self.mailbox.remove(flag::EMERGENCY);
        }
        sender
    }

    /// Removes the external call, and returns the address of its sender.
    pub fn take_external_call(&self) -> Option<u16> {
        let mut contents = self.mailbox.lock();
        self.mailbox.remove(flag::EXTERNAL_CALL);
        contents.external_call.take()
    }

    /// Removes all requests for interruptions.
    pub fn clear_interruptions(&self) {
        let mut contents = self.mailbox.lock();
        self.mailbox.remove(flag::EMERGENCY | flag::EXTERNAL_CALL);
        contents.emergencies.clear();
        contents.external_call = None;
    }

    /// Tells the other CPUs if this CPU is in the operating state or the stopped state.
    ///
    /// - `is_operating`: true for the operating state.
    pub fn set_operating(&self, is_operating: bool) {
        self.mailbox.lock().is_operating = is_operating;
    }

    /// Tells the other CPUs about the state of this CPU. This is a fast function.
    ///
    /// - `activity`: the state.
    #[inline]
    pub fn publish(&self, activity: Activity) {
        self.mailbox.activity.store(activity.encode(), Ordering::Release);
    }

    /// Tells the group that the CPU examines its mailbox now. Call this before the CPU
    /// executes instructions.
    pub fn acknowledge(&self) {
        self.mailbox.lock().has_news = false;
    }

    /// Returns true if all other CPUs of the machine are in the stopped state.
    pub fn is_alone(&self) -> bool {
        let others = self.group.lock();
        let mut others = others.values().filter(|other| !Arc::ptr_eq(other, &self.mailbox));
        others.all(|other| {
            let contents = other.lock();
            !contents.is_operating && contents.order.is_none() && !contents.is_busy
        })
    }

    /// Waits until a signal arrives, or until the time limit. It returns immediately if a
    /// signal came after the last call of [`Port::acknowledge`].
    ///
    /// - `limit`: the time limit.
    pub fn wait(&self, limit: Duration) {
        let contents = self.mailbox.lock();
        let result =
            self.mailbox.arrived.wait_timeout_while(contents, limit, |contents| !contents.has_news);
        drop(result.unwrap_or_else(PoisonError::into_inner));
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        let mut mailboxes = self.group.lock();
        // A new CPU can have the same address.
        if mailboxes.get(&self.address).is_some_and(|other| Arc::ptr_eq(other, &self.mailbox)) {
            mailboxes.remove(&self.address);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use super::*;

    /// Makes two connected CPUs.
    fn ports() -> (Port, Port) {
        let group = Arc::new(SignalGroup::default());
        (SignalGroup::join(&group, 0), SignalGroup::join(&group, 1))
    }

    #[test]
    fn a_cpu_is_busy_until_it_completes_an_order() {
        let (first, second) = ports();
        assert_eq!(first.order(1, Order::Start), Response::Accepted);
        assert_eq!(first.sense(1), Response::Busy);
        assert_eq!(second.take_order(), Some(Order::Start));
        assert_eq!(first.external_call(1), Response::Busy);
        // A reset is possible at all times, and the CPU does not lose it.
        assert_eq!(first.order(1, Order::Reset), Response::Accepted);
        second.complete_order();
        assert!(second.has_order());
        assert_eq!(second.take_order(), Some(Order::Reset));
        second.complete_order();
        assert_eq!(first.sense(1), Response::Status(status::STOPPED));
        assert!(!second.has_order());
    }

    #[test]
    fn some_orders_need_a_stopped_cpu() {
        let (first, second) = ports();
        second.set_operating(true);
        let response = first.order(1, Order::SetPrefix(0));
        assert_eq!(response, Response::Status(status::INCORRECT_STATE));
        second.set_operating(false);
        assert_eq!(first.order(1, Order::SetPrefix(0)), Response::Accepted);
    }

    #[test]
    fn each_cpu_can_have_an_emergency_signal_pending() {
        let (first, second) = ports();
        for sender in [&second, &first, &second] {
            assert_eq!(sender.emergency(0, None), Response::Accepted);
        }
        assert_eq!([(); 3].map(|()| first.take_emergency()), [Some(0), Some(1), None]);
        assert!(!first.has_emergency());
    }

    #[test]
    fn the_state_decides_about_a_conditional_signal() {
        let (first, second) = ports();
        let activity = Activity { spaces: [5, 6], ..Activity::default() };
        second.publish(activity);
        assert_eq!(first.emergency(1, Some(7)), Response::Status(status::INCORRECT_STATE));
        assert_eq!(first.emergency(1, Some(6)), Response::Accepted);
        second.publish(Activity { is_waiting: true, ..activity });
        assert_eq!(first.emergency(1, Some(6)), Response::Status(status::INCORRECT_STATE));
        second.publish(Activity { is_receptive: true, ..activity });
        assert_eq!(first.emergency(1, Some(7)), Response::Accepted);
    }

    #[test]
    fn a_cpu_that_is_gone_is_not_operational() {
        let (first, second) = ports();
        let replacement = SignalGroup::join(&first.group, 1);
        drop(second);
        assert_eq!(first.sense(1), Response::Status(status::STOPPED));
        drop(replacement);
        assert_eq!(first.sense(1), Response::NotOperational);
    }

    #[test]
    fn a_signal_ends_a_wait() {
        let (first, second) = ports();
        let limit = Duration::from_secs(60);
        let begin = Instant::now();
        thread::scope(|scope| {
            scope.spawn(|| second.wait(limit));
            first.external_call(1);
        });
        assert!(begin.elapsed() < limit);
        assert!(first.group.has_news());
        second.acknowledge();
        assert!(!first.group.has_news());
    }
}
