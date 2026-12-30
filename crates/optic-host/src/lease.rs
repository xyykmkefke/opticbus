//! Priority lease arbitration for the single camera owner.
//!
//! Pure state machine: the pipe server feeds it requests and process-exit events;
//! the host reads `active_modality()` to drive the engine.

use optic_protocol::Modality;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub id: u64,
    pub pid: u32,
    pub modality: Modality,
    pub last_heartbeat_us: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcquireOutcome {
    /// Lease granted; `preempted` lists leases revoked to make room.
    Granted { lease_id: u64, preempted: Vec<Lease> },
    /// A higher-priority modality currently owns the camera.
    Yielded { active_modality: Modality, active_lease_id: u64 },
    /// Same priority owned by a different process.
    Busy { active_modality: Modality, active_lease_id: u64 },
}

pub struct LeaseTable {
    leases: Vec<Lease>,
    next_id: u64,
    heartbeat_timeout_us: u64,
}

impl LeaseTable {
    pub fn new(heartbeat_timeout_us: u64) -> Self {
        Self {
            leases: Vec::new(),
            next_id: 1,
            heartbeat_timeout_us,
        }
    }

    pub fn leases(&self) -> &[Lease] {
        &self.leases
    }

    fn highest(&self) -> Option<&Lease> {
        self.leases
            .iter()
            .max_by_key(|l| (l.modality.priority(), l.id))
    }

    pub fn active_modality(&self) -> Modality {
        self.highest().map(|l| l.modality).unwrap_or(Modality::Idle)
    }

    pub fn active_lease_id(&self) -> u64 {
        self.highest().map(|l| l.id).unwrap_or(0)
    }

    /// True when `pid` holds the currently active lease `lease_id`.
    pub fn owns_active(&self, pid: u32, lease_id: u64) -> bool {
        lease_id != 0
            && self.active_lease_id() == lease_id
            && self.leases.iter().any(|l| l.id == lease_id && l.pid == pid)
    }

    pub fn acquire(&mut self, pid: u32, modality: Modality, now_us: u64) -> AcquireOutcome {
        if modality == Modality::Idle {
            return AcquireOutcome::Granted {
                lease_id: 0,
                preempted: Vec::new(),
            };
        }

        if let Some(existing) = self
            .leases
            .iter_mut()
            .find(|l| l.pid == pid && l.modality == modality)
        {
            existing.last_heartbeat_us = now_us;
            return AcquireOutcome::Granted {
                lease_id: existing.id,
                preempted: Vec::new(),
            };
        }

        if let Some(active) = self.highest().cloned() {
            if modality.priority() < active.modality.priority() {
                return AcquireOutcome::Yielded {
                    active_modality: active.modality,
                    active_lease_id: active.id,
                };
            }
            if modality.priority() == active.modality.priority() && active.pid != pid {
                return AcquireOutcome::Busy {
                    active_modality: active.modality,
                    active_lease_id: active.id,
                };
            }
        }

        let mut preempted = Vec::new();
        self.leases.retain(|l| {
            if l.modality.priority() < modality.priority() {
                preempted.push(l.clone());
                false
            } else {
                true
            }
        });

        let id = self.next_id;
        self.next_id += 1;
        self.leases.push(Lease {
            id,
            pid,
            modality,
            last_heartbeat_us: now_us,
        });
        AcquireOutcome::Granted {
            lease_id: id,
            preempted,
        }
    }

    pub fn heartbeat(&mut self, pid: u32, lease_id: u64, now_us: u64) -> bool {
        match self
            .leases
            .iter_mut()
            .find(|l| l.pid == pid && l.id == lease_id)
        {
            Some(lease) => {
                lease.last_heartbeat_us = now_us;
                true
            }
            None => false,
        }
    }

    pub fn release(&mut self, pid: u32, lease_id: u64) -> bool {
        let before = self.leases.len();
        self.leases.retain(|l| !(l.pid == pid && l.id == lease_id));
        self.leases.len() != before
    }

    /// Remove leases whose heartbeat is older than the timeout.
    pub fn expire(&mut self, now_us: u64) -> Vec<Lease> {
        let timeout = self.heartbeat_timeout_us;
        let mut expired = Vec::new();
        self.leases.retain(|l| {
            if now_us.saturating_sub(l.last_heartbeat_us) > timeout {
                expired.push(l.clone());
                false
            } else {
                true
            }
        });
        expired
    }

    /// Remove every lease owned by a process that has exited.
    pub fn on_process_exit(&mut self, pid: u32) -> Vec<Lease> {
        let mut removed = Vec::new();
        self.leases.retain(|l| {
            if l.pid == pid {
                removed.push(l.clone());
                false
            } else {
                true
            }
        });
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn higher_priority_preempts_lower_and_reports_preempted() {
        let mut table = LeaseTable::new(1_000_000);
        let first = table.acquire(100, Modality::Guard, 10);
        let guard_id = match first {
            AcquireOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(table.active_modality(), Modality::Guard);

        let second = table.acquire(200, Modality::Hand, 20);
        match second {
            AcquireOutcome::Granted {
                lease_id,
                preempted,
            } => {
                assert_ne!(lease_id, guard_id);
                assert_eq!(preempted.len(), 1);
                assert_eq!(preempted[0].pid, 100);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(table.active_modality(), Modality::Hand);
        assert_eq!(table.leases().len(), 1);
    }

    #[test]
    fn lower_priority_is_yielded_to_active() {
        let mut table = LeaseTable::new(1_000_000);
        table.acquire(100, Modality::HeadEye, 10);
        match table.acquire(200, Modality::Guard, 20) {
            AcquireOutcome::Yielded {
                active_modality,
                active_lease_id,
            } => {
                assert_eq!(active_modality, Modality::HeadEye);
                assert!(active_lease_id > 0);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn same_priority_other_process_is_busy() {
        let mut table = LeaseTable::new(1_000_000);
        table.acquire(100, Modality::HeadEye, 10);
        assert!(matches!(
            table.acquire(200, Modality::HeadEye, 20),
            AcquireOutcome::Busy { .. }
        ));
    }

    #[test]
    fn acquire_is_idempotent_for_same_process_and_modality() {
        let mut table = LeaseTable::new(1_000_000);
        let id1 = match table.acquire(100, Modality::Hand, 10) {
            AcquireOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("unexpected {other:?}"),
        };
        let id2 = match table.acquire(100, Modality::Hand, 20) {
            AcquireOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(id1, id2);
        assert_eq!(table.leases().len(), 1);
    }

    #[test]
    fn heartbeat_keeps_lease_alive_and_expiry_reclaims_it() {
        let mut table = LeaseTable::new(1_000);
        let id = match table.acquire(100, Modality::HeadEye, 0) {
            AcquireOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("unexpected {other:?}"),
        };
        assert!(table.heartbeat(100, id, 900));
        assert!(table.expire(1_800).is_empty());
        let expired = table.expire(2_000);
        assert_eq!(expired.len(), 1);
        assert_eq!(table.active_modality(), Modality::Idle);
    }

    #[test]
    fn heartbeat_and_release_require_matching_pid() {
        let mut table = LeaseTable::new(1_000);
        let id = match table.acquire(100, Modality::Hand, 0) {
            AcquireOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("unexpected {other:?}"),
        };
        assert!(!table.heartbeat(999, id, 10));
        assert!(!table.release(999, id));
        assert_eq!(table.active_modality(), Modality::Hand);
        assert!(table.release(100, id));
        assert_eq!(table.active_modality(), Modality::Idle);
    }

    #[test]
    fn process_exit_drops_all_leases_and_restores_previous_modality() {
        let mut table = LeaseTable::new(1_000_000);
        table.acquire(100, Modality::HeadEye, 10);
        table.acquire(200, Modality::Hand, 20);
        assert_eq!(table.active_modality(), Modality::Hand);

        let removed = table.on_process_exit(200);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].pid, 200);
        // The hand lease preempted HeadEye, so nothing remains until the client re-acquires.
        assert_eq!(table.active_modality(), Modality::Idle);

        table.acquire(100, Modality::HeadEye, 30);
        assert_eq!(table.active_modality(), Modality::HeadEye);
    }

    #[test]
    fn same_priority_other_process_is_busy_without_disturbing_the_holder() {
        let mut table = LeaseTable::new(1_000_000);
        let id = match table.acquire(100, Modality::HeadEye, 10) {
            AcquireOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("unexpected {other:?}"),
        };
        for _ in 0..5 {
            match table.acquire(200, Modality::HeadEye, 20) {
                AcquireOutcome::Busy {
                    active_modality,
                    active_lease_id,
                } => {
                    assert_eq!(active_modality, Modality::HeadEye);
                    assert_eq!(active_lease_id, id);
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(table.leases().len(), 1);
        assert!(table.owns_active(100, id));
        assert!(!table.owns_active(200, id));
        // The loser gets the lease as soon as the holder releases it.
        assert!(table.release(100, id));
        match table.acquire(200, Modality::HeadEye, 30) {
            AcquireOutcome::Granted { lease_id, .. } => assert_ne!(lease_id, id),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(table.active_modality(), Modality::HeadEye);
    }

    #[test]
    fn rapid_acquire_release_jitter_keeps_the_table_consistent() {
        let mut table = LeaseTable::new(1_000_000);
        let mut last_id = 0u64;
        for round in 0..1000u64 {
            let now = round * 10;
            let id = match table.acquire(100, Modality::Hand, now) {
                AcquireOutcome::Granted { lease_id, .. } => lease_id,
                other => panic!("round {round}: unexpected {other:?}"),
            };
            assert!(id > last_id, "lease ids must be strictly increasing");
            last_id = id;
            assert_eq!(table.leases().len(), 1);
            assert_eq!(table.active_lease_id(), id);
            assert_eq!(table.active_modality(), Modality::Hand);
            assert!(table.heartbeat(100, id, now + 5));
            assert!(table.release(100, id));
            assert!(table.leases().is_empty());
            assert_eq!(table.active_modality(), Modality::Idle);
            assert_eq!(table.active_lease_id(), 0);
            // Releasing twice or heartbeating a stale id fails cleanly.
            assert!(!table.release(100, id));
            assert!(!table.heartbeat(100, id, now + 6));
        }
    }

    #[test]
    fn three_clients_contend_and_preempted_leases_are_not_restored() {
        let mut table = LeaseTable::new(1_000);
        // Guard -> preempted by HeadEye -> preempted by Hand.
        let g = match table.acquire(100, Modality::Guard, 10) {
            AcquireOutcome::Granted { lease_id, preempted } => {
                assert!(preempted.is_empty());
                lease_id
            }
            other => panic!("unexpected {other:?}"),
        };
        let h = match table.acquire(200, Modality::HeadEye, 20) {
            AcquireOutcome::Granted { lease_id, preempted } => {
                assert_eq!(preempted.len(), 1);
                assert_eq!(preempted[0].id, g);
                lease_id
            }
            other => panic!("unexpected {other:?}"),
        };
        let m = match table.acquire(300, Modality::Hand, 30) {
            AcquireOutcome::Granted { lease_id, preempted } => {
                assert_eq!(preempted.len(), 1);
                assert_eq!(preempted[0].id, h);
                lease_id
            }
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(table.leases().len(), 1);

        // The two losers cannot get a lease while Hand is active, and retrying creates nothing.
        for (pid, modality) in [(100, Modality::Guard), (200, Modality::HeadEye)] {
            for _ in 0..3 {
                match table.acquire(pid, modality, 40) {
                    AcquireOutcome::Yielded {
                        active_modality,
                        active_lease_id,
                    } => {
                        assert_eq!(active_modality, Modality::Hand);
                        assert_eq!(active_lease_id, m);
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
        assert_eq!(table.leases().len(), 1);
        assert!(table.owns_active(300, m));
        assert!(!table.owns_active(200, m));

        // Hand releases: the preempted leases stay gone, so the camera goes Idle.
        assert!(table.release(300, m));
        assert_eq!(table.active_modality(), Modality::Idle);

        // Now HeadEye wins again and Guard yields to it; expiry frees it for Guard.
        let h2 = match table.acquire(200, Modality::HeadEye, 50) {
            AcquireOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("unexpected {other:?}"),
        };
        assert!(matches!(
            table.acquire(100, Modality::Guard, 60),
            AcquireOutcome::Yielded { .. }
        ));
        // 1200 - 50 = 1150 > 1000, so the HeadEye lease has expired and Guard can take over.
        let expired = table.expire(1_200);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].id, h2);
        assert_eq!(table.active_modality(), Modality::Idle);
        assert!(matches!(
            table.acquire(100, Modality::Guard, 1_300),
            AcquireOutcome::Granted { .. }
        ));
        assert_eq!(table.active_modality(), Modality::Guard);
    }

    #[test]
    fn process_exit_and_expiry_are_independent_and_idempotent() {
        let mut table = LeaseTable::new(1_000);
        let a = match table.acquire(100, Modality::HeadEye, 0) {
            AcquireOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("unexpected {other:?}"),
        };
        // Exactly at the timeout the lease is still alive; one microsecond past it expires.
        assert!(table.expire(1_000).is_empty());
        let expired = table.expire(1_001);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].id, a);
        assert_eq!(table.active_modality(), Modality::Idle);
        // A crash event for a process whose lease already expired removes nothing.
        assert!(table.on_process_exit(100).is_empty());
        assert!(table.expire(5_000).is_empty());

        // Crash reclaim removes the lease, and repeating the event (or expiry) is a no-op.
        let b = match table.acquire(200, Modality::Hand, 6_000) {
            AcquireOutcome::Granted { lease_id, .. } => lease_id,
            other => panic!("unexpected {other:?}"),
        };
        let removed = table.on_process_exit(200);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].id, b);
        assert!(table.on_process_exit(200).is_empty());
        assert!(table.on_process_exit(999).is_empty());
        assert!(table.leases().is_empty());
        assert_eq!(table.active_modality(), Modality::Idle);
        assert!(table.expire(99_999).is_empty());
    }
}
