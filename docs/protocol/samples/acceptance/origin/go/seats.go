// Package seats is the implementation of ../seats.intent in Go. SEATS_DEMO
// chooses what goes wrong, see ../seats_demo.py.
package seats

import (
	"errors"
	"fmt"
	"os"
)

var mode = os.Getenv("SEATS_DEMO")

var ErrRefused = errors.New("not for sale")

type Show struct {
	open       bool
	free, sold int
}

type Desk struct{ reserved bool }

func OpenDesk() *Desk {
	if mode == "setup" {
		panic("the seat database is not running")
	}
	return &Desk{}
}

func (d *Desk) Show(fields map[string]any) *Show {
	if mode == "construct" {
		delete(fields, "sold")
	}
	return &Show{fields["open"].(bool), fields["free"].(int), fields["sold"].(int)}
}

func (d *Desk) Read(s *Show, field string) any {
	if (mode == "read" && !d.reserved) || (mode == "blind" && d.reserved) {
		panic(fmt.Sprintf("no column `%s`", field))
	}
	return map[string]any{"open": s.open, "free": s.free, "sold": s.sold}[field]
}

func (d *Desk) Reserve(s *Show, n int64) error {
	d.reserved = true
	seats := int(n)
	switch mode {
	case "noop":
		return nil
	case "call":
		panic("not implemented")
	case "other":
		return errors.New("the seat database did not answer")
	}
	allowed := (s.open || mode == "accepts") && 0 < seats && seats <= s.free
	if mode == "refuses" || !allowed {
		if mode == "half" {
			s.free--
		}
		return ErrRefused
	}
	s.free -= seats
	if mode == "wrong" {
		s.free--
	}
	s.sold += seats
	return nil
}

func (d *Desk) Close() {
	if mode == "teardown" {
		panic("the seat database is still busy")
	}
}
