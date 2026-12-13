//! Variante de `pong` qui lance un pilote avant de répondre. Le pilote
//! est le seul détenteur de l'IRQ 12. Il confirme qu'il tourne, puis
//! calcule sans fin. Seul le démontage du superviseur peut le terminer.

use basalte_sys::{
    ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, Error, INIT_SELF, Rights, Syscall,
    THREAD_SPEC_VERSION, ThreadSpec, clock_now, handle_close, interrupt_create_line, memory_create,
    memory_map, memory_unmap, notification_create, process_create, process_grant, process_start,
    thread_create, wait,
};

use super::say;

const IRQ_ROOT: u64 = 3;
const CODE: u64 = 1 << 40;
const STACK: u64 = CODE + 8192;

core::arch::global_asm!(
    ".pushsection .text",
    ".globl driver_start, driver_end",
    "driver_start:",
    // Le premier argument du fil est la notification du superviseur.
    "mov esi, 1",
    "mov eax, {notify}",
    "syscall",
    "2:",
    "pause",
    "jmp 2b",
    "driver_end:",
    ".popsection",
    notify = const Syscall::Notify.number(),
);

unsafe extern "C" {
    static driver_start: u8;
    static driver_end: u8;
}

pub fn probe(attempt: u64) -> Result<(), Error> {
    let line = interrupt_create_line(IRQ_ROOT, 12)?;
    match attempt {
        0 => {}
        1 => say(b"supervisor: IRQ 12 recovered after fault\n"),
        _ => {
            handle_close(line)?;
            say(b"supervisor: IRQ 12 recovered after exit\n");
            return Ok(());
        }
    }
    let child = process_create(32, 1, 0, 0)?;
    process_grant(child, line, u64::from(Rights::RECEIVE.bits()))?;
    handle_close(line)?;
    if interrupt_create_line(IRQ_ROOT, 12) != Err(Error::Busy) {
        return Err(Error::BadState);
    }
    let code = memory_create(1)?;
    let stack = memory_create(1)?;
    let rw = ACCESS_READ | ACCESS_WRITE;
    let start = core::ptr::addr_of!(driver_start) as usize;
    let len = (core::ptr::addr_of!(driver_end) as usize).wrapping_sub(start);
    if !(1..=4096).contains(&len) {
        return Err(Error::BadState);
    }
    memory_map(u64::from(INIT_SELF), code, CODE, 0, 1, rw)?;
    // SAFETY: texte entre deux étiquettes de la même section, lisible,
    // vers une page RW distincte, juste projetée et de taille suffisante.
    unsafe { core::ptr::copy_nonoverlapping(start as *const u8, CODE as *mut u8, len) };
    memory_unmap(u64::from(INIT_SELF), CODE, 1)?;
    memory_map(child, code, CODE, 0, 1, ACCESS_READ | ACCESS_EXECUTE)?;
    memory_map(child, stack, STACK, 0, 1, rw)?;
    let ready = notification_create()?;
    let arg = process_grant(child, ready, u64::from(Rights::SEND.bits()))?;
    thread_create(
        child,
        &ThreadSpec {
            version: THREAD_SPEC_VERSION,
            entry: CODE,
            stack: STACK + 4096,
            arg,
            ..ThreadSpec::default()
        },
    )?;
    process_start(child)?;
    if wait(ready, clock_now(0)? + 2_000_000_000)? != 1 {
        return Err(Error::BadState);
    }
    say(b"supervisor: driver running with IRQ 12\n");
    Ok(())
}
