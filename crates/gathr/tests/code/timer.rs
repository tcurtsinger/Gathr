//! A made-up timer.

mod wheel;

/// A timer.
#[derive(Debug, Clone)]
pub struct Timer {
    /// When it fires.
    pub due: u64,
}

pub enum State {
    Idle,
    Armed { at: u64 },
}

pub trait Fire {
    fn fire(&mut self);
}

impl Timer {
    /// Fire it.
    pub fn fire(&mut self) {
        self.due = 0;
    }
}

impl Fire for Timer {
    fn fire(&mut self) {
        Timer::fire(self);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fires() {}
}
