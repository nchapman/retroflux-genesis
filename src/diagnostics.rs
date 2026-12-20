//! Cartridge observers for `NativeSession::step_observed`. Use a [`Watch`]
//! targeting `system` (a byte offset into `system_ram`) or a bounded [`Trace`].
//! Events follow execution order, not sorted time: the Genesis scheduler may
//! run the sound CPU through an interval already visited by the 68000.
use crate::{Core, Hardware};
use retroflux_sdk::{CoreError, Emulator, FrameContext, Location, ObservedEmulator, Step};
use retroflux_trace::watch::Watch;

/// Bus initiator or interrupt recipient.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Owner {
    /// Master System, Game Gear or Genesis sound CPU.
    #[default]
    Z80,
    /// Genesis main CPU.
    M68k,
    /// External DMA source reads, timed when the VDP requests the words.
    VdpDma,
}

/// Address decoded at transfer time. `rom` and `save` offsets include the
/// selected page, `system` and `zram` offsets fold all RAM mirrors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    /// Address on the initiating bus.
    pub logical: u32,
    /// Genesis main-bus address, including the selected Z80 bank, if used.
    pub main: Option<u32>,
    /// First byte or device port selected, before any later mapper changes.
    pub physical: Location,
}

impl Address {
    pub(crate) fn new(logical: u16, physical: Location) -> Self {
        Self {
            logical: logical.into(),
            main: None,
            physical,
        }
    }
    pub(crate) fn port(port: u16) -> Self {
        Self::new(port, location("port", port as u8 as usize))
    }
}

pub(crate) fn location(region: &'static str, offset: usize) -> Location {
    Location {
        region,
        offset: offset as u64,
    }
}

/// Bus operations include instruction stream reads. Long transfers on the
/// 68000 are two words. MMIO writes are attempts, never inferred RAM stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Completed byte or word read.
    Read(Address, Value),
    /// Requested byte or word write, including ignored writes.
    Write(Address, Value),
    /// One committed RAM byte (system, save or ZRAM), before and after.
    Store(Address, u8, u8),
    /// Bus or refresh wait in master clocks.
    Stall(u64),
    /// Interrupt levels before and after a scheduler or device update.
    Irq(u8, u8),
}

/// Width and data on the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    /// Eight-bit transfer.
    Byte(u8),
    /// Sixteen-bit transfer.
    Word(u16),
}

/// One transaction or timing observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Machine master clock at the observed boundary.
    pub ticks: u64,
    /// Initiator or IRQ recipient.
    pub owner: Owner,
    /// Instruction start, absent for interrupt entry, IRQ edges and DMA.
    pub pc: Option<u32>,
    /// Observed operation.
    pub action: Action,
}

/// A preallocated prefix of the observed steps. No formatting or growth on access.
#[derive(Default)]
pub struct Trace {
    events: Vec<Event>,
    limit: usize,
    dropped: u64,
}

impl Trace {
    /// Allocate room for the first `limit` events, counting subsequent losses.
    ///
    /// # Errors
    /// Returns an error if the buffer is too large or cannot be reserved.
    pub fn new(limit: usize) -> Result<Self, std::collections::TryReserveError> {
        let mut events = Vec::new();
        events.try_reserve_exact(limit)?;
        Ok(Self {
            events,
            limit,
            dropped: 0,
        })
    }
    /// Captured events in execution order.
    pub fn events(&self) -> &[Event] {
        &self.events
    }
    /// Number of events omitted after the buffer filled.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
    /// Start another capture using the same allocation.
    pub fn clear(&mut self) {
        self.events.clear();
        self.dropped = 0;
    }
    fn push(&mut self, event: Event) {
        if self.events.len() < self.limit {
            self.events.push(event);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }
}

#[derive(Default)]
pub(crate) struct Probe {
    watch: Option<Watch>,
    trace: Option<Trace>,
    owner: Owner,
    pc: Option<u32>,
    // Original Z80 data address while delegating to the Genesis main bus.
    pub(crate) banked: Option<u16>,
}

impl Probe {
    pub(crate) fn instruction(&mut self, owner: Owner, pc: Option<u32>) {
        self.owner = owner;
        self.pc = pc;
        self.banked = None;
    }
    pub(crate) fn event(&mut self, ticks: u64, action: Action) {
        self.push(Event {
            ticks,
            owner: self.owner,
            pc: self.pc,
            action,
        });
    }
    pub(crate) fn push(&mut self, event: Event) {
        if let Some(trace) = &mut self.trace {
            trace.push(event);
        }
    }
    pub(crate) fn store(&mut self, at: u64, addr: Address, before: u8, after: u8) {
        if let Some(watch) = &mut self.watch {
            watch.store(
                addr.physical,
                addr.logical.into(),
                self.pc.map(u64::from),
                before,
                after,
            );
        }
        self.event(at, Action::Store(addr, before, after));
    }
    pub(crate) fn irq(&mut self, ticks: u64, owner: Owner, before: u8, after: u8) {
        if before != after {
            self.push(Event {
                ticks,
                owner,
                pc: None,
                action: Action::Irq(before, after),
            });
        }
    }
}

impl Core {
    fn probe(&mut self) -> &mut Probe {
        match &mut self.hardware {
            Hardware::Eight(m) => &mut m.bus.probe,
            Hardware::Sixteen(m) => &mut m.bus.probe,
            Hardware::Fixture(_) => unreachable!(),
        }
    }
}

impl ObservedEmulator<Trace> for Core {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        trace: &mut Trace,
    ) -> Result<Step, CoreError> {
        if matches!(self.hardware, Hardware::Fixture(_)) {
            return Err("transaction trace requires a cartridge".into());
        }
        self.probe().trace = Some(std::mem::take(trace));
        let result = self.run_frame(frame);
        *trace = self.probe().trace.take().ok_or("missing cartridge trace")?;
        result
    }
}

impl ObservedEmulator<Watch> for Core {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        watch: &mut Watch,
    ) -> Result<Step, CoreError> {
        let location = Location {
            region: "display",
            offset: 0,
        };
        let Hardware::Fixture(m) = &self.hardware else {
            let target = watch.target();
            if target.region != "system" || target.offset >= self.system_ram().len() as u64 {
                return Err("expected an in-range system RAM byte".into());
            }
            watch.begin_frame();
            self.probe().watch = Some(*watch);
            let result = self.run_frame(frame);
            *watch = self.probe().watch.take().ok_or("missing RAM watch")?;
            return result;
        };
        if watch.target() != location {
            return Err("expected display byte zero".into());
        }
        watch.begin_frame();
        let before = m.column;
        let result = self.run_frame(frame)?;
        if let Hardware::Fixture(m) = &self.hardware {
            watch.store(location, 0, None, before, m.column);
        }
        Ok(result)
    }
}
