use amilea_bus::{Bus, RamBus};
use amilea_m68k::{Cpu, CpuError};

#[derive(Debug, PartialEq, Eq)]
struct RegisterState {
    d: [u32; 8],
    a: [u32; 8],
    pc: u32,
    sr: u16,
}

impl RegisterState {
    fn capture(cpu: &Cpu, sr_mask: u16) -> Self {
        Self {
            d: cpu.d,
            a: cpu.a,
            pc: cpu.pc,
            sr: cpu.sr & sr_mask,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Pass,
    Mismatch {
        expected: RegisterState,
        actual: RegisterState,
    },
    MemoryMismatch {
        address: u32,
        expected: u8,
        actual: u8,
    },
    Unsupported(u16),
    ExecutionError(CpuError),
}

fn compare(cpu: &mut Cpu, opcode: u16, expected: RegisterState, sr_mask: u16) -> Outcome {
    compare_memory(cpu, opcode, expected, sr_mask, &[], &[])
}

fn compare_memory(
    cpu: &mut Cpu,
    opcode: u16,
    expected: RegisterState,
    sr_mask: u16,
    initial_memory: &[(u32, u8)],
    expected_memory: &[(u32, u8)],
) -> Outcome {
    let mut bus = RamBus::new(0x10000);
    for &(address, value) in initial_memory {
        bus.write8(address, value).unwrap();
    }
    bus.write16(cpu.pc, opcode).unwrap();
    match cpu.step(&mut bus) {
        Ok(_) => {
            let actual = RegisterState::capture(cpu, sr_mask);
            if actual == expected {
                for &(address, expected) in expected_memory {
                    let actual = bus.read8(address).unwrap();
                    if actual != expected {
                        return Outcome::MemoryMismatch {
                            address,
                            expected,
                            actual,
                        };
                    }
                }
                Outcome::Pass
            } else {
                Outcome::Mismatch { expected, actual }
            }
        }
        Err(CpuError::UnimplementedOpcode { opcode }) => Outcome::Unsupported(opcode),
        Err(error) => Outcome::ExecutionError(error),
    }
}

#[test]
fn synthetic_moveq_matches_reference_state() {
    let mut cpu = Cpu::default();
    let mut expected = RegisterState::capture(&cpu, 0xffff);
    expected.d[0] = 42;
    expected.pc = 2;
    assert_eq!(compare(&mut cpu, 0x702a, expected, 0xffff), Outcome::Pass);
}

#[test]
fn synthetic_mismatch_is_not_counted_as_pass() {
    let mut cpu = Cpu::default();
    let expected = RegisterState::capture(&cpu, 0xffff);
    assert!(matches!(
        compare(&mut cpu, 0x702a, expected, 0xffff),
        Outcome::Mismatch { .. }
    ));
}

#[test]
fn synthetic_comparison_masks_undefined_status_bits() {
    let mut cpu = Cpu::default();
    let mut expected = RegisterState::capture(&cpu, 0xfff0);
    expected.d[0] = u32::MAX;
    expected.pc = 2;
    assert_eq!(compare(&mut cpu, 0x70ff, expected, 0xfff0), Outcome::Pass);
}

#[test]
fn synthetic_memory_write_matches_reference() {
    let mut cpu = Cpu::default();
    cpu.a[0] = 0x100;
    cpu.d[0] = 0x1234;
    let mut expected = RegisterState::capture(&cpu, 0xffff);
    expected.pc = 2;
    assert_eq!(
        compare_memory(
            &mut cpu,
            0x3080,
            expected,
            0xffff,
            &[(0x100, 0xaa), (0x101, 0xbb)],
            &[(0x100, 0x12), (0x101, 0x34)],
        ),
        Outcome::Pass
    );
}

#[test]
fn synthetic_memory_mismatch_reports_address_and_values() {
    let mut cpu = Cpu::default();
    cpu.a[0] = 0x100;
    cpu.d[0] = 0x1234;
    let mut expected = RegisterState::capture(&cpu, 0xffff);
    expected.pc = 2;
    assert_eq!(
        compare_memory(
            &mut cpu,
            0x3080,
            expected,
            0xffff,
            &[],
            &[(0x101, 0x35)],
        ),
        Outcome::MemoryMismatch {
            address: 0x101,
            expected: 0x35,
            actual: 0x34,
        }
    );
}
