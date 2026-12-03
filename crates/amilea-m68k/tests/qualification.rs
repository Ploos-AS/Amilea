use amilea_bus::{Bus, BusError};
use amilea_m68k::{Cpu, CpuError};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Default)]
struct FixtureBus {
    bytes: BTreeMap<u32, u8>,
}

impl Bus for FixtureBus {
    fn read8(&mut self, address: u32) -> Result<u8, BusError> {
        Ok(self
            .bytes
            .get(&(address & 0x00ff_ffff))
            .copied()
            .unwrap_or(0))
    }

    fn write8(&mut self, address: u32, value: u8) -> Result<(), BusError> {
        self.bytes.insert(address & 0x00ff_ffff, value);
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterState {
    d: [u32; 8],
    a: [u32; 8],
    pc: u32,
    sr: u16,
    usp: u32,
    ssp: u32,
}

impl RegisterState {
    fn capture(cpu: &Cpu, sr_mask: u16) -> Self {
        Self {
            d: cpu.d,
            a: cpu.a,
            pc: cpu.pc,
            sr: cpu.sr & sr_mask,
            usp: if cpu.sr & 0x2000 == 0 {
                cpu.a[7]
            } else {
                cpu.usp
            },
            ssp: if cpu.sr & 0x2000 != 0 {
                cpu.a[7]
            } else {
                cpu.ssp
            },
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
    let mut bus = FixtureBus::default();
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
        compare_memory(&mut cpu, 0x3080, expected, 0xffff, &[], &[(0x101, 0x35)],),
        Outcome::MemoryMismatch {
            address: 0x101,
            expected: 0x35,
            actual: 0x34,
        }
    );
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    version: u32,
    name: String,
    opcode: u16,
    initial: RegisterState,
    expected: RegisterState,
    sr_mask: u16,
    initial_memory: Vec<(u32, u8)>,
    expected_memory: Vec<(u32, u8)>,
}

fn run_fixture(json: &str) -> Result<(String, Outcome), String> {
    let fixture: Fixture = serde_json::from_str(json).map_err(|error| error.to_string())?;
    execute_fixture(fixture)
}

fn execute_fixture(fixture: Fixture) -> Result<(String, Outcome), String> {
    if fixture.version != 2 {
        return Err(format!("unsupported fixture version {}", fixture.version));
    }
    if fixture.initial.pc > 0x00ff_fffe
        || fixture.initial.pc & 1 != 0
        || fixture
            .initial_memory
            .iter()
            .chain(&fixture.expected_memory)
            .any(|&(address, _)| address > 0x00ff_ffff)
    {
        return Err("fixture exceeds supported test memory or PC alignment".into());
    }
    let active_sp = if fixture.initial.sr & 0x2000 != 0 {
        fixture.initial.ssp
    } else {
        fixture.initial.usp
    };
    if fixture.initial.a[7] != active_sp {
        return Err("initial A7 does not match active stack bank".into());
    }
    let mut cpu = Cpu {
        d: fixture.initial.d,
        a: fixture.initial.a,
        pc: fixture.initial.pc,
        sr: fixture.initial.sr,
        usp: fixture.initial.usp,
        ssp: fixture.initial.ssp,
        ..Cpu::default()
    };
    let mut expected = fixture.expected;
    expected.sr &= fixture.sr_mask;
    let outcome = compare_memory(
        &mut cpu,
        fixture.opcode,
        expected,
        fixture.sr_mask,
        &fixture.initial_memory,
        &fixture.expected_memory,
    );
    Ok((fixture.name, outcome))
}

const JSON_MOVEQ: &str = r#"{
    "version": 2,
    "name": "synthetic MOVEQ",
    "opcode": 28714,
    "initial": {"d":[0,0,0,0,0,0,0,0],"a":[0,0,0,0,0,0,0,0],"pc":0,"sr":9984,"usp":0,"ssp":0},
    "expected": {"d":[42,0,0,0,0,0,0,0],"a":[0,0,0,0,0,0,0,0],"pc":2,"sr":9984,"usp":0,"ssp":0},
    "sr_mask": 65535,
    "initial_memory": [],
    "expected_memory": []
}"#;

#[test]
fn json_fixture_executes_single_instruction() {
    let (name, outcome) = run_fixture(JSON_MOVEQ).unwrap();
    assert_eq!(name, "synthetic MOVEQ");
    assert_eq!(outcome, Outcome::Pass);
}

#[test]
fn json_fixture_rejects_unknown_version() {
    let json = JSON_MOVEQ.replace("\"version\": 2", "\"version\": 3");
    assert!(run_fixture(&json).is_err());
}

#[test]
fn json_fixture_rejects_invalid_memory_address() {
    let json = JSON_MOVEQ.replace(
        "\"initial_memory\": []",
        "\"initial_memory\": [[16777216, 0]]",
    );
    assert!(run_fixture(&json).is_err());
}

#[test]
fn sparse_memory_covers_high_addresses_and_bus_aliases() {
    let mut bus = FixtureBus::default();
    bus.write8(0x00ff_ffff, 0x42).unwrap();
    assert_eq!(bus.read8(0x01ff_ffff).unwrap(), 0x42);
    assert_eq!(bus.read8(0x0080_0000).unwrap(), 0);
}

#[test]
fn json_fixture_executes_at_high_address() {
    let json = JSON_MOVEQ
        .replace("\"pc\":0", "\"pc\":16777212")
        .replace("\"pc\":2", "\"pc\":16777214");
    assert_eq!(run_fixture(&json).unwrap().1, Outcome::Pass);
}

#[test]
fn synthetic_move_to_usp_compares_inactive_stack_bank() {
    let mut cpu = Cpu::default();
    cpu.a[0] = 0x1234;
    cpu.a[7] = 0x8000;
    let mut expected = RegisterState::capture(&cpu, 0xffff);
    expected.pc = 2;
    expected.usp = 0x1234;
    assert_eq!(compare(&mut cpu, 0x4e60, expected, 0xffff), Outcome::Pass);
}

#[test]
fn active_stack_bank_is_captured_from_a7() {
    let mut cpu = Cpu::default();
    cpu.a[7] = 0x8000;
    assert_eq!(RegisterState::capture(&cpu, 0xffff).ssp, 0x8000);
    cpu.sr = 0;
    assert_eq!(RegisterState::capture(&cpu, 0xffff).usp, 0x8000);
}

#[derive(Deserialize)]
struct ReferenceState {
    d0: u32,
    d1: u32,
    d2: u32,
    d3: u32,
    d4: u32,
    d5: u32,
    d6: u32,
    d7: u32,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    usp: u32,
    ssp: u32,
    sr: u16,
    pc: u32,
    prefetch: [u16; 2],
    ram: Vec<(u32, u8)>,
}

impl ReferenceState {
    fn registers(&self) -> RegisterState {
        let sp = if self.sr & 0x2000 != 0 {
            self.ssp
        } else {
            self.usp
        };
        RegisterState {
            d: [
                self.d0, self.d1, self.d2, self.d3, self.d4, self.d5, self.d6, self.d7,
            ],
            a: [
                self.a0, self.a1, self.a2, self.a3, self.a4, self.a5, self.a6, sp,
            ],
            pc: self.pc.wrapping_sub(4) & 0x00ff_ffff,
            sr: self.sr,
            usp: self.usp,
            ssp: self.ssp,
        }
    }
}

#[derive(Deserialize)]
struct ReferenceCase {
    name: String,
    initial: ReferenceState,
    #[serde(rename = "final")]
    expected: ReferenceState,
    transactions: Vec<serde_json::Value>,
    length: u32,
}

#[derive(Clone, Copy)]
enum ReferenceInstruction {
    Moveq,
    Nop,
    Swap,
    ExtWord,
    ExtLong,
}

impl ReferenceInstruction {
    fn accepts(self, opcode: u16) -> bool {
        match self {
            Self::Moveq => opcode & 0xf100 == 0x7000,
            Self::Nop => opcode == 0x4e71,
            Self::Swap => opcode & 0xfff8 == 0x4840,
            Self::ExtWord => opcode & 0xfff8 == 0x4880,
            Self::ExtLong => opcode & 0xfff8 == 0x48c0,
        }
    }
}

fn adapt_reference(
    case: ReferenceCase,
    instruction: ReferenceInstruction,
) -> Result<Fixture, String> {
    let opcode = case.initial.prefetch[0];
    if !instruction.accepts(opcode) {
        return Err("opcode outside selected instruction family".into());
    }
    if case.initial.sr & 0x8000 != 0 {
        return Err("trace mode outside initial qualification scope".into());
    }
    let initial = case.initial.registers();
    let expected = case.expected.registers();
    if initial.pc & 1 != 0 || expected.pc != (initial.pc + 2) & 0x00ff_ffff {
        return Err("unsupported PC transition".into());
    }
    if case.length == 0 || case.transactions.is_empty() {
        return Err("missing reference transaction evidence".into());
    }
    for (offset, byte) in opcode.to_be_bytes().into_iter().enumerate() {
        let address = initial.pc + offset as u32;
        if case
            .initial
            .ram
            .iter()
            .any(|&(addr, value)| addr == address && value != byte)
        {
            return Err("opcode conflicts with reference memory".into());
        }
    }
    Ok(Fixture {
        version: 2,
        name: case.name,
        opcode,
        initial,
        expected,
        sr_mask: 0xffff,
        initial_memory: case.initial.ram,
        expected_memory: case.expected.ram,
    })
}

#[test]
fn reference_moveq_adapter_maps_prefetch_and_stack() {
    let initial = serde_json::json!({
        "d0":0,"d1":0,"d2":0,"d3":0,"d4":0,"d5":0,"d6":0,"d7":0,
        "a0":0,"a1":0,"a2":0,"a3":0,"a4":0,"a5":0,"a6":0,
        "usp":4096,"ssp":8192,"sr":9984,"pc":260,
        "prefetch":[28714,20081],"ram":[[256,112],[257,42]]
    });
    let mut expected = initial.clone();
    expected["pc"] = serde_json::json!(262);
    expected["d0"] = serde_json::json!(42);
    let case = serde_json::from_value(serde_json::json!({
        "name":"synthetic reference MOVEQ",
        "initial":initial,"final":expected,
        "transactions":[["n",4]],"length":4
    }))
    .unwrap();
    let fixture = adapt_reference(case, ReferenceInstruction::Moveq).unwrap();
    assert_eq!(fixture.initial.pc, 256);
    assert_eq!(fixture.expected.pc, 258);
    assert_eq!(fixture.initial.a[7], 8192);
    assert_eq!(fixture.opcode, 0x702a);
}

#[test]
#[ignore = "requires decoded external SingleStepTests JSON"]
fn external_moveq_qualification() {
    run_external("AMILEA_MOVEQ_FIXTURES", ReferenceInstruction::Moveq);
}

#[test]
#[ignore = "requires decoded external SingleStepTests JSON"]
fn external_nop_qualification() {
    run_external("AMILEA_NOP_FIXTURES", ReferenceInstruction::Nop);
}

#[test]
#[ignore = "requires decoded external SingleStepTests JSON"]
fn external_swap_qualification() {
    run_external("AMILEA_SWAP_FIXTURES", ReferenceInstruction::Swap);
}

#[test]
#[ignore = "requires decoded external SingleStepTests JSON"]
fn external_ext_word_qualification() {
    run_external("AMILEA_EXT_WORD_FIXTURES", ReferenceInstruction::ExtWord);
}

#[test]
#[ignore = "requires decoded external SingleStepTests JSON"]
fn external_ext_long_qualification() {
    run_external("AMILEA_EXT_LONG_FIXTURES", ReferenceInstruction::ExtLong);
}

fn run_external(variable: &str, instruction: ReferenceInstruction) {
    let path = std::env::var(variable).expect("set reference fixture environment variable");
    let json = std::fs::read_to_string(&path).expect("read reference JSON");
    let cases: Vec<ReferenceCase> = serde_json::from_str(&json).expect("parse reference JSON");
    let total = cases.len();
    let mut passed = 0;
    let mut failed = 0;
    let mut excluded = 0;
    let mut exclusion_reasons = BTreeMap::new();
    let mut failure_reasons = BTreeMap::new();
    for case in cases {
        let name = case.name.clone();
        match adapt_reference(case, instruction) {
            Ok(fixture) => match execute_fixture(fixture) {
                Ok((_, Outcome::Pass)) => passed += 1,
                result => {
                    failed += 1;
                    let reason = match &result {
                        Ok((_, Outcome::Mismatch { .. })) => "register mismatch",
                        Ok((_, Outcome::MemoryMismatch { .. })) => "memory mismatch",
                        Ok((_, Outcome::Unsupported(_))) => "unsupported opcode",
                        Ok((_, Outcome::ExecutionError(_))) => "execution error",
                        Err(_) => "invalid fixture",
                        Ok((_, Outcome::Pass)) => unreachable!(),
                    };
                    *failure_reasons.entry(reason).or_insert(0) += 1;
                    eprintln!("FAIL {name}: {result:?}");
                }
            },
            Err(reason) => {
                excluded += 1;
                eprintln!("EXCLUDED {name}: {reason}");
                *exclusion_reasons.entry(reason).or_insert(0) += 1;
            }
        }
    }
    println!("total={total} passed={passed} failed={failed} excluded={excluded}");
    for (reason, count) in exclusion_reasons {
        println!("exclusion: {reason}: {count}");
    }
    for (reason, count) in failure_reasons {
        println!("failure: {reason}: {count}");
    }
    assert_eq!(total, passed + failed + excluded);
    assert!(passed > 0, "no reference cases passed");
    assert_eq!(failed, 0, "reference mismatches or execution errors");
}

#[test]
fn reference_instruction_families_are_disjoint() {
    assert!(ReferenceInstruction::Moveq.accepts(0x702a));
    assert!(!ReferenceInstruction::Moveq.accepts(0x7100));
    assert!(!ReferenceInstruction::Moveq.accepts(0x4e71));
    assert!(ReferenceInstruction::Nop.accepts(0x4e71));
    assert!(!ReferenceInstruction::Nop.accepts(0x702a));
}

#[test]
fn reference_register_family_masks() {
    for reg in 0..8 {
        assert!(ReferenceInstruction::Swap.accepts(0x4840 | reg));
        assert!(ReferenceInstruction::ExtWord.accepts(0x4880 | reg));
        assert!(ReferenceInstruction::ExtLong.accepts(0x48c0 | reg));
        assert!(!ReferenceInstruction::ExtWord.accepts(0x48c0 | reg));
    }
    assert!(!ReferenceInstruction::Swap.accepts(0x4850));
    assert!(!ReferenceInstruction::ExtWord.accepts(0x4890));
    assert!(!ReferenceInstruction::ExtLong.accepts(0x48d0));
}
