//! System under test of the rust-cargo retention fixture, checked against
//! `../retention.intent`.
//!
//! `RETENTION_DEMO_BUGGY=1` injects a defect (pinned and failed backups are
//! deleted too); the acceptance report must attribute it to `Reclaim/kept`
//! and `Reclaim/failed_kept`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub expired: bool,
    pub pinned: bool,
    pub failed: bool,
    pub deleted: bool,
}

/// Deletes an expired backup that is neither pinned nor failed.
pub fn reclaim(b: &mut Backup) {
    b.deleted = if std::env::var_os("RETENTION_DEMO_BUGGY").is_some_and(|v| v == "1") {
        b.expired
    } else {
        b.expired && !b.pinned && !b.failed
    };
}
