//! Integrated deterministic Amiga machine plumbing.
//!
//! This layer owns the CPU-visible bus topology and hardware signals.
//! It is intentionally small while chipset devices are still being added.

use amilea_bus::{
    AddressSpace, BusClock, BusEvent, BusMaster, BusSignal, ObservedBus, OverlayBus, RamBus,
    RasterGeometry, RasterPosition, Rom,
};
use amilea_chipset::{
    CustomChipHandle, CustomChips, InterruptSource, CUSTOM_BASE, CUSTOM_SIZE, INTREQ,
};
use amilea_cia::CiaA;
use amilea_m68k::{Cpu, CpuError};
use amilea_trace::{
    register_history, register_info, watchpoint_hits, RegisterInfo, RegisterWatchpoint,
    RegisterWrite,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstructionRecord {
    pub pc: u32,
    pub opcode: u16,
    pub cycle_start: u64,
    pub cycle_end: u64,
    pub bus_event_start: usize,
    pub bus_event_end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimedEventKind {
    Interrupt(InterruptSource),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedEvent {
    pub cycle: u64,
    pub kind: TimedEventKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimedEventPhase {
    Scheduled,
    Dispatched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedEventRecord {
    pub observed_cycle: u64,
    pub event: TimedEvent,
    pub phase: TimedEventPhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineKind {
    TimedEvent {
        index: usize,
        phase: TimedEventPhase,
    },
    Interrupt {
        index: usize,
        disposition: InterruptDisposition,
    },
    Instruction {
        index: usize,
        pc: u32,
        opcode: u16,
    },
    Bus {
        index: usize,
        master: BusMaster,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineEntry {
    pub cycle: u64,
    pub kind: TimelineKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineExplanation {
    pub entry: TimelineEntry,
    pub raster: RasterPosition,
    pub register: Option<&'static RegisterInfo>,
    pub instruction: Option<InstructionRecord>,
    pub interrupt: Option<InterruptRecord>,
    pub timed_event: Option<TimedEventRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunLimits {
    pub max_instructions: Option<u64>,
    pub max_cycles: Option<u64>,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            max_instructions: Some(1_000_000),
            max_cycles: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunLimitReached {
    Instructions(u64),
    Cycles(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Stopped(DebugStop),
    Limit(RunLimitReached),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugStopReason {
    RegisterWatchpoint {
        watchpoint_index: usize,
        hit: WatchpointHit,
    },
    ProgramCounter {
        address: u32,
    },
    Raster {
        frame: Option<u64>,
        line: u16,
        slot: u16,
    },
    Interrupt {
        level: u8,
        disposition: InterruptDisposition,
        pending: u16,
    },
    CpuException {
        kind: CpuExceptionKind,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuExceptionKind {
    Bus,
    DataAccess,
    IllegalOpcode,
    UnimplementedOpcode,
    Vector(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebugStop {
    pub cycle: u64,
    pub pc: u32,
    pub reason: DebugStopReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Breakpoint {
    ProgramCounter(u32),
    Raster {
        frame: Option<u64>,
        line: u16,
        slot: u16,
    },
    InterruptLevel {
        level: u8,
        accepted_only: bool,
    },
    CpuException,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchpointHit {
    pub bus_event_index: usize,
    pub event: BusEvent,
    pub raster: RasterPosition,
    pub register: Option<&'static RegisterInfo>,
    pub instruction: Option<InstructionRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RasterRegisterWrite {
    pub slot: u16,
    pub bus_event_index: usize,
    pub register: &'static RegisterInfo,
    pub previous_value: Option<u32>,
    pub value: u32,
    pub master: BusMaster,
    pub instruction: Option<InstructionRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterLineInspection {
    pub frame: u64,
    pub line: u16,
    pub writes: Vec<RasterRegisterWrite>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegisterWriteExplanation {
    pub address: u32,
    pub register: Option<&'static RegisterInfo>,
    pub bus_event_index: usize,
    pub event: BusEvent,
    pub raster: RasterPosition,
    pub instruction: Option<InstructionRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InterruptWriteCause {
    pub bus_event_index: usize,
    pub cycle: u64,
    pub value: u16,
    pub instruction: Option<InstructionRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterruptExplanation {
    pub interrupt: InterruptRecord,
    pub sources: Vec<InterruptSource>,
    pub causal_events: Vec<TimedEventRecord>,
    pub register_writes: Vec<InterruptWriteCause>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterruptDisposition {
    Masked,
    Accepted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InterruptRecord {
    pub cycle: u64,
    pub pc: u32,
    pub level: u8,
    pub cpu_mask: u8,
    pub pending: u16,
    pub disposition: InterruptDisposition,
    pub vector: Option<u8>,
}

pub struct AmigaMachine {
    pub cpu: Cpu,
    bus: OverlayBus<AddressSpace, Rom>,
    overlay: BusSignal,
    clock: BusClock,
    trace: Vec<BusEvent>,
    instructions: Vec<InstructionRecord>,
    custom: CustomChipHandle,
    interrupts: Vec<InterruptRecord>,
    last_vblank_frame: Option<u64>,
    timed_events: Vec<TimedEvent>,
    timed_event_trace: Vec<TimedEventRecord>,
    watchpoints: Vec<RegisterWatchpoint>,
    debug_stop: Option<DebugStop>,
    breakpoints: Vec<Breakpoint>,
    skip_breakpoint_once: Option<Breakpoint>,
    last_breakpoint_cycle: u64,
}

impl AmigaMachine {
    pub fn a500_with_rom(rom: Vec<u8>) -> Result<Self, amilea_bus::BusError> {
        let overlay = BusSignal::new(true);
        let clock = BusClock::new(0);
        let overlay_size = rom.len().min(0x080000) as u32;
        let mut base = AddressSpace::new();
        base.map(0x000000, 0x080000, RamBus::new(0x080000))?;
        base.map(0xbfe000, 0x300, CiaA::with_overlay_signal(overlay.clone()))?;
        let custom_device = CustomChips::with_clock(clock.clone());
        let custom = custom_device.handle();
        base.map(CUSTOM_BASE, CUSTOM_SIZE, custom_device)?;
        base.map(0xf80000, rom.len() as u32, Rom::new(0xf80000, rom.clone()))?;
        let overlay_rom = Rom::new(0, rom);
        Ok(Self {
            cpu: Cpu::default(),
            bus: OverlayBus::with_signal(base, overlay_rom, overlay_size, overlay.clone()),
            overlay,
            clock,
            trace: Vec::new(),
            instructions: Vec::new(),
            custom,
            interrupts: Vec::new(),
            last_vblank_frame: None,
            timed_events: Vec::new(),
            timed_event_trace: Vec::new(),
            watchpoints: Vec::new(),
            debug_stop: None,
            breakpoints: Vec::new(),
            skip_breakpoint_once: None,
            last_breakpoint_cycle: 0,
        })
    }

    pub fn add_watchpoint(&mut self, watchpoint: RegisterWatchpoint) -> usize {
        self.watchpoints.push(watchpoint);
        self.watchpoints.len() - 1
    }

    pub fn clear_watchpoints(&mut self) {
        self.watchpoints.clear();
        self.debug_stop = None;
    }
    pub fn add_breakpoint(&mut self, breakpoint: Breakpoint) -> usize {
        self.breakpoints.push(breakpoint);
        self.breakpoints.len() - 1
    }
    pub fn clear_breakpoints(&mut self) {
        self.breakpoints.clear();
        self.debug_stop = None;
    }
    pub fn debug_stop(&self) -> Option<DebugStop> {
        self.debug_stop
    }
    pub fn resume(&mut self) {
        self.skip_breakpoint_once = self.debug_stop.and_then(|stop| match stop.reason {
            DebugStopReason::ProgramCounter { address } => {
                Some(Breakpoint::ProgramCounter(address))
            }
            DebugStopReason::Raster { frame, line, slot } => {
                Some(Breakpoint::Raster { frame, line, slot })
            }
            _ => None,
        });
        self.debug_stop = None;
    }

    fn check_live_watchpoints(&mut self, start: usize) {
        if self.debug_stop.is_some() {
            return;
        }
        for bus_event_index in start..self.trace.len() {
            let event = self.trace[bus_event_index];
            for (watchpoint_index, watchpoint) in self.watchpoints.iter().enumerate() {
                if watchpoint.matches(&event) {
                    let hit = WatchpointHit {
                        bus_event_index,
                        event,
                        raster: self.raster_position(event.cycle),
                        register: register_info(event.address),
                        instruction: self.instruction_for_bus_event(bus_event_index).copied(),
                    };
                    self.debug_stop = Some(DebugStop {
                        cycle: event.cycle,
                        pc: self.cpu.pc,
                        reason: DebugStopReason::RegisterWatchpoint {
                            watchpoint_index,
                            hit,
                        },
                    });
                    return;
                }
            }
        }
    }

    fn check_breakpoints(&mut self) {
        if self.debug_stop.is_some() {
            return;
        }
        let cycle = self.clock.cycle();
        let pc = self.cpu.pc;
        let raster = self.raster_position(cycle);
        for breakpoint in &self.breakpoints {
            if self.skip_breakpoint_once.as_ref() == Some(breakpoint) {
                continue;
            }
            let reason = match *breakpoint {
                Breakpoint::ProgramCounter(address) if pc == address => {
                    Some(DebugStopReason::ProgramCounter { address })
                }
                Breakpoint::Raster { frame, line, slot } => {
                    let geometry = RasterGeometry::PAL_OCS;
                    if line >= geometry.lines_per_frame || slot >= geometry.slots_per_line {
                        None
                    } else {
                        let offset =
                            u64::from(line) * u64::from(geometry.slots_per_line) + u64::from(slot);
                        let per_frame = geometry.slots_per_frame();
                        let crossed = match frame {
                            Some(target_frame) => {
                                let target = target_frame
                                    .saturating_mul(per_frame)
                                    .saturating_add(offset);
                                self.last_breakpoint_cycle < target && target <= cycle
                            }
                            None => {
                                let first_frame = self.last_breakpoint_cycle / per_frame;
                                let last_frame = cycle / per_frame;
                                (first_frame..=last_frame).any(|f| {
                                    let target = f.saturating_mul(per_frame).saturating_add(offset);
                                    self.last_breakpoint_cycle < target && target <= cycle
                                })
                            }
                        };
                        crossed.then_some(DebugStopReason::Raster { frame, line, slot })
                    }
                }
                _ => None,
            };
            if let Some(reason) = reason {
                self.debug_stop = Some(DebugStop { cycle, pc, reason });
                return;
            }
        }
        self.skip_breakpoint_once = None;
        self.last_breakpoint_cycle = cycle;
    }

    pub fn reset(&mut self) -> Result<(), CpuError> {
        let trace = &mut self.trace;
        let mut observer = |event: BusEvent| trace.push(event);
        let mut bus =
            ObservedBus::with_clock(&mut self.bus, &mut observer, BusMaster::Cpu, &self.clock);
        self.cpu.reset(&mut bus)
    }

    fn schedule_timed_event(&mut self, event: TimedEvent) {
        self.timed_event_trace.push(TimedEventRecord {
            observed_cycle: self.clock.cycle(),
            event,
            phase: TimedEventPhase::Scheduled,
        });
        let index = self
            .timed_events
            .partition_point(|queued| queued.cycle <= event.cycle);
        self.timed_events.insert(index, event);
    }

    fn produce_raster_events(&mut self) {
        let position = RasterGeometry::PAL_OCS.position(self.clock.cycle());
        if position.line == 0 && self.last_vblank_frame != Some(position.frame) {
            self.schedule_timed_event(TimedEvent {
                cycle: self.clock.cycle(),
                kind: TimedEventKind::Interrupt(InterruptSource::VerticalBlank),
            });
            self.last_vblank_frame = Some(position.frame);
        }
    }

    fn dispatch_timed_events(&mut self) {
        let now = self.clock.cycle();
        let ready = self
            .timed_events
            .partition_point(|event| event.cycle <= now);
        let events: Vec<_> = self.timed_events.drain(..ready).collect();
        for event in events {
            self.timed_event_trace.push(TimedEventRecord {
                observed_cycle: now,
                event,
                phase: TimedEventPhase::Dispatched,
            });
            match event.kind {
                TimedEventKind::Interrupt(source) => {
                    self.custom.request_interrupt_at(source, self.clock.cycle())
                }
            }
        }
    }

    fn update_timed_events(&mut self) {
        self.produce_raster_events();
        self.dispatch_timed_events();
    }

    pub fn run_until_stop(&mut self, limits: RunLimits) -> Result<RunOutcome, CpuError> {
        let start_cycle = self.clock.cycle();
        let mut instructions = 0u64;
        loop {
            if let Some(stop) = self.debug_stop {
                return Ok(RunOutcome::Stopped(stop));
            }
            if let Some(max) = limits.max_instructions {
                if instructions >= max {
                    return Ok(RunOutcome::Limit(RunLimitReached::Instructions(
                        instructions,
                    )));
                }
            }
            if let Some(max) = limits.max_cycles {
                let elapsed = self.clock.cycle().saturating_sub(start_cycle);
                if elapsed >= max {
                    return Ok(RunOutcome::Limit(RunLimitReached::Cycles(elapsed)));
                }
            }
            let before = self.instructions.len();
            self.step()?;
            instructions += u64::from(self.instructions.len() > before);
            if let Some(stop) = self.debug_stop {
                return Ok(RunOutcome::Stopped(stop));
            }
        }
    }

    pub fn step(&mut self) -> Result<u32, CpuError> {
        self.check_breakpoints();
        if self.debug_stop.is_some() {
            return Ok(0);
        }
        self.update_timed_events();
        let level = self.custom.interrupt_level();
        if level > 0 {
            let cycle = self.clock.cycle();
            let pc = self.cpu.pc;
            let cpu_mask = self.cpu.interrupt_mask();
            let pending = self.custom.pending_interrupts();
            let interrupt_event_start = self.trace.len();
            let trace = &mut self.trace;
            let mut observer = |event: BusEvent| trace.push(event);
            let mut bus =
                ObservedBus::with_clock(&mut self.bus, &mut observer, BusMaster::Cpu, &self.clock);
            let accepted = self.cpu.accept_interrupt(&mut bus, level)?;
            let disposition = if accepted {
                InterruptDisposition::Accepted
            } else {
                InterruptDisposition::Masked
            };
            self.interrupts.push(InterruptRecord {
                cycle,
                pc,
                level,
                cpu_mask,
                pending,
                disposition,
                vector: accepted.then_some(24 + level),
            });
            if self.debug_stop.is_none() {
                for breakpoint in &self.breakpoints {
                    if let Breakpoint::InterruptLevel {
                        level: break_level,
                        accepted_only,
                    } = *breakpoint
                    {
                        if break_level == level && (!accepted_only || accepted) {
                            self.debug_stop = Some(DebugStop {
                                cycle,
                                pc,
                                reason: DebugStopReason::Interrupt {
                                    level,
                                    disposition,
                                    pending,
                                },
                            });
                            break;
                        }
                    }
                }
            }
            self.check_live_watchpoints(interrupt_event_start);
            if self.debug_stop.is_some() || accepted {
                return Ok(0);
            }
        }
        let pc = self.cpu.pc;
        let cycle_start = self.clock.cycle();
        let bus_event_start = self.trace.len();
        let trace = &mut self.trace;
        let mut observer = |event: BusEvent| trace.push(event);
        let mut bus =
            ObservedBus::with_clock(&mut self.bus, &mut observer, BusMaster::Cpu, &self.clock);
        let result = self.cpu.step(&mut bus);
        let bus_event_end = self.trace.len();
        if let Some(fetch) = self.trace.get(bus_event_start) {
            if fetch.address == pc && fetch.size == 2 {
                if let Some(value) = fetch.value {
                    self.instructions.push(InstructionRecord {
                        pc,
                        opcode: value as u16,
                        cycle_start,
                        cycle_end: self.clock.cycle(),
                        bus_event_start,
                        bus_event_end,
                    });
                }
            }
        }
        self.check_live_watchpoints(bus_event_start);
        if let Err(ref error) = result {
            let kind = match error {
                CpuError::Bus(_) => CpuExceptionKind::Bus,
                CpuError::DataAccess { .. } => CpuExceptionKind::DataAccess,
                CpuError::IllegalOpcode { .. } => CpuExceptionKind::IllegalOpcode,
                CpuError::UnimplementedOpcode { .. } => CpuExceptionKind::UnimplementedOpcode,
                CpuError::Exception { vector, .. } => CpuExceptionKind::Vector(*vector),
            };
            if self.debug_stop.is_none()
                && self
                    .breakpoints
                    .iter()
                    .any(|bp| matches!(bp, Breakpoint::CpuException))
            {
                self.debug_stop = Some(DebugStop {
                    cycle: self.clock.cycle(),
                    pc,
                    reason: DebugStopReason::CpuException { kind },
                });
            }
        }
        result
    }
    pub fn overlay_enabled(&self) -> bool {
        self.overlay.get()
    }
    pub fn cycle(&self) -> u64 {
        self.clock.cycle()
    }
    pub fn interrupt_level(&self) -> u8 {
        self.custom.interrupt_level()
    }
    pub fn bus_trace(&self) -> &[BusEvent] {
        &self.trace
    }
    pub fn interrupt_trace(&self) -> &[InterruptRecord] {
        &self.interrupts
    }
    pub fn pending_timed_events(&self) -> &[TimedEvent] {
        &self.timed_events
    }
    pub fn timed_event_trace(&self) -> &[TimedEventRecord] {
        &self.timed_event_trace
    }
    pub fn clear_bus_trace(&mut self) {
        self.trace.clear();
        self.instructions.clear();
        self.interrupts.clear();
        self.timed_event_trace.clear();
    }
    pub fn instruction_trace(&self) -> &[InstructionRecord] {
        &self.instructions
    }
    pub fn instruction_for_bus_event(&self, index: usize) -> Option<&InstructionRecord> {
        self.instructions
            .iter()
            .rev()
            .find(|record| index >= record.bus_event_start && index < record.bus_event_end)
    }
    pub fn bus_event_context(
        &self,
        index: usize,
    ) -> Option<(&BusEvent, Option<&InstructionRecord>)> {
        self.trace
            .get(index)
            .map(|event| (event, self.instruction_for_bus_event(index)))
    }

    pub fn timeline(&self) -> Vec<TimelineEntry> {
        let mut entries = Vec::new();
        entries.extend(
            self.timed_event_trace
                .iter()
                .enumerate()
                .map(|(index, record)| TimelineEntry {
                    cycle: record.observed_cycle,
                    kind: TimelineKind::TimedEvent {
                        index,
                        phase: record.phase,
                    },
                }),
        );
        entries.extend(
            self.interrupts
                .iter()
                .enumerate()
                .map(|(index, record)| TimelineEntry {
                    cycle: record.cycle,
                    kind: TimelineKind::Interrupt {
                        index,
                        disposition: record.disposition,
                    },
                }),
        );
        entries.extend(
            self.instructions
                .iter()
                .enumerate()
                .map(|(index, record)| TimelineEntry {
                    cycle: record.cycle_start,
                    kind: TimelineKind::Instruction {
                        index,
                        pc: record.pc,
                        opcode: record.opcode,
                    },
                }),
        );
        entries.extend(
            self.trace
                .iter()
                .enumerate()
                .map(|(index, event)| TimelineEntry {
                    cycle: event.cycle,
                    kind: TimelineKind::Bus {
                        index,
                        master: event.master,
                    },
                }),
        );
        entries.sort_by_key(|entry| entry.cycle);
        entries
    }

    pub fn watchpoint_hits(&self, watchpoint: &RegisterWatchpoint) -> Vec<WatchpointHit> {
        watchpoint_hits(&self.trace, watchpoint)
            .into_iter()
            .map(|(bus_event_index, event)| WatchpointHit {
                bus_event_index,
                event: *event,
                raster: self.raster_position(event.cycle),
                register: register_info(event.address),
                instruction: self.instruction_for_bus_event(bus_event_index).copied(),
            })
            .collect()
    }

    pub fn inspect_raster_line(&self, frame: u64, line: u16) -> RasterLineInspection {
        let geometry = RasterGeometry::PAL_OCS;
        if line >= geometry.lines_per_frame {
            return RasterLineInspection {
                frame,
                line,
                writes: Vec::new(),
            };
        }
        let frame_cycles = u64::from(geometry.lines_per_frame) * u64::from(geometry.slots_per_line);
        let start = frame * frame_cycles + u64::from(line) * u64::from(geometry.slots_per_line);
        let end = start + u64::from(geometry.slots_per_line) - 1;
        let mut last_values = std::collections::HashMap::<u32, u32>::new();
        for event in &self.trace {
            if event.cycle >= start {
                break;
            }
            if event.access == BusAccess::Write {
                if let (Some(_), Some(value)) = (register_info(event.address), event.value) {
                    last_values.insert(event.address, value);
                }
            }
        }
        let mut writes = Vec::new();
        for (bus_event_index, event) in self.trace.iter().enumerate() {
            if event.cycle < start || event.cycle > end || event.access != BusAccess::Write {
                continue;
            }
            let Some(register) = register_info(event.address) else {
                continue;
            };
            let Some(value) = event.value else {
                continue;
            };
            let previous_value = last_values.insert(event.address, value);
            writes.push(RasterRegisterWrite {
                slot: (event.cycle - start) as u16,
                bus_event_index,
                register,
                previous_value,
                value,
                master: event.master,
                instruction: self.instruction_for_bus_event(bus_event_index).copied(),
            });
        }
        RasterLineInspection {
            frame,
            line,
            writes,
        }
    }

    pub fn register_history(
        &self,
        address: u32,
        cycle_start: u64,
        cycle_end: u64,
    ) -> Vec<RegisterWrite> {
        register_history(&self.trace, address, cycle_start, cycle_end)
    }

    pub fn register_history_for_raster_line(
        &self,
        address: u32,
        frame: u64,
        line: u16,
    ) -> Vec<RegisterWrite> {
        let geometry = RasterGeometry::PAL_OCS;
        let frame_cycles = u64::from(geometry.lines_per_frame) * u64::from(geometry.slots_per_line);
        let start = frame * frame_cycles + u64::from(line) * u64::from(geometry.slots_per_line);
        let end = start + u64::from(geometry.slots_per_line) - 1;
        self.register_history(address, start, end)
    }

    pub fn why_register(&self, address: u32, cycle: u64) -> Option<RegisterWriteExplanation> {
        let (bus_event_index, event) = self.trace.iter().enumerate().rev().find(|(_, event)| {
            if event.cycle > cycle || event.access != BusAccess::Write || event.value.is_none() {
                return false;
            }
            let end = event.address.saturating_add(u32::from(event.size));
            event.address <= address && address < end
        })?;
        Some(RegisterWriteExplanation {
            address,
            register: register_info(address),
            bus_event_index,
            event: *event,
            raster: self.raster_position(event.cycle),
            instruction: self.instruction_for_bus_event(bus_event_index).copied(),
        })
    }

    pub fn why_interrupt(&self, index: usize) -> Option<InterruptExplanation> {
        let interrupt = *self.interrupts.get(index)?;
        let requests = self.custom.interrupt_requests();
        let mut sources = Vec::new();
        for request in requests {
            if request.cycle > interrupt.cycle || request.mask & interrupt.pending == 0 {
                continue;
            }
            let cleared_after_request = self.trace.iter().any(|event| {
                if event.cycle < request.cycle
                    || event.cycle > interrupt.cycle
                    || event.address != INTREQ
                    || event.size != 2
                {
                    return false;
                }
                let Some(value) = event.value else {
                    return false;
                };
                value & 0x8000 == 0 && (value as u16) & request.mask != 0
            });
            if !cleared_after_request && !sources.contains(&request.source) {
                sources.push(request.source);
            }
        }
        let causal_events = self
            .timed_event_trace
            .iter()
            .copied()
            .filter(|record| record.observed_cycle <= interrupt.cycle)
            .filter(|record| record.phase == TimedEventPhase::Dispatched)
            .filter(|record| match record.event.kind {
                TimedEventKind::Interrupt(source) => sources.contains(&source),
            })
            .collect();
        let register_writes = self
            .trace
            .iter()
            .enumerate()
            .filter(|(_, event)| {
                event.cycle <= interrupt.cycle && event.address == INTREQ && event.size == 2
            })
            .filter_map(|(bus_event_index, event)| {
                let value = event.value? as u16;
                if value & 0x8000 == 0 || value & interrupt.pending == 0 {
                    return None;
                }
                Some(InterruptWriteCause {
                    bus_event_index,
                    cycle: event.cycle,
                    value,
                    instruction: self.instruction_for_bus_event(bus_event_index).copied(),
                })
            })
            .collect();
        Some(InterruptExplanation {
            interrupt,
            sources,
            causal_events,
            register_writes,
        })
    }

    pub fn explain_timeline_entry(&self, entry: TimelineEntry) -> TimelineExplanation {
        let mut register = None;
        let mut instruction = None;
        let mut interrupt = None;
        let mut timed_event = None;
        match entry.kind {
            TimelineKind::Bus { index, .. } => {
                if let Some(event) = self.trace.get(index) {
                    register = register_info(event.address);
                    instruction = self.instruction_for_bus_event(index).copied();
                }
            }
            TimelineKind::Instruction { index, .. } => {
                instruction = self.instructions.get(index).copied();
            }
            TimelineKind::Interrupt { index, .. } => {
                interrupt = self.interrupts.get(index).copied();
            }
            TimelineKind::TimedEvent { index, .. } => {
                timed_event = self.timed_event_trace.get(index).copied();
            }
        }
        TimelineExplanation {
            entry,
            raster: self.raster_position(entry.cycle),
            register,
            instruction,
            interrupt,
            timed_event,
        }
    }

    pub fn raster_position(&self, cycle: u64) -> RasterPosition {
        RasterGeometry::PAL_OCS.position(cycle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instruction_record_links_pc_opcode_cycles_and_bus_events() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        rom[8..10].copy_from_slice(&0x4e71u16.to_be_bytes());
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        machine.step().unwrap();

        let record = machine.instruction_trace().last().unwrap();
        assert_eq!(record.pc, 0x00f8_0008);
        assert_eq!(record.opcode, 0x4e71);
        assert_eq!(record.cycle_start, 2);
        assert_eq!(record.cycle_end, 3);
        assert_eq!(record.bus_event_start, 2);
        assert_eq!(record.bus_event_end, 3);
        assert_eq!(machine.instruction_for_bus_event(2), Some(record));
    }

    #[test]
    fn trace_cycles_map_to_pal_raster_positions() {
        let rom = vec![0u8; 8];
        let machine = AmigaMachine::a500_with_rom(rom).unwrap();
        let position = machine.raster_position(227 * 12 + 34);
        assert_eq!(position.line, 12);
        assert_eq!(position.slot, 34);
    }

    #[test]
    fn machine_retains_ordered_cpu_bus_trace() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        rom[8..10].copy_from_slice(&0x4e71u16.to_be_bytes());
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        machine.step().unwrap();

        let trace = machine.bus_trace();
        assert_eq!(trace.len(), 3);
        assert_eq!(trace[0].cycle, 0);
        assert_eq!(trace[1].cycle, 1);
        assert_eq!(trace[2].cycle, 2);
        assert!(trace.iter().all(|event| event.master == BusMaster::Cpu));

        machine.clear_bus_trace();
        assert!(machine.bus_trace().is_empty());
        assert_eq!(machine.cycle(), 3);
    }

    #[test]
    fn cpu_bus_transactions_advance_machine_clock() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        rom[8..10].copy_from_slice(&0x4e71u16.to_be_bytes());
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        assert_eq!(machine.cycle(), 0);
        machine.reset().unwrap();
        assert_eq!(machine.cycle(), 2);
        machine.step().unwrap();
        assert_eq!(machine.cycle(), 3);
    }

    #[test]
    fn cpu_can_access_custom_chip_register_space() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        // MOVE.W #$8200,$00DFF096 -- set DMA master bit in register state.
        rom[8..16].copy_from_slice(&[0x33, 0xfc, 0x82, 0x00, 0x00, 0xdf, 0xf0, 0x96]);
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        machine.step().unwrap();
    }

    #[test]
    fn cpu_program_disables_overlay_through_cia_a() {
        let mut rom = vec![0u8; 0x40];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());

        // MOVE.B #$01,$00BFE201 -- make CIA-A PA0 an output.
        rom[8..16].copy_from_slice(&[0x13, 0xfc, 0x00, 0x01, 0x00, 0xbf, 0xe2, 0x01]);
        // MOVE.B #$00,$00BFE001 -- drive OVL low.
        rom[16..24].copy_from_slice(&[0x13, 0xfc, 0x00, 0x00, 0x00, 0xbf, 0xe0, 0x01]);

        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        assert!(machine.overlay_enabled());

        machine.step().unwrap();
        assert!(machine.overlay_enabled());
        machine.step().unwrap();
        assert!(!machine.overlay_enabled());
    }

    #[test]
    fn machine_resets_from_rom_overlay() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        rom[8..10].copy_from_slice(&0x4e71u16.to_be_bytes());
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        assert_eq!(machine.cpu.pc, 0x00f8_0008);
        assert!(machine.overlay_enabled());
        assert_eq!(machine.step().unwrap(), 4);
    }
    #[test]
    fn run_stops_before_pc_breakpoint_instruction() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        rom[8..12].copy_from_slice(&[0x4e, 0x71, 0x4e, 0x71]);
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        machine.add_breakpoint(Breakpoint::ProgramCounter(0x00f8_0008));
        let outcome = machine.run_until_stop(RunLimits::default()).unwrap();
        assert!(matches!(
            outcome,
            RunOutcome::Stopped(DebugStop {
                pc: 0x00f8_0008,
                reason: DebugStopReason::ProgramCounter {
                    address: 0x00f8_0008
                },
                ..
            })
        ));
        assert!(machine.instruction_trace().is_empty());
    }

    #[test]
    fn live_watchpoint_stops_after_matching_register_write() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        rom[8..16].copy_from_slice(&[0x33, 0xfc, 0x82, 0x00, 0x00, 0xdf, 0xf0, 0x96]);
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        machine.add_watchpoint(RegisterWatchpoint::writes(0x00df_f096));
        let outcome = machine.run_until_stop(RunLimits::default()).unwrap();
        match outcome {
            RunOutcome::Stopped(DebugStop {
                reason: DebugStopReason::RegisterWatchpoint { hit, .. },
                ..
            }) => {
                assert_eq!(hit.event.address, 0x00df_f096);
                assert_eq!(hit.event.master, BusMaster::Cpu);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn run_instruction_limit_is_deterministic() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        rom[8..14].copy_from_slice(&[0x4e, 0x71, 0x4e, 0x71, 0x4e, 0x71]);
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        let outcome = machine
            .run_until_stop(RunLimits {
                max_instructions: Some(2),
                max_cycles: None,
            })
            .unwrap();
        assert_eq!(outcome, RunOutcome::Limit(RunLimitReached::Instructions(2)));
        assert_eq!(machine.instruction_trace().len(), 2);
        assert_eq!(machine.cpu.pc, 0x00f8_000c);
    }

    #[test]
    fn why_register_ignores_later_reads() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        rom[8..16].copy_from_slice(&[0x33, 0xfc, 0x82, 0x00, 0x00, 0xdf, 0xf0, 0x96]);
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        machine.step().unwrap();
        let write_index = machine
            .bus_trace()
            .iter()
            .position(|event| event.address == DMACON && event.access == BusAccess::Write)
            .unwrap();
        let explanation = machine.why_register(DMACON, machine.cycle()).unwrap();
        assert_eq!(explanation.bus_event_index, write_index);
        assert_eq!(explanation.event.access, BusAccess::Write);
        assert_eq!(explanation.event.value, Some(0x8200));
    }

    #[test]
    fn resume_steps_past_current_pc_breakpoint_once() {
        let mut rom = vec![0u8; 0x20];
        rom[0..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x00f8_0008u32.to_be_bytes());
        rom[8..12].copy_from_slice(&[0x4e, 0x71, 0x4e, 0x71]);
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.reset().unwrap();
        machine.add_breakpoint(Breakpoint::ProgramCounter(0x00f8_0008));
        assert!(matches!(
            machine.run_until_stop(RunLimits::default()).unwrap(),
            RunOutcome::Stopped(_)
        ));
        machine.resume();
        machine.step().unwrap();
        assert_eq!(machine.cpu.pc, 0x00f8_000a);
        assert!(machine.debug_stop().is_none());
    }

    #[test]
    fn raster_breakpoint_detects_slot_crossed_between_boundaries() {
        let rom = vec![0u8; 8];
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        machine.clock.set(44);
        machine.last_breakpoint_cycle = 40;
        machine.add_breakpoint(Breakpoint::Raster {
            frame: Some(0),
            line: 0,
            slot: 42,
        });
        machine.check_breakpoints();
        assert!(matches!(
            machine.debug_stop(),
            Some(DebugStop {
                reason: DebugStopReason::Raster {
                    frame: Some(0),
                    line: 0,
                    slot: 42
                },
                ..
            })
        ));
    }

    #[test]
    fn raster_breakpoint_detects_target_across_frame_boundary() {
        let rom = vec![0u8; 8];
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        let per_frame = RasterGeometry::PAL_OCS.slots_per_frame();
        machine.last_breakpoint_cycle = per_frame - 2;
        machine.clock.set(per_frame + 3);
        machine.add_breakpoint(Breakpoint::Raster {
            frame: Some(1),
            line: 0,
            slot: 1,
        });
        machine.check_breakpoints();
        assert!(matches!(
            machine.debug_stop(),
            Some(DebugStop {
                reason: DebugStopReason::Raster {
                    frame: Some(1),
                    line: 0,
                    slot: 1
                },
                ..
            })
        ));
    }

    #[test]
    fn recurring_raster_breakpoint_can_fire_again_next_frame() {
        let rom = vec![0u8; 8];
        let mut machine = AmigaMachine::a500_with_rom(rom).unwrap();
        let per_frame = RasterGeometry::PAL_OCS.slots_per_frame();
        machine.add_breakpoint(Breakpoint::Raster {
            frame: None,
            line: 0,
            slot: 5,
        });

        machine.last_breakpoint_cycle = 1;
        machine.clock.set(6);
        machine.check_breakpoints();
        assert!(machine.debug_stop().is_some());

        machine.resume();
        machine.last_breakpoint_cycle = 6;
        machine.clock.set(per_frame + 6);
        machine.check_breakpoints();
        assert!(matches!(
            machine.debug_stop(),
            Some(DebugStop {
                reason: DebugStopReason::Raster {
                    frame: None,
                    line: 0,
                    slot: 5
                },
                ..
            })
        ));
    }
}
