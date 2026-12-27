//! Noyau Basalte : reçoit le `BootInfo` du chargeur, affiche sa bannière et la
//! mémoire utilisable sur le port série, puis arrête QEMU.
#![no_std]
#![no_main]

extern crate alloc;

/// Marque de la décomposition du coût d'un passage (fonctionnalité
/// `bench-trace`, `bench::trace`) ; rien sans elle.
macro_rules! trace_mark {
    ($seg:ident) => {
        #[cfg(feature = "bench-trace")]
        $crate::bench::trace::mark($crate::bench::trace::Seg::$seg);
    };
}

mod apic;
#[cfg(feature = "bench")]
mod bench;
mod bootimg;
mod bootraw;
mod bootstack;
mod console;
mod context;
mod cpu;
mod diagnostic;
mod dispatch;
mod display;
mod entry;
mod exit;
mod features;
mod frames;
mod heap;
mod iommu;
mod layout;
mod marks;
mod objects;
mod pcid;
mod physmap;
mod port;
mod power;
mod screen;
mod selftest;
mod smbios;
mod smp;
mod sync;
mod sysinfo;
mod takeover;
mod timer;
mod trap;
mod usercopy;
mod userinit;
mod usertest;
mod vmm;
mod wallclock;
mod window;

use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU32, Ordering};

use basalte_apic::{CHECK_HZ, TICK_HZ};
use basalte_boot_info::handoff::{MARK_KERNEL_ENTERED, MARK_KERNEL_SCREEN, MARK_KERNEL_TRAPS};
use basalte_boot_info::{
    BootInfo, MemoryRegion, NonRamCheck, are_valid_regions, has_overlapping_usable,
    is_boot_info_address, is_valid_header, is_valid_phys_offset, is_valid_pixel_format,
    usable_bytes,
};
use exit::{ExitCode, exit_qemu};

const BYTES_PER_MIB: u64 = 1024 * 1024;

/// Point d'entrée, appelé par le chargeur avec `rsp = KERNEL_STACK_TOP - 8`
/// (adresse de retour nulle empilée, comme après un `call`), interruptions
/// coupées et NX actif.
///
/// Bavard au plus tôt, pour une machine sans port série : un pavé de
/// couleur à l'écran dès l'entrée, par la fenêtre du tampon d'image que
/// le chargeur a posée (module `marks` : rien à projeter), un autre une
/// fois les tables chargées, un dernier après l'ouverture de l'écran en
/// démarrage de diagnostic ; les
/// tables du noyau d'abord (GDT, TSS, IDT — dès lors toute exception est décrite
/// par une panique, au lieu de tomber dans les gestionnaires du
/// micrologiciel, qui figent la machine sans un mot), puis la bannière,
/// l'écran et la région du journal préservé, ouverts par lecture brute du
/// contrat (jamais de panique). Chaque étape suivante est annoncée
/// **avant** d'être faite : la dernière ligne visible nomme l'étape qui
/// n'a pas fini. Après le retrait de la moitié basse, plus rien n'en est
/// accessible.
///
/// `boot_info` arrive en pointeur brut : sa signature et sa version sont lues
/// champ par champ avant qu'une référence `&BootInfo` n'existe (voir
/// `validated_boot_info`).
#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(boot_info: *const BootInfo) -> ! {
    let start_tsc = cpu::rdtsc();
    // Gardée avant toute vérification : une panique, même celle d'un
    // processeur refusé, y cherchera l'écran, la région du journal et le
    // mode de diagnostic.
    bootraw::remember(boot_info);
    // Profondeur de la pile du chargeur, lue quand le noyau la quitte.
    bootstack::paint_loader_stack();
    // Première marque à l'écran, par la fenêtre que le chargeur a posée :
    // le noyau est entré.
    marks::paint(MARK_KERNEL_ENTERED);
    #[cfg(any(
        feature = "selftest-bad-pixel-format",
        feature = "selftest-no-framebuffer",
        feature = "selftest-diagnostic"
    ))]
    selftest::spoil_boot_info(boot_info);
    trap::load();
    marks::paint(MARK_KERNEL_TRAPS);
    println!("silex {}", env!("CARGO_PKG_VERSION"));
    // La variante, dite par la condition même qui compile ou non les
    // appels de développement dans la table des appels (`dispatch`).
    println!(
        "kernel: {}",
        if dispatch::DEVELOPMENT {
            "development (debug system calls present)"
        } else {
            "shipped (no development system calls)"
        }
    );
    marks::report();
    console::open_screen_early();
    // Peint après le texte, en diagnostic seulement (il recouvre un coin
    // du texte) : seul ce pavé reste, en bas à droite.
    if bootraw::is_diagnostic() {
        marks::paint(MARK_KERNEL_SCREEN);
    }
    // La région du journal préservé, si le chargeur en a réservé une,
    // reçoit ce qui a déjà été dit : sans allocateur, donc dès maintenant.
    #[cfg(not(feature = "selftest-dmesg"))]
    console::preserve_early();
    println!("start: dropping the firmware's lower half");
    takeover::unmap_lower_half();
    println!("start: checking the processor");
    sync::check_interrupt_masking();
    if cfg!(feature = "selftest-panic") {
        panic!("selftest");
    }
    #[cfg(feature = "selftest-adverse")]
    selftest::adverse_start();
    features::init(0);
    println!("start: reading the boot contract");
    let boot_info = validated_boot_info(boot_info);
    diagnostic::init(boot_info.is_diagnostic());
    let regions = regions(boot_info);
    // `usable_bytes` suppose qu'aucune région `Usable` n'en chevauche une
    // autre : le chargeur l'a exclu, le noyau le vérifie.
    if has_overlapping_usable(regions) {
        panic!("memory: overlapping regions");
    }
    let usable = usable_bytes(regions);
    sysinfo::set_memory(usable, basalte_boot_info::ram_bytes(regions));
    println!("memory: {} MiB usable", usable / BYTES_PER_MIB);
    if boot_info.is_truncated() {
        println!("memory: map truncated");
    }
    if boot_info.unmapped_regions_reserved() {
        println!("memory: unmapped regions reserved");
    }
    if !takeover::lower_half_is_unmapped() {
        panic!("lower half still present in the root table");
    }
    println!("paging: lower half unmapped");
    let pages = physmap::check_kernel_aliases(takeover::active_root());
    println!("paging: physmap aliases checked ({pages} pages)");
    let truncated = boot_info.is_truncated();
    match physmap::check_non_ram_unmapped(takeover::active_root(), regions, truncated) {
        NonRamCheck::Check => println!(
            "paging: physmap excludes non-RAM ({:#x} unmapped)",
            physmap::NON_RAM_SAMPLE
        ),
        NonRamCheck::ListedAsRam => println!(
            "paging: physmap non-RAM check skipped ({:#x} listed as RAM)",
            physmap::NON_RAM_SAMPLE
        ),
        NonRamCheck::MapTruncated => {
            println!("paging: physmap non-RAM check skipped (map truncated)");
        }
    }
    physmap::check_usable_mapped(takeover::active_root(), regions);
    println!("paging: usable regions mapped");
    bootimg::init(boot_info, regions);
    wallclock::init(boot_info);
    if cfg!(feature = "selftest-lowhalf") {
        println!("lowhalf: probing");
        let _ = takeover::probe_low_byte();
        println!("lowhalf: STILL MAPPED");
        exit_qemu(ExitCode::Failure);
    }
    let unmanaged = frames::init(regions);
    let (free, total) = frames::counts();
    println!("frames: {free} free of {total}");
    match frames::arena() {
        Some(arena) => println!(
            "dma: {} MiB at {:#x}",
            frames::DMA_ARENA_BYTES / BYTES_PER_MIB,
            arena.start
        ),
        None => println!("dma: none, no 16 MiB contiguous region"),
    }
    if unmanaged > 0 {
        println!(
            "frames: {unmanaged} usable frames ({} MiB) left unmanaged, no room for their metadata",
            unmanaged * basalte_arch::PAGE_SIZE / BYTES_PER_MIB
        );
    }
    heap::check_top_level();
    vmm::check_remap();
    heap::init();
    heap::self_test();
    println!("heap: ok");
    // Scénario `dmesg` : seize trames tiennent lieu de région préservée.
    #[cfg(feature = "selftest-dmesg")]
    selftest::dmesg();
    #[cfg(feature = "selftest-oom")]
    selftest::oom();
    #[cfg(feature = "selftest-heap-guard")]
    selftest::heap_guard();
    trap::init_ist_stacks();
    // La pile du chargeur (64 Kio) est quittée pour celle du noyau, sous
    // sa garde (0.17.2) : tout le reste du démarrage, et chaque entrée du
    // cœur 0 dans le noyau, s'y tiennent.
    bootstack::switch(
        boot_continued,
        boot_info as *const BootInfo as u64,
        start_tsc,
    )
}

/// Suite de [`_start`] sur la pile du noyau ([`bootstack::switch`]) :
/// `boot_info` déjà validé, `start_tsc` lu à l'entrée.
extern "sysv64" fn boot_continued(boot_info: u64, start_tsc: u64) -> ! {
    // SAFETY: adresse du `BootInfo` validé par `validated_boot_info`,
    // `'static` (la projection physique ne change pas).
    let boot_info: &'static BootInfo = unsafe { &*(boot_info as *const BootInfo) };
    let regions = regions(boot_info);
    let acpi = apic::tables(boot_info.rsdp);
    let plan = smp::plan(&acpi.madt, regions);
    entry::init(plan.cpus());
    trap::self_test();
    println!("traps: ok");
    #[cfg(feature = "selftest-page-fault")]
    selftest::page_fault();
    #[cfg(feature = "selftest-divide-error")]
    selftest::divide_error();
    #[cfg(feature = "selftest-stack-overflow")]
    selftest::stack_overflow();
    #[cfg(feature = "selftest-early-vector-32")]
    selftest::early_vector_32();
    apic::mask_pic();
    let mode = apic::init(&acpi);
    apic::check_tables_kept(regions);
    apic::enumerate_tables(boot_info.rsdp, regions);
    smbios::init(boot_info, regions);
    let io = apic::mask_ioapics(&acpi.madt, regions);
    println!(
        "ioapic: {} pins masked ({} IOAPIC{}, {} found unmasked)",
        io.pins,
        io.ioapics,
        if io.ioapics > 1 { "s" } else { "" },
        io.were_unmasked
    );
    #[cfg(feature = "selftest-interrupt-17")]
    selftest::interrupt_17();
    let tsc = timer::tsc_frequency(boot_info);
    println!("tsc: {tsc}");
    let tsc_hz = tsc.hz();
    // Attentes réglées sur l'horloge (étalonnage et contrôles de la
    // minuterie, départ des autres cœurs) : ôtées du démarrage que juge
    // un noyau de banc (0.24.0).
    #[cfg(feature = "bench")]
    let clock_waits = cpu::rdtsc();
    let timer_hz = timer::calibrate(tsc_hz);
    let tick_count = timer::tick_count(timer_hz, TICK_HZ);
    println!("apic: {mode}, timer {TICK_HZ} Hz");
    timer::check(timer::tick_count(timer_hz, CHECK_HZ), tsc_hz);
    timer::arm(tick_count, tsc_hz);
    diagnostic::arm_trial(tsc_hz);
    trap::check_device_interrupt();
    sync::check_interrupts_with_timer(tsc_hz);
    #[cfg(feature = "selftest-tick-wall")]
    selftest::tick_wall();
    apic::enable_write_combining();
    window::combine_screen();
    smp::start(plan, tsc_hz);
    smp::check(tsc_hz);
    #[cfg(feature = "bench")]
    bench::set_clock_waits(cpu::rdtsc() - clock_waits);
    #[cfg(feature = "bench-regression")]
    bench::injected_regression(bench::BOOT_REGRESSION_STEPS);
    if cfg!(feature = "selftest-panic-smp") {
        panic!("selftest on cpu 0");
    }
    let map_complete = !boot_info.is_truncated() && !boot_info.unmapped_regions_reserved();
    let regions = display::with_recorded(regions);
    // Sans carte mémoire complète, rien ne se juge : ni zone percée, ni
    // image du micrologiciel gardée.
    let display = if map_complete {
        display::find(&acpi, regions, &boot_info.framebuffer)
    } else {
        display::Spans::default()
    };
    iommu::init(
        &acpi,
        frames::arena().map(|a| (a.start, a.pages)),
        display.inherited,
    );
    let display = display.without_open_table();
    objects::init(
        regions,
        &acpi,
        io.lines,
        map_complete,
        boot_info.framebuffer,
        display,
    );
    objects::self_test();
    objects::seal_self_test();
    println!("caps: ok");
    features::report();
    #[cfg(feature = "bench")]
    bench::spec_cost(tsc_hz);
    context::self_test();
    usertest::run();
    println!("entry: ok");
    println!(
        "stack: boot {} bytes used of {}, loader stack {} of {} before the switch",
        bootstack::used(),
        bootstack::SIZE,
        bootstack::loader_used(),
        bootstack::LOADER_SIZE
    );
    #[cfg(feature = "selftest-quota")]
    objects::quota_exhaust(tsc_hz);
    match userinit::run(start_tsc, tsc_hz) {
        dispatch::Exit::Code(0) => {
            bootstack::report_cpus();
            #[cfg(feature = "bench-trace")]
            bench::trace::report(tsc_hz);
            #[cfg(feature = "selftest-adverse")]
            selftest::write_sealed();
        }
        dispatch::Exit::Code(code) => {
            console::take_screen_back();
            println!("kernel: init exited (code {code:#x})");
            exit_qemu(ExitCode::Failure)
        }
        dispatch::Exit::Fault {
            vector,
            error,
            address,
            ..
        } => {
            console::take_screen_back();
            println!(
                "kernel: init exited (fault: vector {vector}, error {error:#x}, at {address:#x})"
            );
            exit_qemu(ExitCode::Failure)
        }
    }
    // `init` a fini en code 0 : sa dernière ligne, `init: all checks
    // passed`, tient lieu de l'ancien `boot: ok`.
    exit_qemu(ExitCode::Success)
}

/// `BootInfo` reçu du chargeur, après vérification de son adresse
/// (alignée, structure entière dans la moitié de la projection physique ;
/// panique `invalid boot info: bad address` sinon), de sa présence dans
/// les tables actives (chaque page de la structure projetée ; panique
/// `invalid boot info: unmapped` sinon, avant toute lecture), de sa
/// signature et de sa version (panique `invalid boot info` sinon), puis du
/// début de la projection physique qu'il annonce (panique `invalid boot
/// info: bad phys_offset` s'il n'est pas `PHYS_OFFSET`).
fn validated_boot_info(ptr: *const BootInfo) -> &'static BootInfo {
    if !is_boot_info_address(ptr as u64) {
        panic!("invalid boot info: bad address");
    }
    if !physmap::is_mapped(
        takeover::active_root(),
        ptr as u64,
        size_of::<BootInfo>() as u64,
    ) {
        panic!("invalid boot info: unmapped");
    }
    // SAFETY: `ptr` est aligné, la structure entière est dans
    // `[PHYS_OFFSET, KERNEL_BASE)` et chacune de ses pages est projetée
    // dans les tables actives (vérifié ci-dessus) : la lecture ne peut pas
    // fauter. Contrat du chargeur, quelle que soit sa version : `ptr`
    // désigne dans la projection physique au moins les 12 premiers octets
    // d'un `BootInfo` (signature `u64` puis version `u32`), jamais libérés.
    // Seuls ces deux entiers sont lus, par des lectures brutes sans
    // référence à la structure entière : tout motif de bits y est valide.
    let (magic, version) = unsafe {
        (
            (&raw const (*ptr).magic).read(),
            (&raw const (*ptr).version).read(),
        )
    };
    if !is_valid_header(magic, version) {
        panic!("invalid boot info");
    }
    // Le format des points est une énumération dans le type : son code est
    // lu comme l'entier qu'il occupe et vérifié avant qu'une référence à
    // la structure n'existe (un code inconnu derrière une référence serait
    // un comportement indéfini). Le chargeur n'est pas cru sur parole.
    // SAFETY: comme ci-dessus ; lecture brute d'un `u32`, tout motif de
    // bits y est valide.
    let format = unsafe { (&raw const (*ptr).framebuffer.format).cast::<u32>().read() };
    if !is_valid_pixel_format(format) {
        panic!("invalid boot info: bad pixel format");
    }
    // SAFETY: signature et version vérifiées : la structure a été écrite par
    // un chargeur de ce format, qui y a placé des valeurs valides pour chaque
    // champ (énumérations comprises) ; elle reste en mémoire `LOADER_DATA`
    // réservée, jamais modifiée ni libérée pendant toute la vie du noyau.
    let info = unsafe { &*ptr };
    if !is_valid_phys_offset(info.phys_offset) {
        panic!("invalid boot info: bad phys_offset");
    }
    info
}

/// Carte mémoire transmise par le chargeur ; panique `invalid boot info:
/// bad regions` si le tableau est mal aligné, trop long ou hors de la
/// moitié de la projection physique, `invalid boot info: unmapped` si une
/// de ses pages n'est pas projetée (vérifié avant toute lecture).
fn regions(boot_info: &'static BootInfo) -> &'static [MemoryRegion] {
    if !are_valid_regions(boot_info.regions_ptr as u64, boot_info.regions_len) {
        panic!("invalid boot info: bad regions");
    }
    // `usize` fait 64 bits sur x86_64 : la conversion est exacte.
    let len = boot_info.regions_len as usize;
    if len == 0 {
        return &[];
    }
    // Pas de débordement : `are_valid_regions` borne le tableau à
    // `isize::MAX` octets.
    let bytes = boot_info.regions_len * size_of::<MemoryRegion>() as u64;
    if !physmap::is_mapped(takeover::active_root(), boot_info.regions_ptr as u64, bytes) {
        panic!("invalid boot info: unmapped");
    }
    // SAFETY: vérifié ci-dessus : `regions_ptr` est aligné, non nul (il est
    // au-dessus de `PHYS_OFFSET`), les `len * size_of::<MemoryRegion>()`
    // octets (au plus `isize::MAX`) sont dans `[PHYS_OFFSET, KERNEL_BASE)`
    // et chacune de leurs pages est projetée dans les tables actives.
    // Contrat du chargeur (non vérifiable ici) : ce sont `len` régions
    // initialisées, dans la projection de la mémoire vive, jamais modifiées
    // ni libérées pendant toute la vie du noyau.
    unsafe { core::slice::from_raw_parts(boot_info.regions_ptr, len) }
}

/// Écrit `panic: <message>` puis l'emplacement, et arrête QEMU en échec.
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    // Plus aucune interruption : la console est prise de force
    // (`console::panic_print`), une panique survenue pendant un affichage
    // ne se bloque pas sur son verrou. Le message entre dans le journal
    // (et sa région préservée, drapeau de panique levé) et sort sur le
    // port série, dont l'attente est bornée : la panique finit toujours.
    cpu::disable_interrupts();
    // Les autres cœurs s'arrêtent avant que rien ne soit écrit : la
    // console et l'écran ne sont plus qu'à ce cœur.
    let stopped = smp::stop_others();
    // Panique pendant l'écriture d'une panique : la deuxième renonce à
    // l'écran (sa projection ou son dessin est peut-être la cause) et
    // s'écrit au journal et sur le port série ; la troisième n'écrit plus
    // rien. La panique finit toujours.
    static PANICS: AtomicU32 = AtomicU32::new(0);
    match PANICS.fetch_add(1, Ordering::Relaxed) {
        0 => {}
        1 => {
            console::give_up_screen();
            console::panic_print(format_args!("panic: nested, screen given up\n"));
        }
        _ => diagnostic::after_silent_panic(),
    }
    if cfg!(feature = "selftest-panic-nested") {
        panic!("selftest: nested panic");
    }
    match info.location() {
        Some(location) => console::panic_print(format_args!(
            "panic: {}\n  at {}:{}\n",
            info.message(),
            location.file(),
            location.line()
        )),
        None => console::panic_print(format_args!("panic: {}\n", info.message())),
    }
    if let Some((stopped, others)) = stopped {
        console::panic_print(format_args!(
            "smp: {stopped} of {others} other cpus stopped\n"
        ));
    }
    #[cfg(feature = "selftest-dmesg-panic")]
    selftest::dmesg_after_panic();
    #[cfg(feature = "selftest-panic-hold")]
    selftest::hold_after_panic();
    // Démarrage de diagnostic : redémarrage à chaud, le journal préservé
    // porte la panique.
    diagnostic::after_panic();
    exit_qemu(ExitCode::Failure)
}
