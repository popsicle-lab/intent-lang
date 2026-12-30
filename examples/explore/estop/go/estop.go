// Package estop is the system under test of the emergency stop example, see
// ../estop.intent. ESTOP_DEMO_BUGGY=1 makes the device obey whatever arrives
// last instead of whatever was sent last.
package estop

import (
	"errors"
	"os"
)

type Command int

const (
	Stop Command = iota
	Release
)

type Console struct {
	Target    int
	Seq       int
	WantsStop bool
}

type ControlMessage struct {
	Device  int
	Command Command
	Seq     int
}

type Device struct {
	ID      int
	Stopped bool
	LastSeq int
}

// ErrStale rejects a request older than one already obeyed.
var ErrStale = errors.New("stale request")

func Press(c *Console, m *ControlMessage, command Command) {
	c.Seq++
	c.WantsStop = command == Stop
	*m = ControlMessage{Device: c.Target, Command: command, Seq: c.Seq}
}

func ApplyControl(d *Device, m *ControlMessage) error {
	if m.Seq <= d.LastSeq && os.Getenv("ESTOP_DEMO_BUGGY") != "1" {
		return ErrStale
	}
	d.Stopped = m.Command == Stop
	d.LastSeq = m.Seq
	return nil
}
