/// `struct sock_filter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Instruction {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

pub const LD: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
pub const JEQ: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
pub const JGE: u16 = 0x35;
pub const JSET: u16 = 0x45;
pub const RET: u16 = 0x06; // BPF_RET | BPF_K

impl Instruction {
    pub const fn new(code: u16, k: u32, jt: u8, jf: u8) -> Self {
        Instruction { code, jt, jf, k }
    }
}

/// The program as the kernel reads it, 8 bytes an instruction.
pub fn bytes(program: &[Instruction]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(program.len() * 8);
    for i in program {
        bytes.extend(i.code.to_ne_bytes());
        bytes.extend([i.jt, i.jf]);
        bytes.extend(i.k.to_ne_bytes());
    }
    bytes
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub enum VerifierError {
    Length,
    Jump,
    NoReturn,
    Load,
    Opcode,
}

#[cfg(test)]
fn verify(program: &[Instruction]) -> Result<(), VerifierError> {
    if program.is_empty() || program.len() > 4096 {
        return Err(VerifierError::Length);
    }
    for (at, i) in program.iter().enumerate() {
        match i.code {
            LD if i.k % 4 != 0 || i.k >= 64 => return Err(VerifierError::Load),
            JEQ | JGE | JSET if at + 1 + usize::from(i.jt.max(i.jf)) >= program.len() => {
                return Err(VerifierError::Jump);
            }
            LD | JEQ | JGE | JSET | RET => {}
            _ => return Err(VerifierError::Opcode),
        }
    }
    match program.last() {
        Some(i) if i.code == RET => Ok(()),
        _ => Err(VerifierError::NoReturn),
    }
}

/// Runs a verified program over a little-endian `seccomp_data`.
#[cfg(test)]
pub fn run(program: &[Instruction], data: &[u8; 64]) -> Result<u32, VerifierError> {
    verify(program)?;
    let (mut at, mut a) = (0, 0u32);
    loop {
        let i = program[at];
        at += 1;
        let taken = match i.code {
            LD => {
                let k = i.k as usize;
                a = u32::from_le_bytes([data[k], data[k + 1], data[k + 2], data[k + 3]]);
                continue;
            }
            JEQ => a == i.k,
            JGE => a >= i.k,
            JSET => a & i.k != 0,
            _ => return Ok(i.k), // RET: the verifier allows no other code
        };
        at += usize::from(if taken { i.jt } else { i.jf });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn i(code: u16, k: u32, jt: u8, jf: u8) -> Instruction {
        Instruction::new(code, k, jt, jf)
    }

    #[test]
    fn verifier_refuses() {
        use VerifierError::*;
        let ret = i(RET, 0, 0, 0);
        let refused = |program: &[Instruction]| run(program, &[0; 64]).unwrap_err();
        assert_eq!(refused(&[]), Length);
        assert_eq!(refused(&vec![ret; 4097]), Length);
        assert_eq!(run(&vec![ret; 4096], &[0; 64]), Ok(0));
        assert_eq!(refused(&[i(JEQ, 0, 1, 0), ret]), Jump);
        assert_eq!(refused(&[i(JEQ, 0, 0, 1), ret]), Jump);
        assert_eq!(refused(&[ret, i(LD, 0, 0, 0)]), NoReturn);
        for offset in [2, 64, u32::MAX] {
            assert_eq!(refused(&[i(LD, offset, 0, 0), ret]), Load);
        }
        assert_eq!(refused(&[i(0x07, 0, 0, 0), ret]), Opcode);
    }

    #[test]
    fn jumps() {
        // the accumulator is the word at offset 0; 1 = taken, 0 = not taken
        let taken = |code, k, a: u32| {
            let program = [
                i(LD, 0, 0, 0),
                i(code, k, 0, 1),
                i(RET, 1, 0, 0),
                i(RET, 0, 0, 0),
            ];
            let mut data = [0; 64];
            data[..4].copy_from_slice(&a.to_le_bytes());
            run(&program, &data).unwrap()
        };
        assert_eq!([4, 5, 6].map(|a| taken(JEQ, 5, a)), [0, 1, 0]);
        assert_eq!([4, 5, 6].map(|a| taken(JGE, 5, a)), [0, 1, 1]);
        assert_eq!(taken(JGE, 5, u32::MAX), 1);
        assert_eq!(taken(JGE, u32::MAX, 5), 0);
        assert_eq!(taken(JSET, 0b0110, 0b0100), 1);
        assert_eq!(taken(JSET, 0b0110, 0b1001), 0);
    }

    #[test]
    fn exact_bytes() {
        let mut want = Vec::new();
        want.extend(0x0015u16.to_ne_bytes());
        want.extend([2, 3]);
        want.extend(0x0102_0304u32.to_ne_bytes());
        assert_eq!(bytes(&[i(JEQ, 0x0102_0304, 2, 3)]), want);
    }
}
