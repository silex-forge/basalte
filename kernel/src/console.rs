//! Console du noyau : tout ce qu'il dit entre dans son **journal** (tampon
//! circulaire de taille fixe, sans allocation, le « dmesg » du système),
//! dont le port série (l'UART de COM1) et la région préservée d'un
//! démarrage à l'autre sont deux sorties.
//!
//! - Le journal reçoit chaque ligne, que l'UART existe ou non.
//! - L'UART absente est vue à sa programmation et coupée ; une UART dont
//!   l'émetteur reste plein un délai entier l'est aussi : le noyau n'attend
//!   jamais le port série plus d'un délai borné, une fois.
//! - La région préservée (`MemoryKind::PreservedLog`, contrat de démarrage
//!   version 11) est un miroir en écriture seule du journal, tenu à jour
//!   ligne par ligne : le chargeur la relit au démarrage suivant. Le noyau
//!   n'en lit jamais rien.
//!
//! Rien de secret n'entre dans le journal : il sort en clair sur le port
//! série et, par le chargeur, dans un fichier du volume de démarrage.

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

use basalte_boot_info::dmesg::{self, Journal};
use basalte_boot_info::{MemoryRegion, PreservedLogRefusal, preserved_log_region};
use basalte_uart16550::{COM1, Uart};

use basalte_screen::{Geometry, NoPixels, Style};

use crate::bootraw;
use crate::cpu;
use crate::port::X86Ports;
use crate::screen::{self, Surface};
use crate::sync::SpinLock;
use crate::window::{self, WindowError};

/// Octets d'une ligne tenus avant d'entrer dans le journal : une ligne y
/// entre d'un seul tenant (une mise à jour du miroir par ligne), une ligne
/// plus longue en plusieurs morceaux.
const LINE_BYTES: usize = 256;

/// UART pas encore programmée.
const UART_NEW: u8 = 0;
/// UART programmée, vivante.
const UART_ALIVE: u8 = 1;
/// UART absente, ou coupée après un délai dépassé.
const UART_DEAD: u8 = 2;

/// État de la console, derrière son verrou. Tout à zéro au départ : la
/// structure, dont les 64 Kio du journal, est dans la section `.bss` et ne
/// pèse rien dans l'image du noyau.
struct Console {
    /// État de l'UART de COM1 (`UART_NEW`, `UART_ALIVE`, `UART_DEAD`),
    /// programmée au premier affichage.
    uart: u8,
    /// Journal du noyau.
    journal: Journal<{ dmesg::TEXT_BYTES }>,
    /// Région préservée, projetée par [`preserve`] ; écrite, jamais lue.
    mirror: Option<&'static mut [u8]>,
    /// Ligne en cours.
    line: [u8; LINE_BYTES],
    line_len: usize,
    /// Grille de texte de l'écran ; sans géométrie tant que l'écran n'est
    /// pas ouvert, elle ignore alors ce qu'on lui écrit.
    screen: basalte_screen::Console,
    /// Tampon d'écran projeté, ou [`Surface::NONE`].
    surface: Surface,
    /// Vrai tant que le noyau dessine : de l'ouverture de l'écran à sa
    /// projection par un service, puis dans la panique. Sinon la grille avance
    /// sans rien dessiner.
    drawing: bool,
    /// L'attache de la région préservée a été tentée (une seule fois).
    mirror_tried: bool,
    /// Adresse (projection physique) de la copie du journal lisible par
    /// `init` (0.6.21), nulle tant qu'il n'y en a pas. Une adresse, pas
    /// une référence : des processus lisent ces pages, la référence
    /// exclusive n'existe que le temps d'une écriture, console tenue.
    reader: u64,
    /// Cycles du TSC passés à peindre et à dessiner depuis l'ouverture.
    draw_cycles: u64,
}

static CONSOLE: SpinLock<Console> = SpinLock::new(Console {
    uart: UART_NEW,
    journal: Journal::new(),
    mirror: None,
    line: [0; LINE_BYTES],
    line_len: 0,
    screen: basalte_screen::Console::new(),
    surface: Surface::NONE,
    drawing: false,
    mirror_tried: false,
    reader: 0,
    draw_cycles: 0,
});

impl Console {
    /// La ligne en cours entre dans le journal (et son miroir).
    fn flush(&mut self) {
        let len = core::mem::take(&mut self.line_len);
        let reader = reader_slice(self.reader);
        self.journal
            .append_to(&self.line[..len], [self.mirror.as_deref_mut(), reader]);
    }

    /// Écrit sur l'écran : dessiné si le noyau en est le propriétaire,
    /// porté dans la grille seulement sinon.
    fn show(&mut self, bytes: &[u8]) {
        if self.drawing {
            let start = cpu::rdtsc();
            self.screen.write(bytes, &mut self.surface);
            cpu::store_fence();
            self.draw_cycles += cpu::rdtsc() - start;
        } else {
            self.screen.write(bytes, &mut NoPixels);
        }
    }

    /// Donne sa géométrie à la grille de texte, qui reçoit tout ce que le
    /// journal tient déjà (et la ligne en cours). Rien n'est projeté ni
    /// dessiné : de la mémoire du noyau seulement.
    fn attach_grid(&mut self, geometry: Geometry) {
        self.screen.attach(geometry);
        let (first, second) = self.journal.text();
        self.screen.write(first, &mut NoPixels);
        self.screen.write(second, &mut NoPixels);
        self.screen
            .write(&self.line[..self.line_len], &mut NoPixels);
    }

    /// Peint tout l'écran de la grille, puis le noyau y dessine. La
    /// surface est connue avant le premier point : si une écriture faute,
    /// la panique sait qu'un écran existe et qu'il n'est pas sûr.
    fn paint(&mut self) {
        let start = cpu::rdtsc();
        self.screen.repaint(&mut self.surface);
        cpu::store_fence();
        self.draw_cycles += cpu::rdtsc() - start;
        self.drawing = true;
    }

    /// Ouvre l'écran : grille attachée, puis écran peint d'un coup.
    fn open_screen(&mut self, geometry: Geometry, surface: Surface) {
        self.attach_grid(geometry);
        self.surface = surface;
        if surface.is_some() {
            self.paint();
        }
    }

    /// Dans la panique, une fois le message au journal : projette l'écran
    /// s'il ne l'est pas (contrat brut), et le peint de la grille.
    fn paint_for_panic(&mut self) {
        if !self.surface.is_some()
            && let Some(geometry) = self.screen.geometry()
            && let Some((addr, described)) = screen::describe_for_panic()
            && described == geometry
            && let Ok(surface) = screen::map(addr, &geometry)
        {
            self.surface = surface;
        }
        if self.surface.is_some() {
            self.paint();
        }
    }
}

impl Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        // L'UART d'abord : ce qui est dit sort au plus tôt. Elle n'échoue
        // jamais (`write_str` rend toujours `Ok`) et n'attend qu'un délai
        // borné, une fois, si elle est absente ou bloquée.
        if self.uart != UART_DEAD {
            let mut uart = if self.uart == UART_NEW {
                Uart::new(X86Ports, COM1)
            } else {
                Uart::attach(X86Ports, COM1)
            };
            let _ = uart.write_str(s);
            self.uart = if uart.is_alive() {
                UART_ALIVE
            } else {
                UART_DEAD
            };
        }
        self.show(s.as_bytes());
        for &b in s.as_bytes() {
            if self.line_len == LINE_BYTES {
                self.flush();
            }
            self.line[self.line_len] = b;
            self.line_len += 1;
            if b == b'\n' {
                self.flush();
            }
        }
        Ok(())
    }
}

/// Écrit `args` dans le journal et sur ses sorties.
pub fn print(args: fmt::Arguments) {
    let mut console = CONSOLE.lock();
    let _ = console.write_fmt(args);
}

/// [`print`] sans attendre : faux, et rien d'écrit, si la console est tenue
/// (peut-être par le cœur muet dont on parle).
pub fn try_print(args: fmt::Arguments) -> bool {
    let Some(mut console) = CONSOLE.try_lock() else {
        return false;
    };
    let _ = console.write_fmt(args);
    true
}

/// Lecture du journal par curseur (`log_read`, 0.31.0) : au plus
/// `out.len()` octets copiés sous le verrou de la console, puis rendu ;
/// l'écrivain n'attend que cette copie bornée, jamais un lecteur. (octets,
/// curseur suivant, octets perdus), `None` pour un curseur au-delà de ce
/// qui a été écrit.
pub fn read_journal(cursor: u64, out: &mut [u8]) -> Option<(u64, u64, u64)> {
    let console = CONSOLE.lock();
    console
        .journal
        .read_from(cursor, out)
        .map(|r| (r.len as u64, r.next, r.lost))
}

/// Affiche une ligne terminée par `\n` : journal, port série, région
/// préservée.
#[macro_export]
macro_rules! println {
    ($($arg:tt)*) => {
        $crate::console::print(format_args!("{}\n", format_args!($($arg)*)))
    };
}

/// Prend la région du journal préservé si le chargeur en a transmis une
/// que `preserved_log_region` accepte : projetée par la fenêtre à tables
/// statiques du journal, elle reçoit tout ce que le journal tient déjà,
/// puis chaque ligne. Ligne `dmesg: preserved in a 64 KiB region kept by
/// the loader` ou `dmesg: not preserved (<raison>)`. Sans allocateur :
/// appelée dès l'entrée du noyau ([`preserve_early`]), pour que les
/// premières lignes d'un démarrage qui tourne mal soient déjà gardées.
fn preserve(regions: &[MemoryRegion]) {
    let attached = match preserved_log_region(regions) {
        Ok(Some(phys)) => attach_mirror(phys),
        Ok(None) => Err(NotPreserved::NoRegion),
        Err(refusal) => Err(NotPreserved::Refused(refusal)),
    };
    match attached {
        Ok(()) => println!("dmesg: preserved in a 64 KiB region kept by the loader"),
        Err(NotPreserved::NoRegion) => {
            println!("dmesg: not preserved (no region from the loader)");
        }
        Err(NotPreserved::Refused(refusal)) => {
            println!("dmesg: not preserved (region refused: {refusal:?})");
        }
        Err(NotPreserved::Window(e)) => {
            println!("dmesg: not preserved (cannot map the region: {e:?})");
        }
        Err(NotPreserved::Already) => {
            println!("dmesg: not preserved (a region is already attached)");
        }
    }
}

/// Pourquoi le journal n'est pas préservé.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotPreserved {
    NoRegion,
    Refused(PreservedLogRefusal),
    Window(WindowError),
    Already,
}

/// Projette les seize pages physiques de la région à `phys` et en fait le
/// miroir du journal : tout ce qui a déjà été dit y est copié. Ne dit
/// rien et ne panique jamais.
pub fn attach_mirror(phys: u64) -> Result<(), NotPreserved> {
    let mut console = CONSOLE.lock();
    attach_mirror_to(&mut console, phys)
}

fn attach_mirror_to(console: &mut Console, phys: u64) -> Result<(), NotPreserved> {
    console.mirror_tried = true;
    if console.mirror.is_some() {
        return Err(NotPreserved::Already);
    }
    let base = window::map_small(phys, dmesg::PRESERVED_LOG_PAGES).map_err(NotPreserved::Window)?;
    // SAFETY: les `PRESERVED_LOG_BYTES` octets à `base` viennent d'être
    // projetés, inscriptibles, sur une région que le chargeur a réservée
    // au journal (`PreservedLog` : ni à l'allocateur, ni dans la
    // projection physique, ni dans la racine des périphériques) : aucune
    // autre référence n'y mène, et la projection n'est jamais retirée. La
    // fenêtre n'est donnée qu'une fois (`mirror` vide, console tenue).
    let region =
        unsafe { core::slice::from_raw_parts_mut(base as *mut u8, dmesg::PRESERVED_LOG_BYTES) };
    console.journal.mirror_all(region);
    console.mirror = Some(region);
    Ok(())
}

/// La copie du journal lisible par `init`, le temps d'une écriture.
fn reader_slice<'a>(addr: u64) -> Option<&'a mut [u8]> {
    if addr == 0 {
        return None;
    }
    // SAFETY: `addr` vient d'`attach_reader` : seize trames contiguës de
    // mémoire vive, dans la projection physique, inscriptibles, que le
    // noyau garde pour toujours. L'appelant tient la console (verrou, ou
    // panique sur un seul cœur) et rend la tranche avant de la lâcher :
    // aucune autre référence du noyau n'existe pendant ce temps. Les
    // processus qui projettent ces pages (lecture seule) ne sont pas du
    // code Rust du noyau ; ils peuvent lire un état intermédiaire, que la
    // somme de contrôle du format leur fait refuser.
    Some(unsafe { core::slice::from_raw_parts_mut(addr as *mut u8, dmesg::PRESERVED_LOG_BYTES) })
}

/// Fait des seize trames contiguës à l'adresse physique `phys` (allouées
/// par l'appelant, jamais rendues) la copie du journal lisible par
/// `init` : elle reçoit ce qui a déjà été dit, puis chaque ligne. Une
/// seule fois ; `false` si une copie existe déjà.
pub fn attach_reader(phys: u64) -> bool {
    let mut console = CONSOLE.lock();
    if console.reader != 0 {
        return false;
    }
    console.reader = basalte_boot_info::PHYS_OFFSET + phys;
    if let Some(reader) = reader_slice(console.reader) {
        console.journal.mirror_all(reader);
    }
    true
}

/// Inscrit dans le journal que le noyau a atteint le repos (drapeau
/// `FLAG_REST` de la région préservée).
pub fn rested() {
    let mut console = CONSOLE.lock();
    let console = &mut *console;
    let reader = reader_slice(console.reader);
    console
        .journal
        .set_to(dmesg::FLAG_REST, [console.mirror.as_deref_mut(), reader]);
}

/// Écrit une panique : dans le journal (drapeau `FLAG_PANIC`), sur le port
/// série, dans la région préservée. Le verrou de la console est **pris de
/// force** : une panique survenue pendant un affichage ne doit pas s'y
/// bloquer, et plus rien d'autre ne s'exécutera (un seul cœur,
/// interruptions masquées par l'appelant, qui ne revient jamais).
pub fn panic_print(args: fmt::Arguments) {
    // SAFETY: appelée par le seul gestionnaire de panique, interruptions
    // masquées, sur l'unique cœur : si le verrou est tenu, c'est par le
    // code que la panique a interrompu et qui ne reprendra jamais.
    let console = unsafe { CONSOLE.force() };
    // La région préservée : jamais cherchée (panique avant la lecture de
    // la carte mémoire), elle l'est maintenant, par le contrat brut.
    if !console.mirror_tried {
        console.mirror_tried = true;
        if let Some(Ok(Some(phys))) = bootraw::regions().map(preserved_log_region) {
            let _ = attach_mirror_to(console, phys);
        }
    }
    // La grille de texte : sans géométrie (écran refusé ou jamais ouvert),
    // elle la reçoit du contrat brut, sans rien projeter encore.
    if console.screen.geometry().is_none()
        && let Some((_, geometry)) = screen::describe_for_panic()
    {
        console.attach_grid(geometry);
    }
    // Le message entre d'abord dans le journal, sa région préservée et le
    // port série. L'écran n'est dessiné pendant l'écriture que s'il
    // l'était déjà (il a donc fait ses preuves) ; sinon il est projeté et
    // peint après, et une faute à ce moment-là ne coûte plus le message.
    let allowed = !SCREEN_GIVEN_UP.load(Ordering::Relaxed);
    let direct = console.drawing && allowed;
    console.drawing = direct;
    // Ligne interrompue : close, pour que la panique commence la sienne.
    if console.line_len != 0 {
        let _ = console.write_str("\n");
    }
    console.screen.set_style(Style::Alert);
    let reader = reader_slice(console.reader);
    console
        .journal
        .set_to(dmesg::FLAG_PANIC, [console.mirror.as_deref_mut(), reader]);
    let _ = console.write_fmt(args);
    console.flush();
    if allowed && !direct {
        console.paint_for_panic();
    }
}

/// Une panique est survenue pendant l'écriture d'une panique : l'écran
/// n'est plus jamais touché (sa projection ou son dessin est peut-être la
/// cause), le journal, sa région préservée et le port série reçoivent la
/// suite.
pub fn give_up_screen() {
    SCREEN_GIVEN_UP.store(true, Ordering::Relaxed);
}

/// Vrai dès [`give_up_screen`].
static SCREEN_GIVEN_UP: AtomicBool = AtomicBool::new(false);

/// Ouvre l'écran du noyau au plus tôt, avant la validation du contrat de
/// démarrage : le tampon décrit par le chargeur est lu brut
/// (`bootraw::framebuffer`, qui ne panique jamais) et validé par
/// [`open_screen`]. Un contrat illisible le dit (`screen: none (boot
/// contract unreadable)`) : la raison reste au journal.
pub fn open_screen_early() {
    match bootraw::framebuffer() {
        Some((addr, width, height, stride, format)) => {
            open_screen(addr, width, height, stride, format);
        }
        None => println!("screen: none (boot contract unreadable)"),
    }
}

/// Cherche la région du journal préservé au plus tôt, par le contrat brut
/// (`bootraw::regions`, mêmes contrôles que le démarrage, sans panique) :
/// voir [`preserve`]. Un contrat illisible le dit.
pub fn preserve_early() {
    match bootraw::regions() {
        Some(regions) => preserve(regions),
        None => println!("dmesg: not preserved (boot contract unreadable)"),
    }
}

/// Ouvre l'écran du noyau sur le tampon décrit par le chargeur (champs
/// bruts, validés ici) : les lignes déjà dites y sont peintes, les
/// suivantes s'y ajoutent jusqu'à [`hand_screen_over`]. Ligne `screen:
/// <l>x<h>, <c> columns by <r> rows, kernel lines until a service maps it
/// (buffer at <adresse>)` ou `screen: none (<raison>), buffer at
/// <adresse>, <l>x<h>, stride <pas>, format <code>` : la raison et ce que
/// le chargeur a décrit restent au journal.
fn open_screen(addr: u64, width: u32, height: u32, stride: u32, format: u32) {
    let opened = screen::open(addr, width, height, stride, format);
    {
        let mut console = CONSOLE.lock();
        if let Ok((geometry, surface)) = opened {
            console.open_screen(geometry, surface);
        }
    }
    match opened {
        Ok((geometry, _)) if screen::QUIET => println!(
            "screen: {}x{}, never drawn by this trial kernel (buffer at {addr:#x})",
            geometry.width(),
            geometry.height()
        ),
        Ok((geometry, _)) => println!(
            "screen: {}x{}, {} columns by {} rows, kernel lines until a service maps it (buffer at {addr:#x})",
            geometry.width(),
            geometry.height(),
            geometry.cols(),
            geometry.rows()
        ),
        Err(why) => println!(
            "screen: none ({why:?}), buffer at {addr:#x}, {width}x{height}, stride {stride}, format {format}"
        ),
    }
}

/// `init` a fini ou est mort : le tampon d'écran n'a plus de propriétaire,
/// le noyau le reprend, le repeint de sa grille (tout ce qui a été dit) et
/// y dessine de nouveau. Sans effet sans écran.
pub fn take_screen_back() {
    let mut console = CONSOLE.lock();
    let console = &mut *console;
    if console.surface.is_some() && !console.drawing {
        console.screen.repaint(&mut console.surface);
        console.drawing = true;
    }
}

/// Vrai tant que le noyau dessine sur l'écran.
pub fn drawing() -> bool {
    CONSOLE.lock().drawing
}

/// Vrai quand un écran est ouvert et qu'un service l'a pris.
#[cfg(feature = "selftest-panic-after-init")]
pub fn screen_handed() -> bool {
    let console = CONSOLE.lock();
    console.surface.is_some() && !console.drawing
}

/// Un service projette le tampon d'écran : le noyau le dit sur l'écran,
/// avec le temps qu'il a passé à y dessiner (`screen: handed to a service
/// after <n> us of drawing`, `tsc_hz` cycles du TSC par seconde), puis n'y
/// dessine plus (un seul propriétaire). Jusque-là il y écrit chaque ligne
/// du journal, celles d'`init` et des services comprises (0.7.13 ; avant,
/// il s'arrêtait à l'entrée d'`init`). Sa grille de texte continue
/// d'avancer, pour l'écran de panique. Sans effet sans écran.
pub fn hand_screen_over(tsc_hz: u64) {
    let cycles = {
        let console = CONSOLE.lock();
        if !console.drawing {
            return;
        }
        console.draw_cycles
    };
    let us = u128::from(cycles) * 1_000_000 / u128::from(tsc_hz.max(1));
    println!("screen: handed to a service after {us} us of drawing");
    CONSOLE.lock().drawing = false;
}
