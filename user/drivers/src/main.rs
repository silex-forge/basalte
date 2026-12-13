//! Trois manifestes lancent le même service. Les ports de l'i8042 sont
//! toujours les poignées 2 et 3. La quatrième distingue la vérification
//! des seuls ports, celle de la racine des interruptions (compteurs et
//! réservation des broches) et le pilote limité à l'IRQ du clavier.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::{
    Error, MAX_SPIN_NS, ObjectType, Rights, Syscall, clock_now, debug_write, handle_close,
    handle_info, info_word, interrupt_ack, interrupt_bind, interrupt_create_line,
    interrupt_msi_message, ioports_derive, ioports_read, ioports_write, notification_create,
    process_exit, spin_delay, syscall, system_interrupt_counts, wait,
};

#[used]
static TEST_BUILD: [u8; 25] = *b"BASALTE-TEST-BUILD: i8042";

const DATA: u64 = 2;
const COMMAND: u64 = 3;
const IRQ: u64 = 4;
const DATA_PORT: u64 = 0x60;
const STATUS_PORT: u64 = 0x64;
const OUTPUT_FULL: u8 = 1;
const INPUT_FULL: u8 = 2;
const TIMEOUT: u64 = 2_000_000_000;

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"i8042: FAILED ");
    say(why);
    say(b"\n");
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"clock"))
}

fn status() -> u8 {
    ioports_read(COMMAND, STATUS_PORT).unwrap_or_else(|_| fail(b"status"))
}

fn until(mask: u8, value: u8) {
    let end = now() + TIMEOUT;
    while status() & mask != value {
        check(now() < end, b"controller timeout");
        core::hint::spin_loop();
    }
}

fn write(h: u64, port: u64, byte: u8) {
    until(INPUT_FULL, 0);
    if ioports_write(h, port, byte).is_err() {
        fail(b"write");
    }
}

fn read() -> u8 {
    until(OUTPUT_FULL, OUTPUT_FULL);
    ioports_read(DATA, DATA_PORT).unwrap_or_else(|_| fail(b"read"))
}

/// Vide les octets du micrologiciel, active le clavier et la traduction
/// du jeu 2 en jeu 1. La broche est encore masquée pendant les réponses
/// du contrôleur et l'acquittement du clavier.
fn configure() {
    for h in [DATA, COMMAND] {
        let expected = info_word(ObjectType::IoPorts, Rights::READ | Rights::WRITE, false);
        check(
            handle_info(h, 0).map(|i| i.word) == Ok(expected),
            b"port rights",
        );
    }
    for _ in 0..32 {
        if status() & OUTPUT_FULL == 0 {
            break;
        }
        let _ = read();
    }
    check(status() & OUTPUT_FULL == 0, b"drain");
    write(COMMAND, STATUS_PORT, 0x20);
    let config = (read() | 0x41) & !0x10;
    write(COMMAND, STATUS_PORT, 0x60);
    write(DATA, DATA_PORT, config);
    write(DATA, DATA_PORT, 0xF4);
    check(read() == 0xFA, b"keyboard acknowledgement");
}

fn ports() {
    check(
        ioports_read(DATA, STATUS_PORT) == Err(Error::InvalidArgument),
        b"unbounded read",
    );
    check(
        ioports_write(COMMAND, DATA_PORT, 0) == Err(Error::InvalidArgument),
        b"unbounded write",
    );
    check(
        ioports_read(COMMAND, 0x1_0064) == Err(Error::InvalidArgument),
        b"truncated port",
    );
    check(
        syscall(Syscall::IoPortsWrite, [DATA, DATA_PORT, 256, 0, 0, 0]).result()
            == Err(Error::InvalidArgument),
        b"truncated byte",
    );
    check(
        ioports_derive(DATA, 0x60, 5) == Err(Error::AccessDenied),
        b"extended ports",
    );
    check(
        handle_close(DATA).is_ok() && ioports_read(DATA, DATA_PORT) == Err(Error::InvalidHandle),
        b"stale handle",
    );
    say(b"ioports: 60/64 read and write, bounds and rights checked\n");

    check(
        spin_delay(MAX_SPIN_NS + 1) == Err(Error::InvalidArgument),
        b"unbounded delay",
    );
    let mut best = u64::MAX;
    for _ in 0..8 {
        let before = now();
        check(spin_delay(1_000_000).is_ok(), b"delay");
        let elapsed = now() - before;
        check(elapsed >= 1_000_000, b"short delay");
        best = best.min(elapsed);
    }
    check(best < 10_000_000, b"whole tick");
    let mut line = *b"ioports: 1 ms delay, best 0000000 ns\n";
    for digit in line[26..33].iter_mut().rev() {
        *digit += (best % 10) as u8;
        best /= 10;
    }
    say(&line);
}

fn bind(line: u64) -> u64 {
    let n = notification_create().unwrap_or_else(|_| fail(b"notification"));
    check(interrupt_bind(line, n, 8).is_ok(), b"bind");
    check(wait(n, 0) == Err(Error::WouldBlock), b"early notification");
    n
}

fn next(n: u64, code: u8) {
    check(wait(n, now() + TIMEOUT) == Ok(8), b"IRQ timeout");
    check(read() == code, b"scan code");
}

fn ack(line: u64) {
    check(interrupt_ack(line).is_ok(), b"ack");
}

fn received() -> u64 {
    system_interrupt_counts(IRQ, 0)
        .unwrap_or_else(|_| fail(b"statistics"))
        .0
}

fn reserve(irq: u64) -> u64 {
    let h = interrupt_create_line(IRQ, irq).unwrap_or_else(|_| fail(b"reserve"));
    check(
        interrupt_create_line(IRQ, irq) == Err(Error::Busy),
        b"duplicate",
    );
    check(
        interrupt_msi_message(h) == Err(Error::InvalidArgument),
        b"ISA as MSI",
    );
    h
}

fn lines() {
    for irq in [0, 2] {
        check(
            interrupt_create_line(IRQ, irq) == Err(Error::AccessDenied),
            b"reserved IRQ",
        );
    }
    check(
        interrupt_create_line(IRQ, 16) == Err(Error::InvalidArgument),
        b"invalid IRQ",
    );
    check(handle_close(reserve(12)).is_ok(), b"release mouse");
    check(handle_close(reserve(12)).is_ok(), b"reuse mouse");
    let line = reserve(1);
    let n = bind(line);
    let before = received();
    say(b"irq-line: ready\n");
    next(n, 0x1E);
    // Le relâchement arrive au contrôleur avant tout acquittement. Le
    // compteur du processeur dit ce que la broche a laissé passer : rien
    // sur une ligne de niveau (masquée jusqu'à l'acquittement), une
    // interruption sur une ligne sur front (jamais masquée, car un front
    // survenu sous le masque serait perdu), que la porte retient.
    check(read() == 0x9E, b"break code");
    // Trois battements passent : celui qui lève l'étranglement d'un
    // front retenu ne signale rien, et la priorité de tâche du cœur qui
    // reçoit la ligne retombe (sur plusieurs cœurs aussi).
    let end = now() + 30_000_000;
    while now() < end {
        core::hint::spin_loop();
    }
    check(wait(n, 0) == Err(Error::WouldBlock), b"second signal");
    let seen = match received() - before {
        1 => {
            ack(line);
            check(wait(n, 0) == Err(Error::WouldBlock), b"signal after ack");
            say(b"irq-line: masked until ack, ready again\n");
            1
        }
        2 => {
            ack(line);
            check(wait(n, 0) == Ok(8), b"edge lost");
            ack(line);
            check(wait(n, 0) == Err(Error::WouldBlock), b"third signal");
            say(b"irq-line: held until ack, signalled once, ready again\n");
            2
        }
        _ => fail(b"interrupt count after the break"),
    };
    next(n, 0x30);
    check(received() == before + seen + 1, b"interrupt count");
    check(handle_close(line).is_ok(), b"release keyboard");
    check(
        read() == 0xB0 && received() == before + seen + 1,
        b"unmasked after close",
    );
    check(handle_close(reserve(1)).is_ok(), b"reuse keyboard");
    raised_before_bind();
    say(b"irq-line: IRQ 1 and 12 released\n");
}

/// Une ligne déjà levée au moment de la liaison : une touche arrive quand
/// personne ne tient IRQ 1 (broche masquée), son octet attend dans le
/// contrôleur, qui garde la ligne levée. Le pilote se lie ensuite. Deux
/// issues, dites chacune par sa ligne : la liaison signale aussitôt
/// (ligne de niveau, ou front gardé par le contrôleur d'interruptions),
/// ou rien ne vient tant que le contrôleur n'est pas vidé — pas même pour
/// l'octet du relâchement, qui ne produit aucun front nouveau. Dans les
/// deux cas, un pilote qui vide son périphérique après s'être lié reçoit
/// la suite ; c'est la règle écrite au manuel.
fn raised_before_bind() {
    say(b"irq-line: unbound, a key is expected\n");
    until(OUTPUT_FULL, OUTPUT_FULL);
    let line = reserve(1);
    let n = notification_create().unwrap_or_else(|_| fail(b"notification"));
    check(interrupt_bind(line, n, 8).is_ok(), b"bind");
    // Plus long que l'appui (150 ms) : le relâchement est parti aussi.
    match wait(n, now() + 400_000_000) {
        Ok(8) => {
            check(read() == 0x2E, b"scan code of the early key");
            ack(line);
            say(b"irq-line: raised before bind, signalled at bind\n");
        }
        Err(Error::TimedOut) => {
            check(read() == 0x2E, b"scan code of the early key");
            say(b"irq-line: raised before bind, silent until drained\n");
        }
        _ => fail(b"wait after a late bind"),
    }
    next(n, 0xAE);
    ack(line);
    say(b"irq-line: drained, waiting for the next key\n");
    next(n, 0x20);
    ack(line);
    next(n, 0xA0);
    ack(line);
    check(handle_close(line).is_ok(), b"release keyboard again");
}

fn keyboard() {
    check(
        interrupt_create_line(IRQ, 12) == Err(Error::AccessDenied),
        b"IRQ authority",
    );
    let n = bind(IRQ);
    say(b"keyboard: ready\n");
    next(n, 0x2D);
    ack(IRQ);
    next(n, 0xAD);
    ack(IRQ);
    say(b"keyboard: x pressed 2d released ad\n");
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_: u64) -> ! {
    configure();
    match handle_info(IRQ, 0) {
        Err(Error::InvalidHandle) => ports(),
        Ok(i) if i.word == info_word(ObjectType::Interrupt, Rights::RECEIVE, false) => keyboard(),
        Ok(i)
            if i.word
                == info_word(
                    ObjectType::Interrupt,
                    Rights::valid_for(ObjectType::Interrupt).without(Rights::RECEIVE),
                    false,
                ) =>
        {
            lines()
        }
        _ => fail(b"unexpected IRQ rights"),
    }
    process_exit(0)
}
