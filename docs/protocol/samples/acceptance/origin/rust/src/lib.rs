//! The implementation of `../seats.intent` in Rust. `SEATS_DEMO` chooses what
//! goes wrong, see `../seats_demo.py`.

fn mode(name: &str) -> bool {
    std::env::var_os("SEATS_DEMO").is_some_and(|v| v == name)
}

#[derive(Debug, Clone)]
pub struct Show {
    pub open: bool,
    pub free: i64,
    pub sold: i64,
}

#[derive(Debug)]
pub enum Error {
    Refused,
    Timeout,
}

pub struct Desk {
    reserved: bool,
}

impl Desk {
    pub fn open() -> Self {
        assert!(!mode("setup"), "the seat database is not running");
        Desk { reserved: false }
    }

    pub fn show(&self, open: Option<bool>, free: Option<i64>, sold: Option<i64>) -> Show {
        let sold = sold.filter(|_| !mode("construct"));
        Show {
            open: open.expect("`open` is missing"),
            free: free.expect("`free` is missing"),
            sold: sold.expect("`sold` is missing"),
        }
    }

    pub fn read(&self, show: &Show) -> Show {
        if mode(if self.reserved { "blind" } else { "read" }) {
            panic!("the seats cannot be read");
        }
        show.clone()
    }

    pub fn reserve(&mut self, show: &mut Show, n: i64) -> Result<(), Error> {
        self.reserved = true;
        if mode("noop") {
            return Ok(());
        }
        if mode("call") {
            todo!("reserve");
        }
        if mode("other") {
            return Err(Error::Timeout);
        }
        let allowed = (show.open || mode("accepts")) && 0 < n && n <= show.free;
        if mode("refuses") || !allowed {
            if mode("half") {
                show.free -= 1;
            }
            return Err(Error::Refused);
        }
        show.free -= if mode("wrong") { n + 1 } else { n };
        show.sold += n;
        Ok(())
    }

    pub fn close(self) {
        assert!(!mode("teardown"), "the seat database is still busy");
    }
}
