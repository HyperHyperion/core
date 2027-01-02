// SPDX-License-Identifier: QPL-1.0
// CONFIG.C     (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2023
// Translated to Rust from config.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Devices that operate together, such as the two sides of a network adapter.

use std::any::Any;
use std::ops::Deref;
use std::sync::{Arc, Mutex, Weak};

use crate::ConfigurationError;
use crate::device::lock;

/// The parts that the devices of a group share.
struct Group<T> {
    shared: T,
    arguments: Vec<String>,
    /// For each device, true if the machine has it.
    members: Mutex<Vec<bool>>,
}

/// A group, without the type of its shared part.
type AnyGroup = Weak<dyn Any + Send + Sync>;

/// The groups of a machine.
///
/// The configuration has no name for a group. Thus a new device goes into the first group of its
/// type that is not complete. If there is none, it starts a new group.
#[derive(Default)]
pub struct Groups(Mutex<Vec<(&'static str, AnyGroup)>>);

impl Groups {
    /// Puts a new device into a group.
    ///
    /// - `name`: the name of the device type.
    /// - `size`: the number of devices in a complete group.
    /// - `arguments`: the arguments of the device, which are the same for all devices of a group.
    /// - `make`: makes the shared part for a new group.
    pub(crate) fn join<T: Send + Sync + 'static>(
        &self,
        name: &'static str,
        size: usize,
        arguments: &[String],
        make: impl FnOnce() -> Result<T, ConfigurationError>,
    ) -> Result<Member<T>, ConfigurationError> {
        let mut groups = lock(&self.0);
        groups.retain(|(_, group)| group.strong_count() > 0);
        for group in groups.iter().filter(|(other, _)| *other == name) {
            let group = group.1.upgrade().and_then(|group| group.downcast::<Group<T>>().ok());
            let Some(group) = group else { continue };
            let free = lock(&group.members).iter().position(|is_used| !is_used);
            if let Some(index) = free {
                if group.arguments != arguments {
                    return Err(ConfigurationError::OtherGroup);
                }
                return Ok(Member::new(group, index));
            }
        }
        let group = Group {
            shared: make()?,
            arguments: arguments.to_vec(),
            members: Mutex::new(vec![false; size]),
        };
        let group = Arc::new(group);
        let any: Arc<dyn Any + Send + Sync> = group.clone();
        groups.push((name, Arc::downgrade(&any)));
        Ok(Member::new(group, 0))
    }
}

/// The place of one device in a group. The shared part exists until the last device goes away.
pub(crate) struct Member<T> {
    group: Arc<Group<T>>,
    index: usize,
}

impl<T> Member<T> {
    /// Puts a device into a group.
    ///
    /// - `group`: the group.
    /// - `index`: the position of the device, which must be free.
    fn new(group: Arc<Group<T>>, index: usize) -> Self {
        lock(&group.members)[index] = true;
        Self { group, index }
    }

    /// Returns true if the machine has all devices of the group.
    pub(crate) fn is_complete(&self) -> bool {
        lock(&self.group.members).iter().all(|is_used| *is_used)
    }

    /// Returns the shared part for the operator. It has no place in the group.
    pub(crate) fn share(&self) -> Shared<T> {
        Shared(Arc::clone(&self.group))
    }
}

/// The shared part of a group.
pub(crate) struct Shared<T>(Arc<Group<T>>);

impl<T> Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0.shared
    }
}

impl<T> Deref for Member<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.group.shared
    }
}

impl<T> Drop for Member<T> {
    fn drop(&mut self) {
        lock(&self.group.members)[self.index] = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_devices_of_a_group_share_one_part() {
        let groups = Groups::default();
        let arguments = ["a".to_owned()];
        let join = |name, value| groups.join(name, 2, &arguments, || Ok::<u32, _>(value)).unwrap();
        let (first, other) = (join("LCS", 1), join("CTCI", 2));
        assert!(!first.is_complete());
        let second = join("LCS", 3);
        assert!(first.is_complete());
        assert_eq!((*first, *second, *other), (1, 1, 2));
        assert_eq!((first.index, second.index, other.index), (0, 1, 0));
        // The group is complete. Thus the next device starts a new one.
        assert_eq!(*join("LCS", 4), 4);
        drop(first);
        let again = join("LCS", 5);
        assert_eq!((*again, again.index), (1, 0));
        drop((again, second));
        assert_eq!(*join("LCS", 6), 6);
    }

    #[test]
    fn the_arguments_of_a_group_must_be_the_same() {
        let groups = Groups::default();
        let _first = groups.join("LCS", 2, &[], || Ok(())).unwrap();
        let second = groups.join("LCS", 2, &["b".to_owned()], || Ok(()));
        assert!(matches!(second, Err(ConfigurationError::OtherGroup)));
    }
}
