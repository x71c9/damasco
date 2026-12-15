//! The seccomp filter of the sandbox: system calls that untrusted code never
//! needs, and that widen the attack surface of the kernel, fail with EPERM.
//! Everything else is allowed. bubblewrap loads the filter after setting up
//! the namespaces, just before running the command.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch,
};

/// libc defines it for x86_64 but not for aarch64 with musl, where the
/// number comes from the kernel's generic table.
#[cfg(target_arch = "x86_64")]
const SYS_KEXEC_FILE_LOAD: i64 = libc::SYS_kexec_file_load;
#[cfg(target_arch = "aarch64")]
const SYS_KEXEC_FILE_LOAD: i64 = 294;

/// System calls refused outright.
fn refused() -> Vec<i64> {
    let mut calls = vec![
        // Kernel modules, kexec, reboot, swap, accounting, quotas.
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_kexec_load,
        SYS_KEXEC_FILE_LOAD,
        libc::SYS_reboot,
        libc::SYS_swapon,
        libc::SYS_swapoff,
        libc::SYS_acct,
        libc::SYS_quotactl,
        // Kernel log, keyring, eBPF, performance counters.
        libc::SYS_syslog,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        // Frequent sources of kernel exploits.
        libc::SYS_userfaultfd,
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
        // Mounts and namespaces: the layout set by bubblewrap is final.
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_fsopen,
        libc::SYS_fsconfig,
        libc::SYS_fsmount,
        libc::SYS_fspick,
        libc::SYS_move_mount,
        libc::SYS_open_tree,
        libc::SYS_mount_setattr,
        libc::SYS_setns,
        libc::SYS_unshare,
        // File handles that bypass the mount namespace.
        libc::SYS_open_by_handle_at,
        libc::SYS_name_to_handle_at,
        libc::SYS_vhangup,
    ];
    #[cfg(target_arch = "x86_64")]
    calls.extend([
        libc::SYS_iopl,
        libc::SYS_ioperm,
        libc::SYS_modify_ldt,
        libc::SYS_uselib,
    ]);
    calls
}

/// ioctl requests refused: pushing input into the terminal, and the Linux
/// console's own commands.
// The type of the ioctl constants differs between C libraries; the casts
// keep the list portable.
#[allow(clippy::unnecessary_cast)]
const REFUSED_IOCTLS: [u64; 2] = [libc::TIOCSTI as u64, libc::TIOCLINUX as u64];

fn arch() -> Result<TargetArch, String> {
    match std::env::consts::ARCH {
        "x86_64" => Ok(TargetArch::x86_64),
        "aarch64" => Ok(TargetArch::aarch64),
        other => Err(format!("no seccomp filter for {other}")),
    }
}

fn compile() -> Result<Vec<u8>, String> {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = refused()
        .into_iter()
        .map(|call| (call, Vec::new()))
        .collect();
    let ioctl = REFUSED_IOCTLS
        .iter()
        .map(|request| {
            let condition =
                SeccompCondition::new(1, SeccompCmpArgLen::Dword, SeccompCmpOp::Eq, *request)
                    .map_err(|e| e.to_string())?;
            SeccompRule::new(vec![condition]).map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    rules.insert(libc::SYS_ioctl, ioctl);
    let filter = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        arch()?,
    )
    .map_err(|e| e.to_string())?;
    let program: BpfProgram = filter
        .try_into()
        .map_err(|e: seccompiler::BackendError| e.to_string())?;
    // bubblewrap reads struct sock_filter instructions in native byte order.
    let mut bytes = Vec::with_capacity(program.len() * 8);
    for instruction in program {
        bytes.extend_from_slice(&instruction.code.to_ne_bytes());
        bytes.push(instruction.jt);
        bytes.push(instruction.jf);
        bytes.extend_from_slice(&instruction.k.to_ne_bytes());
    }
    Ok(bytes)
}

/// The compiled filter, built once. With `refuse_userns`, for bubblewrap
/// older than 0.8 (no `--disable-userns`), it also refuses new user
/// namespaces: see `userns_guard`.
pub fn program(refuse_userns: bool) -> Result<&'static [u8], String> {
    static PROGRAM: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    static GUARDED: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    let cell = if refuse_userns { &GUARDED } else { &PROGRAM };
    cell.get_or_init(|| {
        let program = compile()?;
        if !refuse_userns {
            return Ok(program);
        }
        let mut guarded = userns_guard()?;
        guarded.extend(program);
        Ok(guarded)
    })
    .as_ref()
    .map(Vec::as_slice)
    .map_err(Clone::clone)
}

/// What `--disable-userns` of bubblewrap 0.8 and later does, for older ones
/// (Ubuntu 22.04, RHEL 9): no new user namespace inside the sandbox.
/// `unshare` and `setns` are already refused; this refuses `clone` with
/// CLONE_NEWUSER, and `clone3`, whose flags sit in memory a filter cannot
/// read, with ENOSYS, so that the C library falls back to `clone` (with
/// EPERM, glibc 2.34 and later could not start threads). Docker's default
/// profile does the same. Instructions to put before the compiled filter:
/// every path that does not refuse jumps to its first instruction.
fn userns_guard() -> Result<Vec<u8>, String> {
    // Classic BPF, as in linux/filter.h and linux/seccomp.h.
    const LD_W_ABS: u16 = 0x20;
    const JEQ_K: u16 = 0x15;
    const AND_K: u16 = 0x54;
    const RET_K: u16 = 0x06;
    const RET_ERRNO: u32 = 0x0005_0000;
    // Offsets in struct seccomp_data: nr, arch, low half of args[0] (both
    // architectures are little-endian).
    const NR: u32 = 0;
    const ARCH: u32 = 4;
    const ARG0: u32 = 16;
    const CLONE_NEWUSER: u32 = 0x1000_0000;
    // The same number on x86_64 and aarch64.
    const SYS_CLONE3: u32 = 435;
    let audit_arch: u32 = match arch()? {
        TargetArch::x86_64 => 0xC000_003E,
        TargetArch::aarch64 => 0xC000_00B7,
        _ => return Err("no seccomp filter for this architecture".into()),
    };
    let sys_clone = libc::SYS_clone as u32;
    // (code, jump if true, jump if false, k); jumps count the instructions
    // skipped, and 10 is the first instruction of the compiled filter.
    let instructions: [(u16, u8, u8, u32); 10] = [
        /* 0 */ (LD_W_ABS, 0, 0, ARCH),
        /* 1 */ (JEQ_K, 0, 8, audit_arch),
        /* 2 */ (LD_W_ABS, 0, 0, NR),
        /* 3 */ (JEQ_K, 4, 0, SYS_CLONE3),
        /* 4 */ (JEQ_K, 0, 5, sys_clone),
        /* 5 */ (LD_W_ABS, 0, 0, ARG0),
        /* 6 */ (AND_K, 0, 0, CLONE_NEWUSER),
        /* 7 */ (JEQ_K, 1, 2, CLONE_NEWUSER),
        /* 8 */ (RET_K, 0, 0, RET_ERRNO | libc::ENOSYS as u32),
        /* 9 */ (RET_K, 0, 0, RET_ERRNO | libc::EPERM as u32),
    ];
    let mut bytes = Vec::with_capacity(instructions.len() * 8);
    for (code, jt, jf, k) in instructions {
        bytes.extend_from_slice(&code.to_ne_bytes());
        bytes.push(jt);
        bytes.push(jf);
        bytes.extend_from_slice(&k.to_ne_bytes());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_to_whole_instructions() {
        let bytes = program(false).unwrap();
        assert!(!bytes.is_empty());
        assert_eq!(bytes.len() % 8, 0);
        // The guard for old bubblewrap goes in front of the same filter.
        let guarded = program(true).unwrap();
        assert_eq!(guarded.len(), bytes.len() + 10 * 8);
        assert!(guarded.ends_with(bytes));
    }

    /// Every jump of the guard lands inside it or on the first instruction
    /// of the compiled filter, never past it.
    #[test]
    fn guard_jumps_stay_in_range() {
        let guard = userns_guard().unwrap();
        let count = guard.len() / 8;
        for (index, instruction) in guard.chunks(8).enumerate() {
            let code = u16::from_ne_bytes([instruction[0], instruction[1]]);
            if code == 0x15 {
                for jump in [instruction[2], instruction[3]] {
                    assert!(index + 1 + jump as usize <= count, "instruction {index}");
                }
            }
        }
    }
}
