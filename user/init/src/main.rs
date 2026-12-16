//! `init`, premier processus de Basalte (jalon 1.7) : lit le manifeste
//! compilé (entrée `manifest` de l'image de démarrage), crée l'`Endpoint`
//! de chaque service qui reçoit, puis lance les services dans l'ordre du
//! manifeste avec exactement les capacités déclarées, et attend leur fin.
//!
//! À un seul fil par choix : l'ordre de démarrage et l'attribution des
//! capacités sont l'argument de correction. Aucun lecteur de texte, aucune
//! dépendance tierce ; la logique pure est dans `basalte-manifest`.
//! `init` ne reçoit aucun message : seulement les fins de ses services, un
//! bit chacun d'une seule `Notification`.
//!
//! Chaque service est chargé en espace utilisateur : une `Memory` par
//! segment, par pile, par tampon de messages et pour le bloc de départ,
//! **débitée au compte du service** (`memory_create` vers un autre compte)
//! et qui meurt avec lui ; `init` ne paie que l'`Endpoint`.
#![no_std]
#![no_main]

use basalte_bootimg::Image;
use basalte_elf::pie::Pie;
use basalte_manifest::start::{Geometry, Grant, StartBlock, start_block_address};
use basalte_manifest::{
    Cap, EXIT_DEFINITIVE, MAX_CAPS, MAX_SERVICES, Manifest, Quota, Restart, RestartWindow, Service,
    StartWord,
};
use basalte_sys::{
    ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, BUFFER_ACCEPT, CAUSE_EXITED, CAUSE_FAULT,
    DUPLICATE_SET_TAG, EXIT_FAILURE, Error, INIT_BOOT_IMAGE, INIT_DEVICE_ROOT, INIT_FRAMEBUFFER,
    INIT_INTERRUPT_ROOT, INIT_IOPORTS_ROOT, INIT_LOG_ROOT, INIT_SELF, INIT_SMBIOS_TABLES,
    LOG_LINE_MAX, MAX_MAP_PAGES, PROCESS_DEAD, Rights, THREAD_SPEC_VERSION, ThreadSpec, clock_now,
    cycle_counter, debug_write, endpoint_create, handle_close, handle_duplicate, handle_info,
    hardware_random, interrupt_create_line, ioports_derive, log_create, log_write,
    memory_create_for, memory_map, memory_unmap, notification_create, object_destroy,
    process_create, process_exit, process_fault, process_grant, process_set_budget, process_start,
    process_status, thread_create, wait,
};
use basalte_uspace::{INIT_STACK_PAGES, init_layout};

const PAGE: u64 = 4096;
/// Projection de l'image de démarrage dans l'espace d'`init`.
const IMAGE_VA: u64 = 1 << 40;
/// Fenêtre où `init` écrit une `Memory` d'un service avant de la lui
/// projeter.
const SCRATCH_VA: u64 = 2 << 40;
const ME: u64 = INIT_SELF as u64;
const BOOT_IMAGE: u64 = INIT_BOOT_IMAGE as u64;
const FRAMEBUFFER: u64 = INIT_FRAMEBUFFER as u64;
/// Première et dernière capacités de départ qu'`init` peut fermer (V2).
const FIRST_START_CAP: u64 = INIT_DEVICE_ROOT as u64;
const LAST_START_CAP: u64 = INIT_SMBIOS_TABLES as u64;
const RW: u64 = ACCESS_READ | ACCESS_WRITE;

/// Raison d'un échec, écrite telle quelle.
type Why = &'static [u8];

/// Journal d'`init` (0.7.13), ouvert au premier besoin : 0 tant qu'il ne
/// l'est pas. `init` n'a qu'un fil.
static OWN_LOG: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Préfixe des lignes d'`init` : le journal de service l'écrit lui-même.
const PREFIX: &[u8] = b"init: ";

/// Écrit `parts` puis une fin de ligne sur la console. Un noyau de
/// développement a `debug_write` ; un noyau livré le refuse, et la ligne
/// passe alors par le journal de service d'`init`, tiré de la racine à sa
/// première ligne (le noyau écrit `init: ` devant). Une ligne refusée
/// (débit épuisé, racine déjà fermée) est perdue : `init` ne s'arrête pas
/// pour une ligne.
fn say(parts: &[&[u8]]) {
    use core::sync::atomic::Ordering::Relaxed;
    let mut line = [0u8; 160];
    let mut n = 0;
    for p in parts {
        let k = p.len().min(line.len() - 1 - n);
        line[n..n + k].copy_from_slice(&p[..k]);
        n += k;
    }
    line[n] = b'\n';
    if debug_write(&line[..=n]).is_ok() {
        return;
    }
    if OWN_LOG.load(Relaxed) == 0 {
        match log_create(u64::from(INIT_LOG_ROOT), b"init") {
            Ok(h) => OWN_LOG.store(h, Relaxed),
            Err(_) => return,
        }
    }
    let text = &line[..n];
    let text = text.strip_prefix(PREFIX).unwrap_or(text);
    let text = &text[..text.len().min(LOG_LINE_MAX as usize)];
    let _ = log_write(OWN_LOG.load(Relaxed), text);
}

/// Fin d'`init` sur une erreur : une ligne, puis le code d'échec (le
/// noyau arrête alors le système). Jamais une panique.
fn stop(why: Why) -> ! {
    say(&[b"init: ", why, b" FAILED"]);
    process_exit(EXIT_FAILURE)
}

/// Un mot pour le placement d'un service : `rdrand` s'il est là, sinon le
/// compteur de cycles, dit une fois (`init: weak entropy`).
fn random() -> u64 {
    static WEAK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    if let Some(v) = hardware_random() {
        return v;
    }
    if !WEAK.swap(true, core::sync::atomic::Ordering::Relaxed) {
        say(&[b"init: weak entropy"]);
    }
    cycle_counter().rotate_left(29) ^ 0x9E37_79B9_7F4A_7C15
}

/// Ce que le noyau doit à son premier processus, vérifié avant tout :
/// tampon de messages du fil initial (`rsi`) aligné, inscriptible et neuf
/// (aucune poignée acceptée, M3) ; temps de processeur compté depuis le
/// lancement du fil, jamais depuis la mise sous tension (M5).
fn check_start(messages: u64) {
    if messages == 0 || !messages.is_multiple_of(PAGE) {
        stop(b"message buffer (no address)");
    }
    const PATTERN: u64 = 0xC3C3_0000_4444_0001;
    let last = (messages + PAGE - 8) as *mut u64;
    let accept = (messages + BUFFER_ACCEPT) as *const u64;
    // SAFETY: page projetée en lecture et écriture par le noyau pour ce
    // fil, à `init` seul ; les deux mots sont alignés et dans la page. Une
    // page absente ferait mourir `init` d'une faute, que `xtask` voit.
    let (seen, accepted) = unsafe {
        last.write_volatile(PATTERN);
        let seen = last.read_volatile();
        last.write_volatile(0);
        (seen, accept.read_volatile())
    };
    if seen != PATTERN {
        stop(b"message buffer");
    }
    if accepted != 0 {
        stop(b"message buffer (accepts handles when new)");
    }
    let me = process_status(ME).unwrap_or_else(|_| stop(b"cpu time (status)"));
    if me.cpu_ns > clock_now(0).unwrap_or(0) {
        stop(b"cpu time (counted from before the kernel)");
    }
}

/// Géométrie du tampon d'écran (E4), lue dans `rdx` et `r8` : gardée si
/// elle tient dans la `Memory` de l'indice 4 ; incohérente, `init` ferme
/// le tampon et le dit (aucun service ne le recevra) ; une géométrie sans
/// tampon est une erreur du noyau.
fn framebuffer(size: u64, layout: u64) -> Option<Geometry> {
    let geometry = Geometry::from_registers(size, layout);
    match handle_info(FRAMEBUFFER, 0) {
        Ok(info) if geometry.valid(info.bytes) => Some(geometry),
        Ok(_) => {
            if handle_close(FRAMEBUFFER).is_err() {
                stop(b"framebuffer close");
            }
            say(&[b"init: bad framebuffer geometry, framebuffer closed"]);
            None
        }
        Err(_) if size != 0 || layout != 0 => stop(b"framebuffer geometry without buffer"),
        Err(_) => None,
    }
}

/// Projette en lecture, chez `init`, `pages` pages de `mem` à `va`, par
/// morceaux (une mémoire qui n'est pas anonyme ne se projette que par
/// [`MAX_MAP_PAGES`] pages).
fn map_read(mem: u64, va: u64, pages: u64) -> bool {
    let mut done = 0;
    while done < pages {
        let n = (pages - done).min(MAX_MAP_PAGES);
        if memory_map(ME, mem, va + done * PAGE, done, n, ACCESS_READ).is_err() {
            return false;
        }
        done += n;
    }
    true
}

/// Projection de l'image de démarrage. La fermer interdit aussi de
/// consulter les octets déjà projetés, même si d'autres processus
/// gardent une poignée de l'image.
struct BootMapping {
    pages: u64,
}

impl BootMapping {
    fn open() -> Self {
        let pages = handle_info(BOOT_IMAGE, 0)
            .map(|i| i.bytes / PAGE)
            .unwrap_or_else(|_| stop(b"boot image"));
        if !map_read(BOOT_IMAGE, IMAGE_VA, pages) {
            stop(b"boot image map");
        }
        Self { pages }
    }

    fn image(&self) -> Image<'_> {
        // SAFETY: ces pages de mémoire ReadOnlyRam sont projetées par
        // open. L'emprunt interdit close tant que l'image sert.
        let bytes = unsafe {
            core::slice::from_raw_parts(IMAGE_VA as *const u8, (self.pages * PAGE) as usize)
        };
        Image::parse(bytes).unwrap_or_else(|_| stop(b"boot image parse"))
    }

    fn close(self) {
        if !unmap_all(IMAGE_VA, self.pages) {
            stop(b"boot image unmap");
        }
    }
}

/// Ce qu'`init` tient d'un service.
#[derive(Clone, Copy)]
struct Slot {
    /// Poignée du processus (0 : aucun, pas lancé ou fini).
    process: u64,
    /// Son `Endpoint`, avec tous les droits (0 : il ne reçoit pas).
    endpoint: u64,
    /// Adresse de chargement de son binaire (tirée à chaque lancement).
    base: u64,
    /// Étendue en mémoire de l'exécutable.
    span: u64,
    /// Relances déjà faites.
    restarts: u64,
    /// Relances récentes, pour la politique `restart = n/durée`.
    window: RestartWindow,
}

/// État d'`init`.
struct Init {
    manifest: Manifest,
    boot: Option<BootMapping>,
    slots: [Slot; MAX_SERVICES],
    /// Notification de fin : le bit `i` à la mort du service `i`.
    ends: u64,
    /// Pages de chaque quota `rest:`.
    rest: [u64; MAX_SERVICES],
    /// 16 bits bas du mot de départ d'`init`, recopiés aux services.
    word: u16,
    /// Géométrie du tampon d'écran, pour qui déclare `framebuffer`.
    framebuffer: Option<Geometry>,
    /// Services qui ne seront plus jamais lancés (abandon, sortie
    /// définitive, fin sans relance, lancement impossible).
    gone: u64,
    /// Capacités de départ encore ouvertes (un bit par indice, 2 à 8).
    start_caps: u16,
}

/// Point d'entrée : `rdi` = mot de départ (bits 0 à 7 : argument des
/// fonctionnalités de test, 8 à 10 : protections actives), `rsi` = tampon
/// de messages du fil initial, `rdx` et `r8` = géométrie du tampon d'écran
/// (E4) ; `rcx` ne porte rien.
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64, messages: u64, fb_size: u64, _rcx: u64, fb_layout: u64) -> ! {
    say(&[b"init: started"]);
    check_start(messages);
    let framebuffer = framebuffer(fb_size, fb_layout);
    let boot = BootMapping::open();
    let image = boot.image();
    let manifest = image
        .find("manifest")
        .and_then(|e| Manifest::read(image.bytes(&e)).ok())
        .unwrap_or_else(|| stop(b"manifest"));
    let ends = notification_create().unwrap_or_else(|_| stop(b"notification"));
    let account = process_status(ME)
        .map(|s| s.limit.saturating_sub(s.used))
        .unwrap_or_else(|_| stop(b"account"));
    let mut init = Init {
        rest: manifest.rest_pages(account),
        manifest,
        boot: Some(boot),
        slots: [Slot {
            process: 0,
            endpoint: 0,
            base: 0,
            span: 0,
            restarts: 0,
            window: RestartWindow::EMPTY,
        }; MAX_SERVICES],
        ends,
        word: word as u16,
        framebuffer,
        gone: 0,
        start_caps: open_start_caps(),
    };
    let count = init.manifest.services().len();
    for i in 0..count {
        if init.manifest.services()[i].receives() {
            init.slots[i].endpoint = endpoint_create().unwrap_or_else(|_| stop(b"endpoint"));
        }
    }
    // Tous les services sont construits, capacités données, avant que le
    // premier ne tourne : `init` ferme alors ce qu'il ne garde pas (V2),
    // et le dit, puis les démarre dans l'ordre.
    for i in 0..count {
        init.prepare(i);
    }
    init.trim_start_caps(true);
    for i in 0..count {
        init.start(i);
    }
    init.supervise()
}

impl Init {
    /// Lance le service `i`. Un échec n'arrête pas `init` : la ligne dit
    /// pourquoi, et le service est tenu pour fini (un service `check` qui
    /// ne démarre pas est un échec de la vérification).
    fn launch(&mut self, i: usize) {
        self.prepare(i);
        self.start(i);
    }

    /// Construit le processus du service `i`, sans le démarrer.
    fn prepare(&mut self, i: usize) {
        let s = self.manifest.services()[i];
        match self.spawn(i, &s) {
            Ok((process, base, span)) => {
                let slot = &mut self.slots[i];
                (slot.process, slot.base, slot.span) = (process, base, span);
            }
            Err(why) => self.not_started(i, &s, why),
        }
    }

    /// Démarre le processus construit du service `i`, s'il y en a un.
    fn start(&mut self, i: usize) {
        let process = self.slots[i].process;
        // Même si la préparation a échoué, attendre que tous les
        // clients aient reçu leurs poignées avant de fermer le serveur.
        if process == 0 {
            self.abandon(i);
        } else if process_start(process).is_err() {
            let _ = handle_close(process);
            self.slots[i].process = 0;
            let s = self.manifest.services()[i];
            self.not_started(i, &s, b"start");
            self.abandon(i);
        }
    }

    /// Le service `i` n'a pas pu être lancé : dit, et tenu pour fini.
    fn not_started(&mut self, i: usize, s: &Service, why: Why) {
        say(&[b"init: ", s.name().as_bytes(), b" not started (", why, b")"]);
        if s.check {
            self.check_failed(s);
        }
        self.gone |= 1 << i;
    }

    /// V2 : ferme chaque capacité de départ qu'aucun service encore
    /// relançable ne déclare (et l'image de démarrage quand il n'en reste
    /// aucun) ; `init` ne garde que de quoi relancer. Une capacité fermée
    /// est vérifiée morte. Ligne `init: kept <n> start capabilities,
    /// closed <m>` au démarrage (`announce`), puis chaque fois qu'une
    /// fermeture a lieu.
    fn trim_start_caps(&mut self, announce: bool) {
        let alive = self.manifest.restartable() & !self.gone;
        let keep = self.manifest.start_caps_needed(alive);
        let mut closed = 0u64;
        for index in FIRST_START_CAP..=LAST_START_CAP {
            let bit = 1u16 << index;
            if self.start_caps & bit == 0 || keep & bit != 0 {
                continue;
            }
            if index == BOOT_IMAGE {
                self.boot
                    .take()
                    .unwrap_or_else(|| stop(b"boot image"))
                    .close();
            }
            if handle_close(index).is_err()
                || !matches!(handle_info(index, 0), Err(Error::InvalidHandle))
            {
                stop(b"start capability");
            }
            self.start_caps &= !bit;
            closed += 1;
        }
        if announce || closed != 0 {
            let (mut kept_digits, mut closed_digits) = ([0u8; 20], [0u8; 20]);
            say(&[
                b"init: kept ",
                decimal(u64::from(self.start_caps.count_ones()), &mut kept_digits),
                b" start capabilities, closed ",
                decimal(closed, &mut closed_digits),
            ]);
        }
    }

    /// Relance le service `i`, mort d'une faute, tué, ou sorti avec un
    /// code non nul, si sa politique le permet encore ; sinon l'abandonne.
    /// Relance sans recâblage : même `Endpoint`, nouveau processus, les
    /// poignées `SEND` des clients ne changent pas.
    fn restart(&mut self, i: usize, s: &Service, exited: bool, code: u64, rip: u64) {
        let name = s.name().as_bytes();
        // Horloge illisible : pas de relance (jamais de boucle sans borne).
        let allowed = clock_now(0).is_ok_and(|now| self.slots[i].window.allow(s.restart, now));
        if !allowed {
            say(&[b"init: ", name, b" failed, giving up"]);
            self.abandon(i);
            return;
        }
        if exited {
            let mut digits = [0u8; 20];
            let code = decimal(code, &mut digits);
            say(&[b"init: ", name, b" exited (", code, b"), restarting"]);
        } else if let Some(offset) = rip.checked_sub(self.slots[i].base)
            && offset < self.slots[i].span
        {
            // Par rapport à l'adresse de chargement, tirée à chaque
            // lancement : la même faute donne la même ligne, et l'adresse
            // tirée n'entre pas dans le journal.
            let mut digits = [0u8; 16];
            let at = hex(offset, &mut digits);
            say(&[b"init: ", name, b" crashed at 0x", at, b", restarting"]);
        } else {
            say(&[b"init: ", name, b" crashed, restarting"]);
        }
        self.slots[i].restarts = self.slots[i].restarts.saturating_add(1);
        self.launch(i);
    }

    /// Le service `i` ne reviendra pas : `init` ferme sa poignée de son
    /// `Endpoint`. Plus aucun détenteur de `RECEIVE` : les appelants en
    /// file et à venir reçoivent `PeerClosed` au lieu d'attendre toujours.
    fn abandon(&mut self, i: usize) {
        // D'abord ce qu'`init` ne garde plus (V2), puis l'`Endpoint` : ses
        // appelants ne repartent qu'après.
        self.gone |= 1 << i;
        self.trim_start_caps(false);
        let endpoint = core::mem::take(&mut self.slots[i].endpoint);
        if endpoint != 0 && handle_close(endpoint).is_err() {
            stop(b"endpoint close");
        }
    }

    fn check_failed(&self, s: &Service) -> ! {
        say(&[b"init: check ", s.name().as_bytes(), b" failed"]);
        process_exit(EXIT_FAILURE)
    }

    /// Processus neuf du service `i`, construit, pas encore démarré ; un échec
    /// ferme sa poignée, ce qui le détruit avec tout ce qui lui a été
    /// débité.
    fn spawn(&self, i: usize, s: &Service) -> Result<(u64, u64, u64), Why> {
        let image = self.boot.as_ref().ok_or(b"boot image".as_slice())?.image();
        let entry = image.find(s.source()).ok_or(b"source".as_slice())?;
        let pie = Pie::parse(image.bytes(&entry)).map_err(|_| b"elf".as_slice())?;
        let quota = match s.quota {
            Quota::Pages(p) => p,
            Quota::Rest(_) => self.rest[i],
        };
        // Aucun descendant du service ne doit survivre à sa relance
        // avec l'ancienne ligne d'interruption ou ses autres ressources.
        let child = process_create(
            quota,
            s.band as u64 | basalte_sys::PROCESS_SUPERVISOR,
            self.ends,
            1 << i,
        )
        .map_err(|_| b"process".as_slice())?;
        let built = self.build(i, s, &pie, child);
        if built.is_err() {
            let _ = handle_close(child);
        }
        built.map(|base| (child, base, pie.span()))
    }

    /// Espace, capacités et fil initial de `child`, processus `Created`
    /// du service `i`.
    ///
    /// Rend l'adresse de chargement du binaire : la ligne d'une faute
    /// donne l'instruction fautive par rapport à elle.
    fn build(&self, i: usize, s: &Service, pie: &Pie<'_>, child: u64) -> Result<u64, Why> {
        if let Some((time, period)) = s.budget {
            process_set_budget(child, time, period).map_err(|_| b"budget".as_slice())?;
        }
        // Bloc des variables locales du fil initial (0.11.0) : une page de
        // garde après l'image, puis ses pages.
        let tls_pages = pie.tls().map_or(0, |t| t.block_size().div_ceil(PAGE));
        let tls_room = if tls_pages > 0 {
            (1 + tls_pages) * PAGE
        } else {
            0
        };
        let layout =
            init_layout(random(), random(), pie.span() + tls_room).ok_or(b"span".as_slice())?;
        for seg in pie.segments() {
            load_segment(child, pie, &seg, layout.base)?;
        }
        let fs_base = if tls_pages > 0 {
            load_tls(child, pie, tls_pages, layout.base)?
        } else {
            0
        };
        if let Some((start, end)) = pie.relro() {
            // Règle de glibc (`_dl_protect_relro`), comme le noyau pour
            // `init` : début et fin arrondis à la page inférieure.
            let (from, to) = (start & !(PAGE - 1), end & !(PAGE - 1));
            if to > from && !protect_read(child, layout.base + from, (to - from) / PAGE) {
                return Err(b"relro");
            }
        }
        let bottom = layout.stack_top - INIT_STACK_PAGES * PAGE;
        let stack = give(child, INIT_STACK_PAGES, bottom)?;
        let _ = handle_close(stack);
        // Bloc de départ : écrit par `init`, lu seulement par le service.
        // Il liste les capacités telles qu'elles viennent d'être données :
        // le service y lit ses poignées au lieu de supposer leur ordre.
        let (grants, count) = self.grant_all(i, s, child)?;
        let framebuffer = s
            .caps()
            .contains(&Cap::Framebuffer)
            .then_some(self.framebuffer)
            .flatten();
        let block = StartBlock::with_grants(framebuffer, grants.into_iter().take(count))
            .ok_or(b"start block grants".as_slice())?;
        give_read_only(child, start_block_address(layout.messages()), |page| {
            block.write(page).map(|_| ())
        })?;
        let messages = give(child, 1, layout.messages())?;
        let word = StartWord {
            restarts: self.slots[i].restarts,
            init_word: self.word,
            messages: layout.messages(),
        };
        let made = word
            .encode()
            .ok_or(b"start word".as_slice())
            .and_then(|arg| {
                let spec = ThreadSpec {
                    version: THREAD_SPEC_VERSION,
                    entry: layout.base + pie.entry(),
                    stack: layout.stack_top,
                    arg,
                    handles: messages,
                    fs_base,
                    ..ThreadSpec::default()
                };
                thread_create(child, &spec).map_err(|_| b"thread".as_slice())
            });
        let _ = handle_close(messages);
        made.map(|thread| {
            let _ = handle_close(thread);
            layout.base
        })
    }

    /// Donne à `child` les capacités du service `i`, chacune à l'indice
    /// que dit le manifeste. Une capacité de départ qu'`init` n'a pas
    /// (arène DMA sur une carte réduite, tampon d'écran fermé) laisse son
    /// indice mort : `init` y donne une `Notification` jetable, détruite
    /// après le dernier don, pour que les suivantes gardent leur indice.
    ///
    /// Rend ce qui a été donné, pour le bloc de départ : chaque capacité et
    /// sa poignée chez le service, sans poignée pour un indice mort.
    fn grant_all(
        &self,
        i: usize,
        s: &Service,
        child: u64,
    ) -> Result<([Grant; MAX_CAPS], usize), Why> {
        let mut dead = [0u64; MAX_CAPS];
        let mut grants = [Grant::absent(Cap::Receive); MAX_CAPS];
        let mut count = 0;
        let mut result = Ok(());
        for (n, (cap, index)) in s.indices().enumerate() {
            let got = match self.grant(i, child, cap) {
                Ok(Some(at)) => Ok(at),
                Ok(None) => notification_create()
                    .map_err(|_| b"placeholder".as_slice())
                    .and_then(|h| {
                        dead[n] = h;
                        process_grant(child, h, 0).map_err(|_| b"placeholder grant".as_slice())
                    }),
                Err(why) => Err(why),
            };
            result = match got {
                Ok(at) if at == u64::from(index) => {
                    grants[n] = if dead[n] == 0 {
                        Grant::at(cap, index)
                    } else {
                        Grant::absent(cap)
                    };
                    count = n + 1;
                    continue;
                }
                Ok(_) => Err(b"capability index".as_slice()),
                Err(why) => Err(why),
            };
            break;
        }
        for h in dead.into_iter().filter(|h| *h != 0) {
            if object_destroy(h).is_err() {
                result = result.and(Err(b"placeholder destroy".as_slice()));
            }
        }
        result.map(|()| (grants, count))
    }

    /// Donne à `child` la capacité `cap` du service `i` ; rend son indice
    /// chez lui, `None` pour une capacité de départ qu'`init` n'a pas.
    fn grant(&self, i: usize, child: u64, cap: Cap) -> Result<Option<u64>, Why> {
        let bits = |r: Rights| u64::from(r.bits());
        // `SEND` étiqueté vers l'`Endpoint` `ep` : une poignée étiquetée
        // d'`init`, donnée sans `DUPLICATE`, puis fermée.
        let tagged = |ep: u64, tag: u64| -> Result<Option<u64>, Why> {
            if ep == 0 {
                return Err(b"server without endpoint");
            }
            let rights = bits(Rights::SEND | Rights::DUPLICATE);
            let dup = handle_duplicate(ep, rights, tag, DUPLICATE_SET_TAG)
                .map_err(|_| b"duplicate".as_slice())?;
            let got = process_grant(child, dup, bits(Rights::SEND));
            let _ = handle_close(dup);
            got.map(Some).map_err(|_| b"grant".as_slice())
        };
        // Un pilote ne reçoit aucune des deux racines pour les demandes
        // bornées. Même si le don échoue, `init` ferme sa propre poignée.
        let give = |h: u64, rights| -> Result<Option<u64>, Why> {
            let got = process_grant(child, h, bits(rights));
            handle_close(h).map_err(|_| b"derived handle".as_slice())?;
            got.map(Some).map_err(|_| b"grant".as_slice())
        };
        match cap {
            Cap::Ports(first, count) => {
                let h = ioports_derive(
                    u64::from(INIT_IOPORTS_ROOT),
                    u64::from(first),
                    u64::from(count),
                )
                .map_err(|_| b"I/O ports".as_slice())?;
                give(h, Rights::READ | Rights::WRITE)
            }
            Cap::Irq(irq) => {
                let h = interrupt_create_line(u64::from(INIT_INTERRUPT_ROOT), u64::from(irq))
                    .map_err(|_| b"IRQ line".as_slice())?;
                give(h, Rights::RECEIVE)
            }
            Cap::Log => {
                // Le nom du journal est celui du service : le noyau
                // l'écrit devant chaque ligne.
                let name = self.manifest.services()[i].name();
                let h = log_create(u64::from(INIT_LOG_ROOT), name.as_bytes())
                    .map_err(|_| b"log".as_slice())?;
                give(h, Rights::WRITE)
            }
            Cap::Receive => process_grant(child, self.slots[i].endpoint, bits(Rights::RECEIVE))
                .map(Some)
                .map_err(|_| b"grant".as_slice()),
            Cap::Endpoint(t) => tagged(self.slots[usize::from(t)].endpoint, i as u64),
            Cap::Registry(t, classes) => {
                tagged(self.slots[usize::from(t)].endpoint, u64::from(classes))
            }
            start => {
                let h = u64::from(start.start_index().ok_or(b"capability".as_slice())?);
                let Ok(held) = handle_info(h, 0) else {
                    return Ok(None);
                };
                // Les droits tenus (mot de `handle_info`, bits 8 à 23),
                // moins `DUPLICATE` pour l'image, les tables et l'arrêt de
                // la machine : le service s'en sert, il ne les redonne
                // pas. Les capacités matérielles gardent les leurs
                // (`devmgr` en dérive).
                let mut rights = Rights::from_bits(held.word >> 8 & 0xFFFF).unwrap_or(Rights::NONE);
                if matches!(
                    start,
                    Cap::BootImage | Cap::Acpi | Cap::KernelLog | Cap::Power | Cap::Smbios
                ) {
                    rights = rights.without(Rights::DUPLICATE);
                }
                process_grant(child, h, bits(rights))
                    .map(Some)
                    .map_err(|_| b"grant".as_slice())
            }
        }
    }

    /// Attend les fins des services. Quand tous les services `check` ont
    /// fini avec 0 : `init: all checks passed`, fin avec 0 (le noyau
    /// arrête alors la machine) ; si l'un finit autrement : `init: check
    /// <service> failed`, code d'échec. Un manifeste sans service `check`
    /// ne finit jamais.
    fn supervise(&mut self) -> ! {
        let checks = self.manifest.checks();
        let mut passed = 0u64;
        loop {
            if checks != 0 && passed == checks {
                say(&[b"init: all checks passed"]);
                process_exit(0);
            }
            let bits = wait(self.ends, u64::MAX).unwrap_or_else(|_| stop(b"wait"));
            for i in 0..self.manifest.services().len() {
                let process = self.slots[i].process;
                if bits & 1 << i == 0 || process == 0 {
                    continue;
                }
                let Ok(status) = process_status(process) else {
                    stop(b"status");
                };
                if status.state & 0xFF != PROCESS_DEAD {
                    continue;
                }
                // Mort d'une faute : l'instruction fautive (K4), lue avant
                // de fermer la poignée ; 0 si elle n'est pas connue.
                let rip = if status.state >> 8 & 0xFF == CAUSE_FAULT {
                    process_fault(process).map_or(0, |fault| fault.rip)
                } else {
                    0
                };
                let _ = handle_close(process);
                self.slots[i].process = 0;
                let s = self.manifest.services()[i];
                let exited = status.state >> 8 & 0xFF == CAUSE_EXITED;
                let clean = exited && status.code == 0;
                if s.check {
                    if clean {
                        self.abandon(i);
                        passed |= 1 << i;
                    } else {
                        self.check_failed(&s);
                    }
                } else if clean || s.restart == Restart::Never {
                    // Fini pour de bon, sans relance prévue.
                    say(&[b"init: ", s.name().as_bytes(), b" ended"]);
                    self.abandon(i);
                } else if exited && status.code == EXIT_DEFINITIVE {
                    // Sortie définitive (E7) : le service demande à ne pas
                    // être relancé, quelle que soit sa politique.
                    say(&[
                        b"init: ",
                        s.name().as_bytes(),
                        b" exited (3), not restarted",
                    ]);
                    self.abandon(i);
                } else {
                    self.restart(i, &s, exited, status.code, rip);
                }
            }
        }
    }
}

/// Capacités de départ présentes à l'entrée d'`init` (un bit par indice).
fn open_start_caps() -> u16 {
    let mut open = 0u16;
    for index in FIRST_START_CAP..=LAST_START_CAP {
        if handle_info(index, 0).is_ok() {
            open |= 1 << index;
        }
    }
    open
}

/// `n` en hexadécimal, sans zéros de tête, dans `digits` ; rend la
/// tranche écrite.
fn hex(mut n: u64, digits: &mut [u8; 16]) -> &[u8] {
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b"0123456789abcdef"[(n & 0xF) as usize];
        n >>= 4;
        if n == 0 {
            break;
        }
    }
    &digits[at..]
}

/// `n` en décimal, dans `digits` ; rend la tranche écrite.
fn decimal(mut n: u64, digits: &mut [u8; 20]) -> &[u8] {
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return &digits[at..];
        }
    }
}

/// `Memory` neuve (à zéro) de `pages` pages au compte de `child`,
/// projetée chez lui à `va` en lecture et écriture. Rend la poignée
/// d'`init`, à fermer.
fn give(child: u64, pages: u64, va: u64) -> Result<u64, Why> {
    let mem = memory_create_for(pages, child).map_err(|_| b"memory".as_slice())?;
    if memory_map(child, mem, va, 0, pages, RW).is_err() {
        let _ = handle_close(mem);
        return Err(b"map");
    }
    Ok(mem)
}

/// Page au compte de `child`, écrite par `fill`, puis projetée chez lui à
/// `va` par une poignée **sans `WRITE`** : le service la lit et ne peut
/// pas la rendre inscriptible (`memory_protect` borne l'accès aux droits
/// de la poignée projetée). `init` n'en garde rien.
fn give_read_only(
    child: u64,
    va: u64,
    fill: impl FnOnce(&mut [u8]) -> Option<()>,
) -> Result<(), Why> {
    let mem = written(child, 1, fill)?;
    let rights = u64::from((Rights::READ | Rights::MAP).bits());
    let reader = handle_duplicate(mem, rights, 0, 0);
    let _ = handle_close(mem);
    let reader = reader.map_err(|_| b"start block".as_slice())?;
    let mapped = memory_map(child, reader, va, 0, 1, ACCESS_READ);
    let _ = handle_close(reader);
    mapped.map_err(|_| b"start block map".as_slice())
}

/// `Memory` neuve de `pages` pages au compte de `child`, écrite par
/// `fill` à travers une projection d'`init` à [`SCRATCH_VA`], retirée
/// aussitôt. `None` de `fill` : rien n'est gardé.
fn written(child: u64, pages: u64, fill: impl FnOnce(&mut [u8]) -> Option<()>) -> Result<u64, Why> {
    let mem = memory_create_for(pages, child).map_err(|_| b"memory".as_slice())?;
    if memory_map(ME, mem, SCRATCH_VA, 0, pages, RW).is_ok() {
        let filled = {
            // SAFETY: `pages` pages neuves (à zéro) projetées en lecture et
            // écriture à `SCRATCH_VA` à l'instant, à `init` seul (un seul
            // fil, et l'enfant ne les a pas encore), retirées juste après.
            let bytes = unsafe {
                core::slice::from_raw_parts_mut(SCRATCH_VA as *mut u8, (pages * PAGE) as usize)
            };
            fill(bytes)
        };
        // Même en cas d'erreur, la fenêtre doit être libre pour le
        // service suivant. Sinon il ne serait plus possible de relancer.
        if !unmap_all(SCRATCH_VA, pages) {
            stop(b"scratch unmap");
        }
        if filled.is_some() {
            return Ok(mem);
        }
    }
    let _ = handle_close(mem);
    Err(b"memory fill")
}

/// Copie le segment `seg` dans une `Memory` neuve au compte de `child`,
/// relocations appliquées, puis la projette chez lui à `base` + son
/// adresse avec ses droits ; une projection exécutable la scelle.
fn load_segment(
    child: u64,
    pie: &Pie<'_>,
    seg: &basalte_elf::Segment<'_>,
    base: u64,
) -> Result<(), Why> {
    let pages = seg.mem_size.div_ceil(PAGE);
    let (start, end) = (seg.virt_addr, seg.virt_addr + seg.mem_size);
    let mem = written(child, pages, |bytes| {
        bytes.get_mut(..seg.data.len())?.copy_from_slice(seg.data);
        for r in pie
            .relocations()
            .filter(|r| (start..end).contains(&r.offset))
        {
            let at = (r.offset - start) as usize;
            let value = base.wrapping_add(r.addend).to_le_bytes();
            bytes
                .get_mut(at..at.checked_add(8)?)?
                .copy_from_slice(&value);
        }
        Some(())
    })
    .map_err(|_| b"segment".as_slice())?;
    let mut access = ACCESS_READ;
    if seg.flags.write {
        access |= ACCESS_WRITE;
    }
    if seg.flags.execute {
        access |= ACCESS_EXECUTE;
    }
    let mapped = map_resumed(child, mem, base + seg.virt_addr, pages, access);
    let _ = handle_close(mem);
    if mapped { Ok(()) } else { Err(b"segment map") }
}

/// Bloc des variables locales du fil initial de `child` (`pages` pages,
/// voir [`Pie::write_tls_block`]) dans une `Memory` neuve à son compte,
/// projetée en lecture et écriture une page après son image chargée à
/// `base` ; rend la valeur de `FS`.
fn load_tls(child: u64, pie: &Pie<'_>, pages: u64, base: u64) -> Result<u64, Why> {
    let va = base + pie.span() + PAGE;
    let mut fs = 0;
    let mem = written(child, pages, |bytes| {
        fs = pie.write_tls_block(bytes, va, base)?;
        Some(())
    })
    .map_err(|_| b"tls".as_slice())?;
    let mapped = memory_map(child, mem, va, 0, pages, RW);
    let _ = handle_close(mem);
    mapped.map(|()| fs).map_err(|_| b"tls map".as_slice())
}

/// Retire `pages` pages à `va` de chez `init`, par morceaux.
fn unmap_all(va: u64, pages: u64) -> bool {
    let mut done = 0;
    while done < pages {
        match memory_unmap(ME, va + done * PAGE, pages - done) {
            Ok(n) if n > 0 => done += n,
            _ => return false,
        }
    }
    true
}

/// Remet en lecture seule `pages` pages de `child` à `va`, par morceaux.
fn protect_read(child: u64, va: u64, pages: u64) -> bool {
    let mut done = 0;
    while done < pages {
        match basalte_sys::memory_protect(child, va + done * PAGE, pages - done, ACCESS_READ) {
            Ok(n) if n > 0 => done += n,
            _ => return false,
        }
    }
    true
}

/// Projection reprise tant que le sceau d'une projection exécutable
/// n'est pas fini (`WouldBlock`, travail borné du noyau).
fn map_resumed(child: u64, mem: u64, va: u64, pages: u64, access: u64) -> bool {
    loop {
        match memory_map(child, mem, va, 0, pages, access) {
            Ok(()) => return true,
            Err(Error::WouldBlock) => {}
            Err(_) => return false,
        }
    }
}
