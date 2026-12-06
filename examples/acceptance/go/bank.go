// Package bank is the system under test of the go-test transfer fixture:
// the same in-memory bank as ../bank_demo.py, checked against the same
// ../transfer.intent.
//
// BANK_DEMO_BUGGY=1 injects a defect (one unit too much is debited); the
// acceptance report must attribute it to TransferSafe/debit.
package bank

import (
	"errors"
	"fmt"
	"os"
)

// ErrRejected wraps every rejection; the binding checks it with errors.Is.
var ErrRejected = errors.New("transfer rejected")

type Account struct {
	Owner   string
	Balance int64
	Active  bool
}

// Transfer moves amount from sender to receiver. A non-positive amount,
// insufficient funds or an inactive account is rejected and changes nothing.
func Transfer(sender, receiver *Account, amount int64) error {
	if amount <= 0 {
		return fmt.Errorf("%w: amount must be positive, got %d", ErrRejected, amount)
	}
	if sender.Balance < amount {
		return fmt.Errorf("%w: insufficient funds: balance=%d, amount=%d", ErrRejected, sender.Balance, amount)
	}
	if !(sender.Active && receiver.Active) {
		return fmt.Errorf("%w: both accounts must be active", ErrRejected)
	}
	debit := amount
	if os.Getenv("BANK_DEMO_BUGGY") == "1" {
		debit = amount + 1
	}
	sender.Balance -= debit
	receiver.Balance += amount
	return nil
}
