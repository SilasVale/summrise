//! The audit seam: the one projection the broker hands to whatever records it.
//!
//! The trait carries a [`BrokerAudit`] and nothing else, so an implementation cannot widen what a
//! broker call exposes to the audit log.

use super::BrokerAudit;

pub trait AuditSink: Send + Sync {
    fn record(&self, audit: BrokerAudit);
}
