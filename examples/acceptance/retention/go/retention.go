// Package retention is the system under test of the go-test retention
// fixture, checked against ../retention.intent.
//
// RETENTION_DEMO_BUGGY=1 injects a defect (pinned and failed backups are
// deleted too); the acceptance report must attribute it to Reclaim/kept and
// Reclaim/failed_kept.
package retention

import "os"

type Backup struct {
	Expired bool
	Pinned  bool
	Failed  bool
	Deleted bool
}

// Reclaim deletes an expired backup that is neither pinned nor failed.
func Reclaim(b *Backup) {
	if os.Getenv("RETENTION_DEMO_BUGGY") == "1" {
		b.Deleted = b.Expired
		return
	}
	b.Deleted = b.Expired && !b.Pinned && !b.Failed
}
