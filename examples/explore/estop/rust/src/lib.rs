//! System under test of the emergency stop example, see `../estop.intent`.
//! `ESTOP_DEMO_BUGGY=1` makes the device obey whatever arrives last instead of
//! whatever was sent last.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Stop,
    Release,
}

#[derive(Debug, Clone)]
pub struct Console {
    pub target: u32,
    pub seq: u32,
    pub wants_stop: bool,
}

#[derive(Debug, Clone)]
pub struct ControlMessage {
    pub device: u32,
    pub command: Command,
    pub seq: u32,
}

#[derive(Debug, Clone)]
pub struct Device {
    pub id: u32,
    pub stopped: bool,
    pub last_seq: u32,
}

/// The request is older than one already obeyed.
#[derive(Debug, PartialEq, Eq)]
pub struct Stale;

pub fn press(c: &mut Console, m: &mut ControlMessage, command: Command) {
    c.seq += 1;
    c.wants_stop = command == Command::Stop;
    *m = ControlMessage {
        device: c.target,
        command,
        seq: c.seq,
    };
}

pub fn apply_control(d: &mut Device, m: &ControlMessage) -> Result<(), Stale> {
    let buggy = std::env::var_os("ESTOP_DEMO_BUGGY").is_some_and(|v| v == "1");
    if m.seq <= d.last_seq && !buggy {
        return Err(Stale);
    }
    d.stopped = m.command == Command::Stop;
    d.last_seq = m.seq;
    Ok(())
}
