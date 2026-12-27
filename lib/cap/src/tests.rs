extern crate std;

use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use basalte_abi::{
    CAUSE_EXITED, CAUSE_FAULT, CAUSE_KILLED, EXIT_KILLED, INFO_TAG_HIDDEN, MAX_GENERATION,
    PROCESS_CREATED, PROCESS_DEAD,
};
use basalte_memobj::{Cache, Kind, PTE_ADDRESS};
use basalte_slab::sim::SimMachine;

use super::*;
use futex::{FUTEX_AGAIN, FUTEX_STEP, FutexWake};

const SEND: u64 = Rights::SEND.bits() as u64;
const RECEIVE: u64 = Rights::RECEIVE.bits() as u64;
const DUP: u64 = Rights::DUPLICATE.bits() as u64;
const TRANSFER: u64 = Rights::TRANSFER.bits() as u64;
const REVOKE: u64 = Rights::REVOKE.bits() as u64;

/// Machine simulée qui note les invalidations de la TLB demandées, et dans
/// quel ordre les espaces sont retirés et les trames rendues.
struct TestMachine {
    sim: SimMachine,
    flushed: Vec<(u64, u64)>,
    events: Vec<Event>,
    /// Entrée 511 de la vue utilisateur si les tables sont isolées.
    view: Option<u64>,
    /// Trames dont l'alias du noyau est en lecture seule (scellées) : toute
    /// écriture, mise à zéro ou libération de l'une d'elles panique.
    sealed: BTreeSet<u64>,
    /// Nombre de trames que `seal_frame` accepte encore (`None` : toutes).
    seal_budget: Option<usize>,
    /// Pages lues, si on les compte.
    reads: core::cell::RefCell<Option<BTreeSet<u64>>>,
    /// Mots lus et écrits depuis la création : coût d'un travail, compté
    /// sans chronomètre (0.36.0).
    accesses: core::cell::Cell<u64>,
    /// Appels de `clamp` (indice, longueur), dans l'ordre.
    clamps: core::cell::RefCell<Vec<(usize, usize)>>,
    /// Mot écrit dans la moitié haute de la vue utilisateur de chaque
    /// paire servie (paire salie : `None` pour une paire propre).
    dirty_pair: Option<u64>,
    /// Cœurs en service, au repos, cœur de l'appel, réveils demandés
    /// (0.16.0).
    online: u64,
    idle: u64,
    here: usize,
    kicks: Vec<(usize, u8)>,
    /// Fonctions dont `dma_confined` dit le DMA traduit (0.43.0).
    confined: std::vec::Vec<u64>,
    /// Refus que rend la prochaine `dma_attach` (0.18.0).
    attach_error: Option<Error>,
    /// Interruptions remappées par l'IOMMU (0.21.0).
    remapped: bool,
    /// Identifiant APIC que `route_vector` refuse (0.26.0).
    unroutable: Option<u32>,
    /// Trames ouvertes page par page à une fonction (fonction, trame) et
    /// lots d'attache ou de retrait (0.22.0).
    open: BTreeSet<(u64, u64)>,
    invalidations: usize,
    /// Domaines de l'IOMMU par page de configuration (0.33.0, audit B3) :
    /// compte, pages ouvertes, plages de 2 Mio couvertes. Modèle des
    /// tables : une racine, plus une table par plage de 2 Mio.
    domains: BTreeMap<u64, TestDomain>,
}

#[derive(Debug, Default)]
struct TestDomain {
    owner: u64,
    pages: u64,
    chunks: BTreeSet<u64>,
}

impl TestDomain {
    fn tables(&self) -> u64 {
        1 + self.chunks.len() as u64
    }
}

impl TestMachine {
    /// Tables tenues par le domaine de `device` (0 : aucun domaine).
    fn domain_tables(&self, device: u64) -> u64 {
        self.domains.get(&device).map_or(0, TestDomain::tables)
    }

    /// Ouvre `pages` pages à `frames` au domaine de `device` pour `owner`,
    /// `budget` tables au plus : (résultat, tables prises).
    fn open_pages(
        &mut self,
        device: u64,
        frames: &[(u64, u64)],
        owner: u64,
        budget: u64,
    ) -> (Result<u64, Error>, u64) {
        let fresh = !self.domains.contains_key(&device);
        let d = self.domains.entry(device).or_insert_with(|| TestDomain {
            owner,
            ..TestDomain::default()
        });
        if d.owner != owner {
            return (Err(Error::Busy), 0);
        }
        let new: BTreeSet<u64> = frames
            .iter()
            .flat_map(|&(base, pages)| (base >> 21)..=((base + pages * PAGE - 1) >> 21))
            .filter(|c| !d.chunks.contains(c))
            .collect();
        let needed = u64::from(fresh) + new.len() as u64;
        if needed > budget {
            if fresh {
                self.domains.remove(&device);
            }
            return (Err(Error::OutOfMemory), 0);
        }
        d.chunks.extend(new);
        d.pages += frames.iter().map(|&(_, p)| p).sum::<u64>();
        (Ok((device >> 12) + 1), needed)
    }

    /// Retire `pages` pages du domaine de la fonction `id` : ses tables
    /// rendues s'il n'en reste aucune.
    fn close_pages(&mut self, id: u64, pages: u64) -> u64 {
        let device = (id - 1) << 12;
        let d = self
            .domains
            .get_mut(&device)
            .expect("detach without domain");
        d.pages -= pages;
        if d.pages == 0 {
            self.domains.remove(&device).map_or(0, |d| d.tables())
        } else {
            0
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Retire(u64),
    Free(u64),
    /// Zone XSAVE d'un fil fini, oubliée avant d'être rendue.
    ThreadState(u64),
    /// Fin d'un pas de sceau.
    SealDone,
    Invalidate(u64, u64),
    /// Vecteur rendu à la réserve.
    VectorFreed(u8),
    ReadPort(u16),
    WritePort(u16, u8),
    Line(basalte_apic::ioapic::Line, u8, u32),
    /// Vecteur dirigé vers un identifiant APIC (0.26.0).
    Routed(u8, u32),
    /// Mémoire ouverte à une fonction PCI : (page de configuration,
    /// base, pages).
    Attach(u64, u64, u64),
    /// Attache en lecture seule (0.22.0, une surface épinglée).
    AttachReadOnly(u64, u64, u64),
    /// Mémoire retirée du domaine de la fonction : (identifiant, base,
    /// pages).
    Detach(u64, u64, u64),
}

impl core::ops::Deref for TestMachine {
    type Target = SimMachine;
    fn deref(&self) -> &SimMachine {
        &self.sim
    }
}

impl core::ops::DerefMut for TestMachine {
    fn deref_mut(&mut self) -> &mut SimMachine {
        &mut self.sim
    }
}

impl PhysMem for TestMachine {
    fn read(&self, addr: u64) -> u64 {
        if let Some(pages) = self.reads.borrow_mut().as_mut() {
            pages.insert(addr & !(PAGE - 1));
        }
        self.accesses.set(self.accesses.get() + 1);
        self.sim.read(addr)
    }
    fn write(&mut self, addr: u64, value: u64) {
        assert!(
            !self.sealed.contains(&(addr & !(PAGE - 1))),
            "écriture par l'alias d'une trame scellée {addr:#x}"
        );
        self.accesses.set(self.accesses.get() + 1);
        self.sim.write(addr, value);
    }
}

impl FrameSource for TestMachine {
    fn alloc_frame(&mut self) -> Option<u64> {
        self.sim.alloc_frame()
    }
    fn free_frame(&mut self, frame: u64) {
        assert!(
            !self.sealed.contains(&frame),
            "trame scellée {frame:#x} rendue"
        );
        self.events.push(Event::Free(frame));
        self.sim.free_frame(frame);
    }
}

impl IndexClamp for TestMachine {
    fn clamp(&self, i: usize, len: usize) -> Option<usize> {
        self.clamps.borrow_mut().push((i, len));
        basalte_abi::Arithmetic.clamp(i, len)
    }
}

impl Machine for TestMachine {
    fn invalidate(&mut self, root: u64, va: u64) {
        self.flushed.push((root, va));
        self.events.push(Event::Invalidate(root, va));
    }
    fn retire_space(&mut self, root: u64) {
        self.events.push(Event::Retire(root));
    }
    fn forget_thread_state(&mut self, area: u64) {
        self.events.push(Event::ThreadState(area));
    }
    fn cpus_online(&self) -> u64 {
        self.online
    }
    fn cpus_idle(&self) -> u64 {
        self.idle
    }
    fn kick(&mut self, cpu: usize, band: u8) {
        self.kicks.push((cpu, band));
    }
    fn current_cpu(&self) -> usize {
        self.here
    }
    fn read_port(&mut self, port: u16) -> u8 {
        self.events.push(Event::ReadPort(port));
        0xFA
    }
    fn write_port(&mut self, port: u16, value: u8) {
        self.events.push(Event::WritePort(port, value));
    }
    fn prepare_line(&mut self, line: basalte_apic::ioapic::Line, vector: u8, apic_id: u32) -> bool {
        if line.controller == u8::MAX {
            return false;
        }
        self.events.push(Event::Line(line, vector, apic_id));
        true
    }
    fn free_vector(&mut self, vector: u8) {
        self.events.push(Event::VectorFreed(vector));
    }
    fn apic_id_of(&self, cpu: usize) -> Option<u32> {
        (cpu < 8).then_some(10 * cpu as u32)
    }
    fn route_vector(&mut self, vector: u8, _cpu: usize, apic_id: u32) -> bool {
        if self.unroutable == Some(apic_id) {
            return false;
        }
        self.events.push(Event::Routed(vector, apic_id));
        true
    }
    fn zero_frame(&mut self, frame: u64) {
        assert!(
            !self.sealed.contains(&frame),
            "trame scellée {frame:#x} mise à zéro"
        );
        self.sim.zero_frame(frame);
    }
    fn seal_frame(&mut self, frame: u64) -> bool {
        if let Some(n) = self.seal_budget.as_mut() {
            if *n == 0 {
                return false;
            }
            *n -= 1;
        }
        assert!(
            self.sealed.insert(frame),
            "trame {frame:#x} scellée deux fois"
        );
        true
    }
    fn seal_frames_done(&mut self) {
        self.events.push(Event::SealDone);
    }
    fn dma_attach(
        &mut self,
        device: u64,
        base: u64,
        pages: u64,
        writable: bool,
        owner: u64,
        budget: u64,
    ) -> (Result<u64, Error>, u64) {
        if let Some(e) = self.attach_error {
            return (Err(e), 0);
        }
        let opened = self.open_pages(device, &[(base, pages)], owner, budget);
        if opened.0.is_ok() {
            self.events.push(if writable {
                Event::Attach(device, base, pages)
            } else {
                Event::AttachReadOnly(device, base, pages)
            });
        }
        opened
    }
    fn dma_confined(&mut self, device: u64) -> Result<bool, Error> {
        Ok(self.confined.contains(&device))
    }
    fn dma_detach(&mut self, id: u64, base: u64, pages: u64) -> u64 {
        self.events.push(Event::Detach(id, base, pages));
        self.close_pages(id, pages)
    }
    fn dma_attach_frames(
        &mut self,
        device: u64,
        DmaBatch { frames, last }: DmaBatch,
        writable: bool,
        owner: u64,
        budget: u64,
    ) -> (Result<u64, Error>, u64) {
        if let Some(e) = self.attach_error {
            return (Err(e), 0);
        }
        self.invalidations += usize::from(last);
        if frames.iter().any(|&f| self.open.contains(&(device, f))) {
            return (Err(Error::Busy), 0);
        }
        let pages: Vec<(u64, u64)> = frames.iter().map(|&f| (f, 1)).collect();
        let opened = self.open_pages(device, &pages, owner, budget);
        if opened.0.is_ok() {
            for &f in frames {
                self.open.insert((device, f));
                self.events.push(if writable {
                    Event::Attach(device, f, 1)
                } else {
                    Event::AttachReadOnly(device, f, 1)
                });
            }
        }
        opened
    }
    fn dma_detach_frames(&mut self, id: u64, DmaBatch { frames, last }: DmaBatch) -> u64 {
        self.invalidations += usize::from(last);
        let device = (id - 1) << 12;
        for &f in frames {
            self.open.remove(&(device, f));
            self.events.push(Event::Detach(id, f, 1));
        }
        self.close_pages(id, frames.len() as u64)
    }
    fn interrupts_remapped(&self) -> bool {
        self.remapped
    }
    fn unseal_frame(&mut self, frame: u64) {
        assert!(self.sealed.remove(&frame), "trame {frame:#x} non scellée");
    }
    fn user_view_top(&self) -> Option<u64> {
        self.view
    }
    fn alloc_pair(&mut self) -> Option<u64> {
        let first = self.sim.alloc_pair()?;
        if let Some(junk) = self.dirty_pair {
            self.sim.write(first + PAGE + 8 * 300, junk);
        }
        Some(first)
    }
    fn free_pair(&mut self, first: u64) {
        for frame in [first, first + PAGE] {
            self.events.push(Event::Free(frame));
            self.sim.free_frame(frame);
        }
    }
    fn alloc_block(&mut self, order: u32) -> Option<u64> {
        self.sim.alloc_block(order)
    }
    fn free_block(&mut self, base: u64, order: u32) {
        for i in 0..1u64 << order {
            self.events.push(Event::Free(base + i * PAGE));
            self.sim.free_frame(base + i * PAGE);
        }
    }
}

/// Adresse d'un processus, pour lire ses champs dans les tests.
impl core::ops::Add<u64> for &ProcessRef {
    type Output = u64;
    fn add(self, offset: u64) -> u64 {
        self.0 + offset
    }
}

/// Entrées de la moitié haute de la racine du noyau simulée.
const KERNEL_ENTRY_256: u64 = 0xA_A000 | 3;
const KERNEL_ENTRY_511: u64 = 0xB_B000 | 3;

fn kernel(frames: usize) -> Kernel<TestMachine> {
    kernel_with_view(frames, None)
}

/// Entrée 511 de la vue utilisateur simulée (arbre commun).
const COMMON_TREE: u64 = 0xC_C000 | 3;

fn kernel_with_view(frames: usize, view: Option<u64>) -> Kernel<TestMachine> {
    let mut sim = SimMachine::new(frames);
    let kernel_root = sim.alloc_frame().unwrap();
    sim.write(kernel_root + 8 * 256, KERNEL_ENTRY_256);
    sim.write(kernel_root + 8 * 511, KERNEL_ENTRY_511);
    let m = TestMachine {
        view,
        ..reference_machine(sim)
    };
    Kernel::new(m, 4, kernel_root, |m| m.free_frames() as u64).unwrap()
}

/// Machine de test neuve sur `sim`, sans vue utilisateur.
fn reference_machine(sim: SimMachine) -> TestMachine {
    TestMachine {
        sim,
        flushed: Vec::new(),
        events: Vec::new(),
        view: None,
        sealed: BTreeSet::new(),
        seal_budget: None,
        reads: core::cell::RefCell::new(None),
        accesses: core::cell::Cell::new(0),
        clamps: core::cell::RefCell::new(Vec::new()),
        dirty_pair: None,
        online: 1,
        idle: 0,
        here: 0,
        kicks: Vec::new(),
        confined: std::vec::Vec::new(),
        attach_error: None,
        remapped: false,
        unroutable: None,
        open: BTreeSet::new(),
        invalidations: 0,
        domains: BTreeMap::new(),
    }
}

/// Noyau construit en place (0.17.2) : `empty` ne prend rien à la
/// machine, `start` fait le reste sur la place même ; le résultat est
/// celui de `new`. Le noyau ne passe jamais par la pile (un compilateur
/// aux cadres plus gros, Cranelift, la débordait dans `Kernel::new`).
#[test]
fn a_kernel_built_in_place_starts_like_a_new_one() {
    let reference = kernel(256);
    let mut sim = SimMachine::new(256);
    let kernel_root = sim.alloc_frame().unwrap();
    sim.write(kernel_root + 8 * 256, KERNEL_ENTRY_256);
    sim.write(kernel_root + 8 * 511, KERNEL_ENTRY_511);
    let mut m = reference_machine(sim);
    let free = m.free_frames();
    m.events.clear();
    let mut k = std::boxed::Box::new(Kernel::empty(m));
    assert_eq!(k.machine.free_frames(), free, "empty a pris une trame");
    k.start(4, kernel_root, |m| m.free_frames() as u64).unwrap();
    let (a, b) = (k.root(), {
        let mut r = reference;
        let root = r.root();
        let status = r.sys_process_status(&root, 1);
        r.put(root);
        status
    });
    assert_eq!(k.sys_process_status(&a, 1), b);
    k.put(a);
}

impl Kernel<TestMachine> {
    /// Attente d'un fil dans les tests : **la séquence du répartiteur**
    /// (`kernel/src/dispatch.rs`), par la seule entrée publique
    /// [`Kernel::block_current`] — référence du processus du fil prise
    /// comme à l'entrée d'un appel système, rendue avant l'attente. Un
    /// test ne peut donc pas enchaîner un appel et son attente sans le
    /// `put` qui les sépare dans le noyau (relecture de 0.6.2 à 0.6.9,
    /// C1 : c'est ce raccourci qui cachait l'usage après libération).
    fn thread_block(&mut self, _cpu: usize, t: ThreadRef, b: Blocker) {
        let caller = self.thread_process(&t);
        self.block_current(caller, t, b);
    }
}

/// Vérifie la cohérence de tout ce qui est visible : chaque case pleine
/// est dans la liste de son objet, les liens sont symétriques, le nombre
/// de poignées est la longueur de la liste, chaque compte tient son
/// invariant.
/// Sert toute la liste de travail du démontage, par pas.
fn settle(k: &mut Kernel<TestMachine>) {
    while k.reap(0, REAP_STEP) {}
}

fn check(k: &Kernel<TestMachine>, processes: &[&ProcessRef]) {
    assert_eq!(k.finish_refusals(), 0, "fil fini deux fois");
    // Statistiques (0.32.0) : les totaux tenus par le noyau sont la somme
    // des comptes de tous les processus de l'arbre, et la liste de tous
    // les processus les tient tous, dans l'ordre des identifiants.
    let tree = live_processes(k);
    check_reap_queues(k, &tree);
    let (used, reserved) = tree.iter().fold((0, 0), |(u, r), &p| {
        let a = k.account_of(p);
        (u + a.used, r + a.reserved)
    });
    assert_eq!(k.accounts_total(), (used, reserved), "totaux des comptes");
    let mut listed = Vec::new();
    let mut p = k.all_processes_head();
    while p != 0 {
        listed.push(p);
        p = k.r(p + P_ALL_NEXT);
    }
    assert_eq!(
        listed.iter().copied().collect::<BTreeSet<u64>>(),
        tree,
        "liste des processus"
    );
    assert_eq!(listed.len() as u64, k.process_count());
    assert!(
        listed
            .windows(2)
            .all(|w| k.process_id(w[0]) < k.process_id(w[1]))
    );
    let mut by_object: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let mut writers: BTreeMap<u64, u64> = BTreeMap::new();
    for &&ProcessRef(p) in processes {
        if k.state(p) >= PROCESS_DYING {
            if k.r(p + P_REAP_PHASE) != process::PHASE_DONE {
                // Démontage en cours : sa table, ce qu'il en reste, est
                // cohérente.
                for index in 1..k.r(p + P_NEXT_INDEX) {
                    if let Some(slot) = k.slot_of(p, index) {
                        let obj = k.r(slot + S_OBJECT);
                        if obj != 0 && obj != p {
                            by_object.entry(obj).or_default().push(slot);
                        }
                    }
                }
                continue;
            }
            // Un démonté n'a plus ni table, ni liste de cases libres, ni
            // espace, ni fil, ni enfant.
            assert_eq!(k.r(p + P_THREAD_HEAD), 0);
            assert_eq!(k.r(p + P_CHILD), 0);
            for field in [
                P_DIR,
                P_FREE_SLOT,
                P_NEXT_INDEX,
                P_ASPACE,
                P_MAP_COUNT,
                P_FUTEX,
            ] {
                assert_eq!(k.r(p + field), 0);
            }
            for page in 0..MAP_INDEX_PAGES {
                assert_eq!(k.r(p + P_MAP_INDEX + 8 * page), 0);
            }
            continue;
        }
        assert!(k.account_of(p).is_consistent());
        let live_slots = (1..k.r(p + P_NEXT_INDEX))
            .filter(|&i| {
                k.slot_of(p, i)
                    .is_some_and(|slot| k.r(slot + S_OBJECT) != 0)
            })
            .count() as u64;
        assert_eq!(
            k.r(p + P_HANDLES),
            live_slots,
            "poignées comptées de {p:#x}"
        );
        // Tables isolées : la vue utilisateur suit la vue du noyau dans la
        // moitié basse, rien d'autre que l'arbre commun en haut.
        assert!(k.user_view_ok(&ProcessRef(p)), "vue utilisateur de {p:#x}");
        // Chaque page présente de la moitié basse est une trame prise (ou
        // de l'arène), et il y en a autant que de pages projetées. La page
        // de l'horloge (0.15.0) est à part : la trame du noyau, en lecture
        // seule, jamais exécutable.
        let clock = basalte_abi::CLOCK_PAGE;
        if let Some(e) = k.entry(p, clock) {
            assert_eq!(e & PTE_ADDRESS, k.clock_frame(), "trame de l'horloge");
            assert_eq!(e & 2, 0, "horloge inscriptible");
            assert_ne!(e & (1 << 63), 0, "horloge exécutable");
        }
        let leaves: Vec<u64> = lower_entries(k, p)
            .into_iter()
            .filter(|&(va, _)| va != clock)
            .map(|(_, e)| e & PTE_ADDRESS)
            .collect();
        for &f in &leaves {
            assert!(
                k.machine.is_taken(f) || (ARENA..ARENA + ARENA_PAGES * PAGE).contains(&f),
                "trame {f:#x} projetée sans être prise"
            );
        }
        let entries: BTreeMap<u64, u64> = lower_entries(k, p)
            .into_iter()
            .filter(|&(va, _)| va != clock)
            .collect();
        let mut present = 0;
        let mut previous_end = 0;
        let n = k.map_count(p);
        assert!(n <= basalte_uspace::MAX_MAPPINGS);
        for page in 0..MAP_INDEX_PAGES {
            let used = page < n.div_ceil(MAP_INDEX_ENTRIES);
            assert_eq!(
                k.r(p + P_MAP_INDEX + 8 * page) != 0,
                used,
                "page {page} de la table"
            );
        }
        for i in 0..n {
            let rec = k.map_at(p, i);
            let start = k.r(rec + MAP_START);
            // Triée par adresse, sans chevauchement.
            assert!(start >= previous_end, "table triée");
            previous_end = k.map_end(rec);
            let pages = k.r(rec + MAP_PAGES);
            let access = k.r(rec + MAP_ACCESS);
            let mem = k.r(rec + MAP_MEM);
            // Pages inscriptibles notées = pages de la projection si son
            // accès permet l'écriture (prises ou à prendre) ; la source
            // compte les projections qui en ont.
            let writable = if access & W != 0 { pages } else { 0 };
            assert_eq!(k.r(rec + MAP_WPAGES), writable, "pages inscriptibles");
            if writable != 0 {
                *writers.entry(k.source_of(mem)).or_default() += 1;
            }
            // Chaque page présente porte l'accès de sa projection et la
            // trame de sa page dans la `Memory` ; une mémoire sans arbre
            // est présente partout.
            let mut here = 0;
            for (&va, &e) in entries.range(start..previous_end) {
                let j = k.r(rec + MAP_OFFSET) + (va - start) / PAGE;
                assert_eq!(e & 2 != 0, access & W != 0, "écriture de {va:#x}");
                assert_eq!(e & (1 << 63) == 0, access & X != 0, "exécution de {va:#x}");
                assert_eq!(
                    Some(e & PTE_ADDRESS),
                    page_frame(k, mem, j),
                    "trame de {va:#x}"
                );
                here += 1;
            }
            if !matches!(k.mem_kind(mem), Kind::Anonymous | Kind::Window) {
                assert_eq!(here, pages, "projection présente dès sa naissance");
            }
            present += here;
        }
        assert_eq!(leaves.len() as u64, present, "pages présentes et projetées");
        for index in 1..k.r(p + P_NEXT_INDEX) {
            let slot = k.slot_of(p, index).unwrap();
            let obj = k.r(slot + S_OBJECT);
            if obj != 0 && obj != p {
                assert_eq!(k.r(slot + S_TABLE), p);
                by_object.entry(obj).or_default().push(slot);
            }
        }
    }
    // Compte des projections inscriptibles de chaque source vue (les
    // processus passés sont tous ceux qui projettent).
    for (&src, &count) in &writers {
        assert_eq!(k.r(src + M_WRITERS), count, "M_WRITERS de {src:#x}");
    }
    for (obj, slots) in by_object {
        let mut walked = Vec::new();
        let mut prev = 0;
        let mut s = k.r(obj + HANDLES);
        while s != 0 {
            assert_eq!(k.r(s + S_PREV), prev, "lien précédent");
            walked.push(s);
            prev = s;
            s = k.r(s + S_NEXT);
        }
        assert_eq!(k.count(obj), walked.len() as u64);
        let receive = u64::from(Rights::RECEIVE.bits());
        if k.r(obj + META) >> 32 & 0xFF == ObjectType::Endpoint as u64 {
            let holders = walked
                .iter()
                .filter(|&&s| k.r(s + S_RIGHTS) & receive != 0)
                .count() as u64;
            assert_eq!(k.r(obj + E_RECEIVERS), holders, "détenteurs de RECEIVE");
        }
        // P1 (0.35.0) : poignées `SEND` comptées, plus les tenues du noyau
        // (fins, vecteurs) ; orpheline si et seulement si plus personne.
        if k.r(obj + META) >> 32 & 0xFF == ObjectType::Notification as u64 {
            let send = u64::from(Rights::SEND.bits());
            let holders = walked
                .iter()
                .filter(|&&s| k.r(s + S_RIGHTS) & send != 0)
                .count() as u64;
            let senders = k.r(obj + N_SENDERS);
            assert!(
                senders >= holders,
                "détenteurs de SEND {senders} < {holders}"
            );
            assert_eq!(
                k.r(obj + META) & FLAG_ORPHANED != 0,
                senders == 0,
                "orpheline si et seulement si personne ne la signale"
            );
        }
        walked.sort();
        let mut slots = slots;
        slots.sort();
        assert_eq!(walked, slots);
    }
}

/// Trames des pages présentes de la moitié basse de l'espace de `p`.
/// Trame de la page `j` de `mem`, sans la prendre si elle manque.
fn page_frame(k: &Kernel<TestMachine>, mem: u64, j: u64) -> Option<u64> {
    match k.mem_kind(mem) {
        Kind::Anonymous | Kind::Window => {
            let src = k.source_of(mem);
            let j = if src == mem {
                j
            } else {
                k.r(mem + M_OFFSET) + j
            };
            let height = k.r(src + M_HEIGHT) as u32;
            basalte_memobj::lookup(&k.machine, src + M_ROOT, height, j)
        }
        _ => Some(k.r(mem + M_BASE) + j * PAGE),
    }
}

/// Adresse et entrée de chaque page présente de la moitié basse de `p`.
fn lower_entries(k: &Kernel<TestMachine>, p: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let root = k.r(p + P_ASPACE);
    if root == 0 {
        return out;
    }
    let present = |e: u64| e & 1 != 0;
    for i4 in 0..256 {
        let e4 = k.r(root + 8 * i4);
        if !present(e4) {
            continue;
        }
        for i3 in 0..512 {
            let e3 = k.r((e4 & PTE_ADDRESS) + 8 * i3);
            if !present(e3) {
                continue;
            }
            for i2 in 0..512 {
                let e2 = k.r((e3 & PTE_ADDRESS) + 8 * i2);
                if !present(e2) {
                    continue;
                }
                for i1 in 0..512 {
                    let e1 = k.r((e2 & PTE_ADDRESS) + 8 * i1);
                    if present(e1) {
                        out.push((i4 << 39 | i3 << 30 | i2 << 21 | i1 << 12, e1));
                    }
                }
            }
        }
    }
    out
}

#[test]
fn the_root_process_holds_itself_at_index_1_with_read_and_map_only() {
    let mut k = kernel(64);
    let root = k.root();
    let cap = k.lookup(&root, 1).unwrap();
    assert_eq!(cap.object, root.0);
    assert_eq!(cap.otype, ObjectType::Process);
    assert_eq!(cap.rights, Rights::SELF_PROCESS);
    // Elle ne se donne pas.
    assert_eq!(
        k.sys_handle_duplicate(&root, 1, 0, 0, 0),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.sys_object_destroy(&root, 1), Err(Error::AccessDenied));
    // Compte racine : trames libres moins la réserve, déjà débité de sa
    // table (répertoire et première page de cases) et de la racine de son
    // espace d'adressage ; la racine des tables du noyau simulée et l'objet
    // racine sont hors compte.
    let a = k.account(&root);
    assert_eq!(a.used, 3);
    assert_eq!(a.limit, 64 - 2 - 4);
}

#[test]
fn invalid_handles_are_refused() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(&root).unwrap();
    for bad in [0, 2000, 40_000, e | 1 << 32, e + (1 << 15)] {
        assert_eq!(k.lookup(&root, bad), Err(Error::InvalidHandle), "{bad:#x}");
    }
    k.sys_handle_close(&root, e).unwrap();
    assert_eq!(k.sys_handle_close(&root, e), Err(Error::InvalidHandle));
    // La case est réutilisée, sous une autre génération : l'ancienne
    // valeur reste invalide.
    let again = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(again & 0x7FFF, e & 0x7FFF);
    assert_ne!(again, e);
    assert_eq!(k.lookup(&root, e), Err(Error::InvalidHandle));
}

#[test]
fn a_slot_at_the_maximal_generation_is_retired() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(&root).unwrap();
    let slot = k.lookup(&root, e).unwrap().slot;
    let index = k.r(slot + S_GEN) & !0xFFFF_FFFF;
    k.w(slot + S_GEN, index | u64::from(MAX_GENERATION));
    let e = u64::from(e as u32 & 0x7FFF) | u64::from(MAX_GENERATION) << 15;
    k.sys_handle_close(&root, e).unwrap();
    let next = k.sys_endpoint_create(&root).unwrap();
    assert_ne!(next & 0x7FFF, e & 0x7FFF, "case retirée");
}

#[test]
fn duplication_reduces_rights_and_never_widens_them() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(&root).unwrap();
    let all = u64::from(Rights::for_creator(ObjectType::Endpoint).bits());
    let send = k.sys_handle_duplicate(&root, e, SEND | DUP, 0, 0).unwrap();
    assert_eq!(
        k.lookup(&root, send).unwrap().rights.bits() as u64,
        SEND | DUP
    );
    assert_eq!(
        k.sys_handle_duplicate(&root, send, SEND | RECEIVE, 0, 0),
        Err(Error::AccessDenied)
    );
    // Un droit sans objet pour le type, un bit inconnu : `InvalidArgument`.
    let read = u64::from(Rights::READ.bits());
    assert_eq!(
        k.sys_handle_duplicate(&root, e, read, 0, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_handle_duplicate(&root, e, 1 << 12, 0, 0),
        Err(Error::InvalidArgument)
    );
    // Sans `DUPLICATE` : rien.
    let bare = k.sys_handle_duplicate(&root, e, SEND, 0, 0).unwrap();
    assert_eq!(
        k.sys_handle_duplicate(&root, bare, SEND, 0, 0),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_handle_duplicate(&root, e, all, 0, 2),
        Err(Error::InvalidArgument)
    );
}

/// Générateur déterministe (xorshift64).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn no_sequence_of_duplications_grows_a_set_of_rights() {
    let mut k = kernel(64);
    let root = k.root();
    let mut rng = Rng(0x1234_5678);
    let first = k.sys_endpoint_create(&root).unwrap();
    let mut handles = Vec::from([(first, k.lookup(&root, first).unwrap().rights)]);
    let rounds = if cfg!(miri) { 60 } else { 600 };
    for _ in 0..rounds {
        let (h, rights) = handles[rng.next() as usize % handles.len()];
        let asked = rng.next() & 0x3FF;
        match k.sys_handle_duplicate(&root, h, asked, 0, 0) {
            Ok(new) => {
                let got = k.lookup(&root, new).unwrap().rights;
                assert!(got.is_subset_of(rights));
                assert_eq!(u64::from(got.bits()), asked);
                handles.push((new, got));
            }
            Err(e) => assert!(matches!(e, Error::AccessDenied | Error::InvalidArgument)),
        }
    }
}

#[test]
fn only_a_receiver_or_a_manager_sets_a_tag_and_a_tagged_handle_cannot_serve() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(&root).unwrap();
    let send = k.sys_handle_duplicate(&root, e, SEND | DUP, 0, 0).unwrap();
    // Un simple détenteur de `SEND` ne fabrique pas d'étiquette.
    assert_eq!(
        k.sys_handle_duplicate(&root, send, SEND, 7, SET_TAG),
        Err(Error::AccessDenied)
    );
    // Une étiquette sans `SET_TAG` : refusée.
    assert_eq!(
        k.sys_handle_duplicate(&root, send, SEND, 7, 0),
        Err(Error::InvalidArgument)
    );
    let tagged = k
        .sys_handle_duplicate(&root, e, SEND | DUP | TRANSFER, 0xABCD, SET_TAG)
        .unwrap();
    assert_eq!(k.lookup(&root, tagged).unwrap().tag, 0xABCD);
    // Une poignée étiquetée n'est jamais une poignée de serveur.
    assert_eq!(
        k.sys_handle_duplicate(&root, e, RECEIVE, 1, SET_TAG),
        Err(Error::AccessDenied)
    );
    // La copie garde l'étiquette ; le détenteur ne peut pas la changer.
    let copy = k.sys_handle_duplicate(&root, tagged, SEND, 0, 0).unwrap();
    assert_eq!(k.lookup(&root, copy).unwrap().tag, 0xABCD);
    assert_eq!(
        k.sys_handle_duplicate(&root, tagged, SEND, 1, SET_TAG),
        Err(Error::AccessDenied)
    );
    // `SET_TAG` sur un autre type : `WrongType`.
    let child = k.sys_process_create(&root, 4, 1, 0, 0).unwrap();
    assert_eq!(
        k.sys_handle_duplicate(&root, child, DUP, 1, SET_TAG),
        Err(Error::WrongType)
    );
}

#[test]
fn handle_info_shows_the_tag_only_to_a_proven_receiver() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(&root).unwrap();
    let tagged = k.sys_handle_duplicate(&root, e, SEND, 42, SET_TAG).unwrap();
    let (word, size, tag) = k.sys_handle_info(&root, tagged, 0).unwrap();
    assert_eq!(word & 0xFF, ObjectType::Endpoint as u64);
    assert_eq!((word >> 8) & 0xFFFF, SEND);
    assert_eq!(word & INFO_TAG_HIDDEN, INFO_TAG_HIDDEN);
    assert_eq!((size, tag), (0, 0));
    // Preuve : une poignée `RECEIVE` de la même `Endpoint`.
    let (word, _, tag) = k.sys_handle_info(&root, tagged, e).unwrap();
    assert_eq!((word & INFO_TAG_HIDDEN, tag), (0, 42));
    // Une preuve d'une autre `Endpoint`, ou sans `RECEIVE` ni `MANAGE` :
    // étiquette cachée.
    let other = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(k.sys_handle_info(&root, tagged, other).unwrap().2, 0);
    assert_eq!(k.sys_handle_info(&root, tagged, tagged).unwrap().2, 0);
    assert_eq!(
        k.sys_handle_info(&root, tagged, 9999),
        Err(Error::InvalidHandle)
    );
    // Hors `Endpoint` : rien de caché.
    let (word, _, _) = k.sys_handle_info(&root, 1, 0).unwrap();
    assert_eq!(word & INFO_TAG_HIDDEN, 0);
}

#[test]
fn destroying_an_endpoint_held_in_two_tables_empties_both_and_refunds_everything() {
    let mut k = kernel(64);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let child = k.sys_process_create(&root, 8, 1, 0, 0).unwrap();
    let child_p = k.process_of(&root, child).unwrap();
    let e = k.sys_endpoint_create(&root).unwrap();
    let there = k.copy_handle(&root, e, &child_p, SEND).unwrap();
    let there = u64::from(there.raw());
    check(&k, &[&root, &child_p]);
    k.sys_object_destroy(&root, e).unwrap();
    assert_eq!(k.lookup(&root, e), Err(Error::InvalidHandle));
    assert_eq!(k.lookup(&child_p, there), Err(Error::InvalidHandle));
    check(&k, &[&root, &child_p]);
    k.sys_object_destroy(&root, child).unwrap();
    assert_eq!(k.lookup(&root, child), Err(Error::InvalidHandle));
    k.put(child_p);
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

/// `object_destroy` borné (constat de la clôture du jalon 1.5) : un objet
/// tenu par plus de poignées que [`DESTROY_STEP`] n'en voit vider qu'au plus
/// autant par l'appel ; toutes sont pourtant refusées aussitôt, et le reste
/// est vidé par pas par la liste de travail du démontage, dans toutes les
/// tables, jusqu'à la mort de l'objet et au remboursement des comptes. Un
/// détenteur qui meurt pendant la révocation vide ses cases lui-même.
#[test]
fn object_destroy_empties_at_most_a_step_of_handles_and_the_work_list_the_rest() {
    for kill_holder in [false, true] {
        let mut k = kernel(256);
        let root = k.root();
        let start = (k.account(&root), k.machine.free_frames());
        let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
        let child_p = k.process_of(&root, child).unwrap();
        let e = k.sys_endpoint_create(&root).unwrap();
        let obj = k.lookup(&root, e).unwrap().object;
        let extra = 2 * DESTROY_STEP + 10;
        let mut here = Vec::from([e]);
        let mut there = Vec::new();
        for i in 0..extra {
            // Quelques copies dans la table de la racine (une page de plus
            // y resterait prise), les autres dans celle de l'enfant.
            if i < 6 {
                here.push(k.sys_handle_duplicate(&root, e, SEND, 0, 0).unwrap());
            } else {
                let h = k.copy_handle(&root, e, &child_p, SEND).unwrap();
                there.push(u64::from(h.raw()));
            }
        }
        let total = extra + 1;
        assert_eq!(k.count(obj), total);
        let steps_before = k.reap_steps();
        k.sys_object_destroy(&root, e).unwrap();
        // Travail borné : au plus `DESTROY_STEP` poignées vidées par l'appel.
        assert_eq!(k.count(obj), total - DESTROY_STEP);
        // Mais aucune n'est plus utilisable, dans aucune table.
        for &h in &here {
            assert_eq!(k.lookup(&root, h), Err(Error::InvalidHandle));
            assert_eq!(k.sys_handle_close(&root, h), Err(Error::InvalidHandle));
            assert_eq!(
                k.sys_handle_duplicate(&root, h, SEND, 0, 0),
                Err(Error::InvalidHandle)
            );
            assert_eq!(k.sys_object_destroy(&root, h), Err(Error::InvalidHandle));
        }
        for &h in &there {
            assert_eq!(k.lookup(&child_p, h), Err(Error::InvalidHandle));
        }
        check(&k, &[&root, &child_p]);
        if kill_holder {
            // Le détenteur meurt à mi-révocation : son démontage retire ses
            // cases de la liste de l'objet, qui reste dans la liste de travail.
            k.sys_object_destroy(&root, child).unwrap();
        }
        // Le reste par pas de la liste de travail.
        let mut steps = 0;
        while k.reap(0, REAP_STEP) {
            steps += 1;
            check(&k, &[&root, &child_p]);
        }
        assert!(steps >= 1, "vidé en plusieurs pas");
        assert!(k.reap_steps() > steps_before);
        if !kill_holder {
            k.sys_handle_close(&root, child).unwrap();
        }
        k.put(child_p);
        settle(&mut k);
        assert_eq!(
            (k.account(&root), k.machine.free_frames()),
            start,
            "{kill_holder}"
        );
    }
}

/// Un processus détruit par une poignée parmi plus de [`DESTROY_STEP`] :
/// tué aussitôt, ses poignées révoquées par pas, puis mort et rendu. Son
/// démontage (quelque 700 unités, surtout le parcours du répertoire et des
/// tables) finit avant la révocation (1024 poignées) : sa fin, sautée
/// pendant la révocation, est due à la dernière poignée, même tenu par une
/// référence du noyau.
#[test]
fn destroying_a_process_with_many_handles_kills_it_at_once_and_revokes_by_steps() {
    let mut k = kernel(512);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let holder = k.sys_process_create(&root, 128, 1, 0, 0).unwrap();
    let holder_p = k.process_of(&root, holder).unwrap();
    let child = k.sys_process_create(&root, 8, 1, 0, 0).unwrap();
    let child_p = k.process_of(&root, child).unwrap();
    let c = child_p.0;
    let copies: Vec<u64> = (0..16 * DESTROY_STEP)
        .map(|_| u64::from(k.copy_handle(&root, child, &holder_p, 0).unwrap().raw()))
        .collect();
    k.sys_object_destroy(&root, child).unwrap();
    assert!(k.state(c) >= PROCESS_DYING, "tué par l'appel");
    assert_eq!(k.count(c), 15 * DESTROY_STEP + 1);
    for &h in &copies {
        assert_eq!(k.lookup(&holder_p, h), Err(Error::InvalidHandle));
    }
    check(&k, &[&root, &holder_p]);
    while k.reap(0, REAP_STEP) {
        if k.r(c + P_REAP_PHASE) == process::PHASE_DONE {
            assert!(k.count(c) > 0, "démontage fini avant la révocation");
        }
    }
    assert_eq!(k.state(c), PROCESS_DEAD, "fin due à la dernière poignée");
    k.put(child_p);
    k.sys_handle_close(&root, holder).unwrap();
    k.put(holder_p);
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

#[test]
fn an_object_held_elsewhere_keeps_its_dead_creator_account_alive() {
    let mut k = kernel(64);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let child = k.sys_process_create(&root, 8, 1, 0, 0).unwrap();
    let child_p = k.process_of(&root, child).unwrap();
    // L'enfant crée une `Endpoint` (payée par lui) ; la racine en garde
    // une copie, puis l'enfant meurt.
    let e = k.sys_endpoint_create(&child_p).unwrap();
    let here = k.copy_handle(&child_p, e, &root, SEND).unwrap();
    k.sys_handle_close(&root, child).unwrap();
    let c = child_p.0;
    k.put(child_p);
    settle(&mut k);
    // Mort aussitôt (0.10.2) : seule la page de l'`Endpoint` lui reste
    // débitée, et réservée chez la racine ; le reste de sa limite est rendu.
    assert_eq!(k.state(c), PROCESS_DEAD, "démonté, compte non vide");
    assert_eq!(k.account_of(c).used, 1, "la page de l'Endpoint");
    assert_eq!(k.account_of(c).limit, 1);
    assert_eq!(k.account(&root).reserved, 1);
    // La dernière poignée fermée : tout revient.
    k.sys_handle_close(&root, u64::from(here.raw())).unwrap();
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

/// Défaut de 0.4.0 : un processus tué par une poignée de lui-même
/// copiée dans sa table, puis qui appelle encore. Chaque appel doit être
/// refusé (`BadState`) sans toucher une trame rendue ni la page 0.
#[test]
fn a_reference_to_a_destroyed_process_never_names_the_one_that_reuses_its_record() {
    // Une référence gardée au-delà de la destruction ne doit jamais
    // désigner le processus suivant.
    let mut k = kernel(256);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let h = k.sys_process_create(&root, 8, 1, 0, 0).unwrap();
    let stale = k.process_of(&root, h).unwrap();
    k.sys_object_destroy(&root, h).unwrap();
    settle(&mut k);
    let h2 = k.sys_process_create(&root, 8, 1, 0, 0).unwrap();
    let fresh = k.process_of(&root, h2).unwrap();
    assert_ne!(
        stale.0, fresh.0,
        "enregistrement réutilisé sous une référence"
    );
    assert_eq!(k.sys_endpoint_create(&stale), Err(Error::BadState));
    assert_eq!(k.outstanding(), 3);
    // Rendue, la référence libère l'enregistrement : le suivant le reprend.
    let old = stale.0;
    k.put(stale);
    let h3 = k.sys_process_create(&root, 8, 1, 0, 0).unwrap();
    let third = k.process_of(&root, h3).unwrap();
    assert_eq!(third.0, old);
    for h in [h2, h3] {
        k.sys_object_destroy(&root, h).unwrap();
    }
    k.put(fresh);
    k.put(third);
    assert_eq!(k.outstanding(), 1);
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

#[test]
fn a_dead_process_is_refused_as_a_caller() {
    let mut k = kernel(256);
    let root = k.root();
    let child_h = k.sys_process_create(&root, 32, 1, 0, 0).unwrap();
    let child = k.process_of(&root, child_h).unwrap();
    // Le noyau tient l'objet, comme le fera un fil au jalon 1.5.
    k.hold(child.0);
    let rights =
        u64::from((Rights::READ | Rights::MAP | Rights::MANAGE | Rights::DUPLICATE).bits());
    let me = u64::from(k.copy_handle(&root, child_h, &child, rights).unwrap().raw());
    let e = k.sys_endpoint_create(&child).unwrap();
    k.sys_handle_close(&child, e).unwrap();
    k.sys_object_destroy(&child, me).unwrap();
    assert_eq!(k.sys_endpoint_create(&child), Err(Error::BadState));
    assert_eq!(k.sys_memory_create(&child, 1, 0, 0), Err(Error::BadState));
    assert_eq!(
        k.sys_process_create(&child, 3, 1, 0, 0),
        Err(Error::BadState)
    );
    assert_eq!(k.sys_handle_close(&child, me), Err(Error::BadState));
    assert_eq!(
        k.sys_handle_duplicate(&child, me, 0, 0, 0),
        Err(Error::BadState)
    );
    assert_eq!(
        k.sys_handle_info(&child, me, 0).map(|_| ()),
        Err(Error::BadState)
    );
    assert_eq!(k.sys_object_destroy(&child, me), Err(Error::BadState));
    assert_eq!(
        k.sys_memory_map(&child, me, me, VA, 0, 1, R),
        Err(Error::BadState)
    );
    assert_eq!(k.sys_memory_unmap(&child, me, VA, 1), Err(Error::BadState));
    assert_eq!(
        k.sys_memory_protect(&child, me, VA, 1, R),
        Err(Error::BadState)
    );
    assert_eq!(
        k.sys_memory_derive(&child, me, 0, 1, 0, 0),
        Err(Error::BadState)
    );
    assert_eq!(k.sys_memory_physical(&child, me), Err(Error::BadState));
    assert_eq!(
        k.sys_process_status(&child, me).map(|_| ()),
        Err(Error::BadState)
    );
    assert_eq!(k.sys_interrupt_create(&child, me, 0), Err(Error::BadState));
    assert_eq!(
        k.sys_interrupt_msi_message(&child, me),
        Err(Error::BadState)
    );
    // Son espace n'existe plus ; son compte reste lisible.
    assert_eq!(k.translate(&child, VA), None);
    assert_eq!(k.space_root(&child), Err(Error::BadState));
    let _ = k.account(&child);
    // Ni comme source ni comme destination d'une copie.
    let e = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(k.copy_handle(&root, e, &child, SEND), Err(Error::BadState));
    assert_eq!(k.copy_handle(&child, me, &root, 0), Err(Error::BadState));
    k.release(child.0);
    k.drain();
}

/// Défense en profondeur derrière [`Kernel::live`] : même appelés de
/// l'intérieur, un processus mort ne reçoit plus de poignée et ne paie
/// plus rien.
#[test]
fn a_dead_process_pays_nothing_and_receives_no_handle() {
    let mut k = kernel(128);
    let root = k.root();
    let h = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    let c = k.process_of(&root, h).unwrap().0;
    k.hold(c);
    let e = k.sys_endpoint_create(&root).unwrap();
    let obj = k.lookup(&root, e).unwrap().object;
    k.sys_object_destroy(&root, h).unwrap();
    assert_eq!(
        k.insert(c, obj, ObjectType::Endpoint, Rights::SEND, 0)
            .map(|_| ()),
        Err(Error::BadState)
    );
    assert_eq!(k.new_record(c, 64), Err(Error::BadState));
    assert_eq!(k.charge(c, 1), Err(Error::BadState));
    assert_eq!(k.take_frame(c), Err(Error::BadState));
    assert_eq!(k.process_of(&ProcessRef(c), 1), Err(Error::BadState));
    k.release(c);
    k.drain();
}

/// Défaut de 0.4.0, second chemin : la construction d'un processus
/// qui échoue à l'une de ses trames (allocateur vide malgré le quota) ne
/// lit pas la page 0 comme un répertoire ; tout est rendu.
#[test]
fn a_process_whose_construction_fails_at_any_frame_leaves_nothing() {
    // L'échec à la première (répertoire), à la deuxième (espace) et à la
    // troisième trame (page de cases de la poignée de soi).
    for left in 0..3 {
        let mut k = kernel(64);
        let root = k.root();
        // Une page de slab des `Process` existe déjà chez la racine.
        let first = k.sys_process_create(&root, 3, 1, 0, 0).unwrap();
        let before = k.account(&root);
        let mut taken = Vec::new();
        while k.machine.free_frames() > left {
            taken.push(k.machine.alloc_frame().unwrap());
        }
        assert_eq!(
            k.sys_process_create(&root, 3, 1, 0, 0),
            Err(Error::OutOfMemory)
        );
        assert_eq!(k.account(&root), before);
        assert_eq!(k.machine.free_frames(), left);
        for f in taken {
            k.machine.free_frame(f);
        }
        k.sys_object_destroy(&root, first).unwrap();
    }
}

/// Relecture du jalon 1.5 (processus, M6) : deux processus `Created` ne se
/// tiennent jamais l'un l'autre (cycle sans démarreur possible, réserve du
/// créateur perdue) ; une fois leurs poignées fermées, les deux meurent et
/// tout revient.
#[test]
fn created_processes_never_hold_each_other() {
    let mut k = kernel(1024);
    let root = k.root();
    let start = k.account(&root);
    let a = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let b = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let manage = u64::from(Rights::MANAGE.bits() | Rights::DUPLICATE.bits());
    assert_eq!(
        k.sys_process_grant(&root, a, b, manage),
        Err(Error::BadState)
    );
    assert_eq!(
        k.sys_process_grant(&root, b, a, manage),
        Err(Error::BadState)
    );
    // Sa propre poignée reste permise (hors du compte des poignées).
    k.sys_process_grant(&root, a, a, manage).unwrap();
    k.sys_handle_close(&root, a).unwrap();
    k.sys_handle_close(&root, b).unwrap();
    settle(&mut k);
    assert_eq!(k.account(&root), start, "réserve du créateur rendue");
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn process_creation_rules() {
    let mut k = kernel(64);
    let root = k.root();
    assert_eq!(
        k.sys_process_create(&root, MIN_PROCESS_QUOTA - 1, 1, 0, 0),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(
        k.sys_process_create(&root, 4, 4, 0, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_process_create(&root, 4, 1, 0, 1),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_process_create(&root, 4, 1, 9, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_process_create(&root, 10_000, 1, 0, 0),
        Err(Error::QuotaExceeded)
    );
    let child = k.sys_process_create(&root, 6, 2, 0, 0).unwrap();
    let cap = k.lookup(&root, child).unwrap();
    assert_eq!(cap.rights, Rights::for_creator(ObjectType::Process));
    // Une bande plus prioritaire que la sienne : refusée.
    assert_eq!(
        k.sys_process_create(&ProcessRef(cap.object), 3, 1, 0, 0),
        Err(Error::AccessDenied)
    );
    // Sa propre table : soi à l'indice 1, compte débité de sa table et de
    // sa racine.
    assert_eq!(
        k.lookup(&ProcessRef(cap.object), 1).unwrap().object,
        cap.object
    );
    assert_eq!(k.account_of(cap.object).used, MIN_PROCESS_QUOTA);
    assert_eq!(k.account(&root).reserved, 6);
}

#[test]
fn a_deep_chain_of_processes_dies_without_recursion() {
    let mut k = kernel(2048);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    // La profondeur est bornée depuis la 0.36.0 (300 avant).
    let depth = MAX_TREE_DEPTH;
    let first = k.sys_process_create(&root, 4 * depth + 8, 1, 0, 0).unwrap();
    let mut p = k.process_of(&root, first).unwrap();
    for d in 1..depth {
        let h = k
            .sys_process_create(&p, 4 * (depth - d) + 4, 1, 0, 0)
            .unwrap();
        let next = k.process_of(&p, h).unwrap();
        k.put(p);
        p = next;
    }
    k.put(p);
    k.sys_handle_close(&root, first).unwrap();
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

#[test]
fn the_table_is_full_at_32767_handles() {
    if cfg!(miri) {
        return; // 32 767 insertions : trop long sous Miri.
    }
    let mut k = kernel(1024);
    let root = k.root();
    let e = k.sys_endpoint_create(&root).unwrap();
    let mut last = Ok(0);
    let mut n = LAST_BOOT_INDEX + 1; // soi, indices réservés, puis `e`.
    assert_eq!(e, n);
    while last.is_ok() {
        last = k.sys_handle_duplicate(&root, e, SEND, 0, 0);
        n += 1;
    }
    assert_eq!(last, Err(Error::TableFull));
    assert_eq!(n - 1, 32_767);
    // Destruction : chaque poignée vidée, chaque case libre à nouveau.
    k.sys_object_destroy(&root, e).unwrap();
    assert!(k.sys_endpoint_create(&root).is_ok());
}

#[test]
fn random_handle_operations_keep_every_list_consistent() {
    // Défaut de 0.4.0 : tous les genres d'objets (`Endpoint`,
    // `Process`, `Memory` anonyme, fenêtre, tirée de l'arène, `Interrupt`),
    // des droits tirés parmi ceux de la source, projections, retraits et
    // protections, copies entre tables, processus morts appelants et
    // destinations.
    // Chaque graine tourne à plat puis avec les tables isolées (défaut de
    // 0.4.18 : un retrait laissait dans la vue utilisateur une entrée de
    // racine vers une table rendue).
    let seeds: u64 = if cfg!(miri) { 1 } else { 8 };
    for (seed, view) in (1..=seeds).flat_map(|s| [(s, None), (s, Some(COMMON_TREE))]) {
        let mut k = kernel_with_arena_view(1024, view);
        k.install_interrupt_root(33, 60, 0).unwrap();
        let root = k.root();
        let start = (k.account(&root), k.machine.free_frames());
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        // Chaque processus créé reste tenu par sa référence (comme par son
        // fil au jalon 1.5) : vivant ou mort, il reste appelant et
        // destination.
        let mut procs = Vec::from([k.root()]);
        let mut last_memory = Vec::from([0]);
        let mut owned: Vec<u64> = Vec::new();
        let mut seen = [0u32; 12];
        // Fautes de page, tirées à part (la suite des opérations reste).
        let mut faults = (Rng(seed ^ 0xFA17), 0u32);
        let steps = if cfg!(miri) { 60 } else { 1500 };
        for step in 0..steps {
            let i = rng.next() as usize % procs.len();
            let p = &procs[i];
            let mut born = None;
            let handle = |k: &Kernel<TestMachine>, rng: &mut Rng| {
                let top = k.r(p.0 + P_NEXT_INDEX).max(1);
                let any = 1 + rng.next() % top;
                match k.slot_of(p.0, any) {
                    Some(s) => (k.r(s + S_GEN) & 0xFFFF_FFFF) << 15 | any,
                    None => any,
                }
            };
            let any = handle(&k, &mut rng);
            // Droits tirés parmi ceux de la source : la plupart des copies
            // sont permises, et chaque refus est une vraie règle.
            let rights = match k.lookup(p, any) {
                Ok(c) => u64::from(c.rights.bits()) & rng.next(),
                Err(_) => rng.next() & 0x3FF,
            };
            let va = VA + (rng.next() % 48) * PAGE + (rng.next() % 3) * (1 << 30);
            let pages = 1 + rng.next() % 4;
            let access = R | (rng.next() & W);
            let mut op = (rng.next() % 12) as usize;
            // Les capacités de départ de la racine restent (sinon plus
            // aucun vecteur ni plage de l'arène après quelques pas).
            if i == 0 && any & 0x7FFF <= LAST_BOOT_INDEX && (op == 2 || op == 3) {
                op = 0;
            }
            let ok = match op {
                0 => k.sys_endpoint_create(p).is_ok(),
                1 => k.sys_handle_duplicate(p, any, rights, 0, 0).is_ok(),
                2 => k.sys_handle_close(p, any).is_ok(),
                3 => k.sys_object_destroy(p, any).is_ok(),
                4 => {
                    let to = &procs[rng.next() as usize % procs.len()];
                    k.copy_handle(p, any, to, rights).is_ok()
                }
                5 => match k.sys_process_create(p, 24, 1, 0, 0) {
                    Ok(h) => {
                        born = Some(k.process_of(p, h).unwrap());
                        if i == 0 {
                            owned.push(h);
                        }
                        true
                    }
                    Err(_) => false,
                },
                6 => k
                    .sys_memory_create(p, 1 + rng.next() % 6, 0, 0)
                    .inspect(|&h| last_memory[i] = h)
                    .is_ok(),
                7 => {
                    let off = rng.next() % 4;
                    k.sys_memory_derive(p, any, off, pages, rights, rng.next() % 2)
                        .is_ok()
                }
                8 => {
                    let target = if rng.next().is_multiple_of(2) {
                        1
                    } else {
                        handle(&k, &mut rng)
                    };
                    // Une fois sur deux, essayer la dernière mémoire
                    // créée ici (qui peut avoir été fermée entre-temps).
                    // Une table riche en autres objets laisse sinon des
                    // graines sans aucune projection, ni faute servie.
                    let source = if step % 2 == 0 && last_memory[i] != 0 {
                        last_memory[i]
                    } else {
                        any
                    };
                    k.sys_memory_map(p, target, source, va, 0, pages, access)
                        .is_ok()
                }
                9 => {
                    let target = if rng.next().is_multiple_of(2) {
                        1
                    } else {
                        handle(&k, &mut rng)
                    };
                    k.sys_memory_unmap(p, target, va, 1 + rng.next() % 16)
                        .is_ok()
                }
                10 => {
                    // Le plus souvent sur une projection existante.
                    let n = k.map_count(p.0);
                    let (va, pages) = if n != 0 && !rng.next().is_multiple_of(4) {
                        let rec = k.map_at(p.0, rng.next() % n);
                        (k.r(rec + MAP_START), k.r(rec + MAP_PAGES))
                    } else {
                        (va, pages)
                    };
                    k.sys_memory_protect(p, 1, va, pages, access).is_ok()
                }
                // Faute de page (pages prises à la demande).
                _ => {
                    let (c, irq) = if rng.next().is_multiple_of(2) {
                        (&root, IRQ_ROOT)
                    } else {
                        (p, any)
                    };
                    k.sys_interrupt_create(c, irq, 0).is_ok()
                }
            };
            seen[op] += u32::from(ok);
            // Le noyau sert la liste de travail à chaque décision.
            k.reap(0, REAP_STEP);
            // Une faute de page, le plus souvent dans une projection.
            let n = k.map_count(p.0);
            let r = &mut faults.0;
            let at = if n != 0 && !r.next().is_multiple_of(4) {
                let rec = k.map_at(p.0, r.next() % n);
                k.r(rec + MAP_START) + r.next() % k.r(rec + MAP_PAGES) * PAGE
            } else {
                va
            };
            let want = R | (r.next() & (W | X));
            faults.1 += u32::from(k.user_fault(p, at, want).is_ok());
            if born.is_some() {
                last_memory.push(0);
            }
            procs.extend(born);
            // Sous Miri, qui y cherche les comportements indéfinis, les
            // invariants sont vérifiés tous les dix pas et au dernier (le
            // contrôle domine la durée) ; sur l'hôte, à chaque pas.
            if !cfg!(miri) || step % 10 == 9 {
                check(&k, &procs.iter().collect::<Vec<_>>());
            }
        }
        // Chaque sorte d'opération a réussi au moins une fois (sur l'hôte :
        // sous Miri, trop peu de pas pour cela ; Miri y cherche les
        // comportements indéfinis).
        assert!(
            cfg!(miri) || seen.iter().all(|&n| n > 0) && faults.1 > 0,
            "graine {seed} : {seen:?}, {} fautes servies",
            faults.1
        );
        // Tout fermer : la racine retrouve son compte et les trames.
        for h in owned {
            let _ = k.sys_object_destroy(&root, h);
        }
        for index in LAST_BOOT_INDEX + 1..k.r(root.0 + P_NEXT_INDEX) {
            let slot = k.slot_of(root.0, index).unwrap();
            if k.r(slot + S_OBJECT) != 0 {
                k.remove_slot(slot);
            }
        }
        k.drain();
        for q in procs {
            k.put(q);
        }
        // Les projections de la racine dans son propre espace.
        let _ = k.sys_memory_unmap(&root, 1, VA, 512);
        for g in 1..3 {
            let _ = k.sys_memory_unmap(&root, 1, VA + g * (1 << 30), 512);
        }
        settle(&mut k);
        let a = k.account(&root);
        assert_eq!(
            (a.reserved, k.machine.free_frames() as u64 + a.used),
            (start.0.reserved, start.1 as u64 + start.0.used)
        );
    }
}

// ---- Mémoire (jalon 1.4, tâche 4) ----

const READ: u64 = Rights::READ.bits() as u64;
const WRITE: u64 = Rights::WRITE.bits() as u64;
const MAP: u64 = Rights::MAP.bits() as u64;
const DMA: u64 = Rights::DMA.bits() as u64;
const ARENA: u64 = 0x100_0000;
const ARENA_PAGES: u64 = 4096;

/// Noyau avec une arène DMA déclarée à l'indice 3 de la racine.
fn kernel_with_arena(frames: usize) -> Kernel<TestMachine> {
    kernel_with_arena_view(frames, None)
}

fn kernel_with_arena_view(frames: usize, view: Option<u64>) -> Kernel<TestMachine> {
    let mut k = kernel_with_view(frames, view);
    k.machine.add_ram(ARENA, ARENA + ARENA_PAGES * PAGE);
    k.install_arena(ARENA, ARENA_PAGES).unwrap();
    k
}

/// Défaut de 0.4.0 : un processus meurt alors que ses tables et
/// une mémoire qu'il projetait reviennent à l'allocateur. Son espace doit
/// être retiré (aucune traduction en cache nulle part) avant la première
/// trame rendue, table ou page projetée.
#[test]
fn a_dying_space_is_retired_before_any_of_its_frames_returns() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    k.sys_memory_map(&root, child, m, VA, 0, 4, R | W).unwrap();
    touch(&mut k, &cp, VA, 4, R | W);
    k.sys_handle_close(&root, m).unwrap();
    let space = k.r(cp.0 + P_ASPACE);
    let frames: Vec<u64> = (0..4)
        .map(|i| k.translate(&cp, VA + i * PAGE).unwrap() & PTE_ADDRESS)
        .collect();
    k.machine.events.clear();
    k.sys_object_destroy(&root, child).unwrap();
    settle(&mut k);
    let ev = &k.machine.events;
    let retired = ev.iter().position(|&e| e == Event::Retire(space));
    let first_free = ev.iter().position(|e| matches!(e, Event::Free(_)));
    assert!(retired.is_some(), "espace jamais retiré : {ev:?}");
    assert!(
        retired < first_free,
        "trame rendue avant le retrait : {ev:?}"
    );
    for f in frames {
        assert!(ev.contains(&Event::Free(f)), "page projetée {f:#x} rendue");
    }
    assert!(ev.contains(&Event::Free(space)));
}

/// Défaut de 0.4.0 : une plage de l'arène dérivée pour un premier
/// pilote, écrite, rendue, puis dérivée pour un second : le second ne doit
/// rien voir du premier.
#[test]
fn an_arena_range_is_zeroed_before_it_is_given_again() {
    let mut k = kernel_with_arena(64);
    let root = k.root();
    let arena = u64::from(basalte_abi::INIT_DMA_ARENA);
    let rw = READ | WRITE | MAP | DMA;
    let a = k.sys_memory_derive(&root, arena, 10, 2, rw, 0).unwrap();
    for i in 0..2 * PAGE / 8 {
        k.machine
            .write(ARENA + 10 * PAGE + 8 * i, 0xA5A5_A5A5_A5A5_A5A5);
    }
    k.sys_handle_close(&root, a).unwrap();
    let _b = k.sys_memory_derive(&root, arena, 10, 2, rw, 0).unwrap();
    for i in 0..2 * PAGE / 8 {
        assert_eq!(k.machine.read(ARENA + 10 * PAGE + 8 * i), 0, "mot {i}");
    }
}

#[test]
fn memory_create_charges_pages_and_nodes_up_front_and_refunds_them() {
    let mut k = kernel(1024);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let used = k.account(&root).used;
    // 600 pages : 600 + 3 nœuds promis, plus une page de slab.
    let m = k.sys_memory_create(&root, 600, 0, 0).unwrap();
    assert_eq!(k.account(&root).used, used + 600 + 3 + 1);
    // Rien n'est pris tant que rien n'est touché.
    assert_eq!(k.machine.free_frames(), start.1 - 1);
    let (word, size, _) = k.sys_handle_info(&root, m, 0).unwrap();
    assert_eq!((word & 0xFF, size), (ObjectType::Memory as u64, 600 * PAGE));
    let cap = k.lookup(&root, m).unwrap();
    assert_eq!(cap.rights, Rights::for_creator(ObjectType::Memory));
    // Pages prises (comme le fera la faute de page), puis tout rendu.
    for i in [0, 599, 300] {
        k.back_frame(cap.object, i).unwrap();
    }
    k.sys_handle_close(&root, m).unwrap();
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

#[test]
fn memory_create_refuses_bad_sizes_flags_and_a_foreign_account_without_manage() {
    let mut k = kernel(256);
    let root = k.root();
    assert_eq!(
        k.sys_memory_create(&root, 0, 0, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_create(&root, (1 << 24) + 1, 0, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_create(&root, 1, 1, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_create(&root, 1 << 24, 0, 0),
        Err(Error::QuotaExceeded)
    );
    let child = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    // Payée par l'enfant, sur désignation de la racine (`MANAGE`).
    let m = k.sys_memory_create(&root, 4, 0, child).unwrap();
    assert_eq!(k.account(&cp).used, MIN_PROCESS_QUOTA + 4 + 1 + 1);
    k.sys_handle_close(&root, m).unwrap();
    settle(&mut k);
    assert_eq!(k.account(&cp).used, MIN_PROCESS_QUOTA);
    // Sans `MANAGE` sur le compte désigné : refusé.
    let weak = k
        .sys_handle_duplicate(&root, child, DUP | READ, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_create(&root, 4, 0, weak),
        Err(Error::AccessDenied)
    );
    // Le compte désigné doit être un processus.
    let e = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(k.sys_memory_create(&root, 4, 0, e), Err(Error::WrongType));
}

#[test]
fn the_quota_of_a_process_is_exhausted_by_memory_create() {
    let mut k = kernel(512);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let mut made = 0;
    loop {
        match k.sys_memory_create(&cp, 8, 0, 0) {
            Ok(_) => made += 1,
            Err(e) => {
                assert_eq!(e, Error::QuotaExceeded);
                break;
            }
        }
    }
    assert!(made >= 5);
    let a = k.account(&cp);
    assert!(a.free() < 8 + 1 + 1);
}

#[test]
fn a_page_index_is_clamped_against_the_source_length_before_the_tree_walk() {
    // Spectre v1 (relecture du jalon 1.5, I6) : l'indice d'une page est
    // masqué contre la longueur de la source avant de descendre l'arbre
    // des trames, pour une mémoire comme pour une fenêtre.
    let mut k = kernel(256);
    let root = k.root();
    let m = k.sys_memory_create(&root, 16, 0, 0).unwrap();
    k.machine.clamps.borrow_mut().clear();
    k.back_page(&root, m, 3).unwrap();
    assert!(k.machine.clamps.borrow().contains(&(3, 16)));
    let w = k
        .sys_memory_derive(&root, m, 4, 4, READ | MAP | DUP, 0)
        .unwrap();
    k.machine.clamps.borrow_mut().clear();
    k.back_page(&root, w, 1).unwrap();
    assert!(k.machine.clamps.borrow().contains(&(5, 16)));
    assert_eq!(k.back_page(&root, m, 16), Err(Error::InvalidArgument));
}

#[test]
#[should_panic(expected = "kpti: kernel page visible in the user view")]
fn a_process_whose_user_view_shows_a_kernel_entry_is_refused_by_a_panic() {
    // Relecture du jalon 1.5, I8 : la vue utilisateur d'un processus neuf
    // est contrôlée à sa création ; une paire salie (bogue de l'allocateur)
    // arrête le noyau au lieu d'exposer une entrée du noyau.
    let mut k = kernel_with_view(256, Some(COMMON_TREE));
    k.machine.dirty_pair = Some(0xBAD | 1);
    let root = k.root();
    let _ = k.sys_process_create(&root, 64, 1, 0, 0);
}

#[test]
fn a_window_shares_the_frames_of_its_source_and_keeps_it_alive() {
    let mut k = kernel(256);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let m = k.sys_memory_create(&root, 16, 0, 0).unwrap();
    let src = k.lookup(&root, m).unwrap().object;
    let f = k.back_frame(src, 5).unwrap();
    let w = k
        .sys_memory_derive(&root, m, 4, 4, READ | MAP | DUP, 0)
        .unwrap();
    let wo = k.lookup(&root, w).unwrap().object;
    assert_eq!(k.back_frame(wo, 1).unwrap(), f, "page 5 de la source");
    // Fenêtre d'une fenêtre : rapportée à la source.
    let ww = k.sys_memory_derive(&root, w, 1, 2, READ, 0).unwrap();
    let wwo = k.lookup(&root, ww).unwrap().object;
    assert_eq!(k.back_frame(wwo, 0).unwrap(), f);
    assert_eq!(k.sys_handle_info(&root, ww, 0).unwrap().1, 2 * PAGE);
    // La source fermée vit tant qu'une fenêtre la tient.
    k.sys_handle_close(&root, m).unwrap();
    assert_eq!(k.back_frame(wwo, 0).unwrap(), f);
    k.sys_handle_close(&root, w).unwrap();
    k.sys_handle_close(&root, ww).unwrap();
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

#[test]
fn memory_derive_checks_range_rights_and_cache() {
    let mut k = kernel(256);
    let root = k.root();
    let m = k.sys_memory_create(&root, 16, 0, 0).unwrap();
    assert_eq!(
        k.sys_memory_derive(&root, m, 15, 2, READ, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_derive(&root, m, 0, 0, READ, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_memory_derive(&root, m, u64::MAX, 2, READ, 0),
        Err(Error::InvalidArgument)
    );
    // `WC` hors d'une mémoire de périphérique.
    assert_eq!(
        k.sys_memory_derive(&root, m, 0, 1, READ, 1),
        Err(Error::InvalidArgument)
    );
    // Droits : jamais plus que la source ; `DMA` jamais ajouté.
    let ro = k.sys_memory_derive(&root, m, 0, 4, READ | DUP, 0).unwrap();
    assert_eq!(
        k.sys_memory_derive(&root, ro, 0, 1, READ | WRITE, 0),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_memory_derive(&root, m, 0, 1, READ | DMA, 0),
        Err(Error::AccessDenied)
    );
    // Sans `DUPLICATE` : refusé.
    let bare = k.sys_memory_derive(&root, m, 0, 4, READ, 0).unwrap();
    assert_eq!(
        k.sys_memory_derive(&root, bare, 0, 1, READ, 0),
        Err(Error::AccessDenied)
    );
    // Pas une `Memory` : `WrongType`.
    let e = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(
        k.sys_memory_derive(&root, e, 0, 1, 0, 0),
        Err(Error::WrongType)
    );
}

#[test]
fn the_arena_keeps_dma_only_when_asked_and_present_and_memory_physical_requires_it() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let arena = u64::from(basalte_abi::INIT_DMA_ARENA);
    let cap = k.lookup(&root, arena).unwrap();
    assert!(cap.rights.contains(Rights::DMA));
    assert!(!cap.rights.contains(Rights::EXECUTE));
    assert_eq!(k.sys_memory_physical(&root, arena), Ok(ARENA));
    // Dérivée avec `DMA` : adresse décalée.
    let d = k
        .sys_memory_derive(&root, arena, 16, 8, READ | WRITE | DMA | DUP, 0)
        .unwrap();
    assert_eq!(k.sys_memory_physical(&root, d), Ok(ARENA + 16 * PAGE));
    // Dérivée sans `DMA` : `memory_physical` refusé, et `DMA` ne revient
    // jamais par une dérivation suivante.
    let plain = k.sys_memory_derive(&root, d, 0, 4, READ | DUP, 0).unwrap();
    assert_eq!(
        k.sys_memory_physical(&root, plain),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_memory_derive(&root, plain, 0, 1, READ | DMA, 0),
        Err(Error::AccessDenied)
    );
    // Une mémoire anonyme n'a jamais `DMA`.
    let m = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    assert_eq!(k.sys_memory_physical(&root, m), Err(Error::AccessDenied));
    // L'arène, posée par le noyau, ne se détruit pas (0.36.0).
    assert_eq!(k.sys_object_destroy(&root, arena), Err(Error::AccessDenied));
    assert_eq!(k.sys_memory_physical(&root, d), Ok(ARENA + 16 * PAGE));
}

/// Suite aléatoire de dérivations : aucun ensemble de droits ne grandit,
/// `DMA` n'apparaît jamais là où la source ne l'avait pas.
#[test]
fn no_sequence_of_derivations_adds_a_right_or_dma() {
    let mut k = kernel_with_arena(512);
    let root = k.root();
    let mut rng = Rng(0xD1A);
    let m = k.sys_memory_create(&root, 64, 0, 0).unwrap();
    let mut handles = Vec::from([m, u64::from(basalte_abi::INIT_DMA_ARENA)]);
    let rounds = if cfg!(miri) { 40 } else { 400 };
    for _ in 0..rounds {
        let h = handles[rng.next() as usize % handles.len()];
        let src = k.lookup(&root, h).unwrap();
        let pages = k.sys_handle_info(&root, h, 0).unwrap().1 / PAGE;
        let off = rng.next() % pages;
        let n = 1 + rng.next() % (pages - off);
        if let Ok(new) = k.sys_memory_derive(&root, h, off, n, rng.next() & 0x3FF, 0) {
            let got = k.lookup(&root, new).unwrap().rights;
            assert!(got.is_subset_of(src.rights));
            handles.push(new);
        }
    }
}

// ---- Espaces d'adressage (jalon 1.4, tâche 5) ----

const R: u64 = basalte_abi::ACCESS_READ;
const W: u64 = basalte_abi::ACCESS_WRITE;
const X: u64 = basalte_abi::ACCESS_EXECUTE;
const VA: u64 = 0x40_0000;

#[test]
fn a_process_gets_its_own_root_with_the_kernel_upper_half_and_an_empty_lower_half() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let aspace = k.r(cp.0 + P_ASPACE);
    assert_ne!(aspace, 0);
    assert_ne!(aspace, k.r(root.0 + P_ASPACE));
    assert_eq!(k.r(aspace + 8 * 256), KERNEL_ENTRY_256);
    assert_eq!(k.r(aspace + 8 * 511), KERNEL_ENTRY_511);
    assert!((0..256).all(|i| k.r(aspace + 8 * i) == 0));
    // Répertoire, première page de poignées, racine : 3 pages au compte.
    assert_eq!(k.account(&cp).used, MIN_PROCESS_QUOTA);
    assert_eq!(
        k.sys_process_create(&root, MIN_PROCESS_QUOTA, 1, 0, 0)
            .map(|_| ()),
        Ok(())
    );
}

#[test]
fn memory_map_puts_the_frames_of_a_memory_in_the_tables_of_the_process() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let mo = k.lookup(&root, m).unwrap().object;
    let used = k.account(&cp).used;
    k.sys_memory_map(&root, child, m, VA, 1, 3, R | W).unwrap();
    // Une page de slab pour la projection, une page de la table des
    // projections, et les tables de niveaux 3, 2 et 1, prises à la
    // projection (0.35.0) ; les pages viennent à la faute, sans table.
    assert_eq!(k.account(&cp).used, used + 3 + 1 + 1);
    assert_eq!(k.translate(&cp, VA), None);
    touch(&mut k, &cp, VA, 3, R | W);
    assert_eq!(k.account(&cp).used, used + 3 + 1 + 1);
    for i in 0..3 {
        let e = k.translate(&cp, VA + i * PAGE).unwrap();
        assert_eq!(e & PTE_ADDRESS, k.back_frame(mo, 1 + i).unwrap());
        assert_eq!(e & 0b111, 0b111, "présente, inscriptible, utilisateur");
        assert_ne!(e & (1 << 63), 0, "jamais exécutable");
    }
    assert_eq!(k.translate(&cp, VA + 3 * PAGE), None);
    assert_eq!(k.translate(&cp, VA - PAGE), None);
    // En lecture seule : pas de bit d'écriture.
    k.sys_memory_map(&root, child, m, VA + 16 * PAGE, 0, 1, R)
        .unwrap();
    touch(&mut k, &cp, VA + 16 * PAGE, 1, R);
    assert_eq!(k.translate(&cp, VA + 16 * PAGE).unwrap() & 2, 0);
}

#[test]
fn memory_map_checks_rights_access_range_and_overlap_before_any_change() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let ro = k.sys_memory_derive(&root, m, 0, 4, READ | MAP, 0).unwrap();
    let nomap = k
        .sys_memory_derive(&root, m, 0, 4, READ | WRITE, 0)
        .unwrap();
    let weak_child = k
        .sys_handle_duplicate(&root, child, DUP | READ, 0, 0)
        .unwrap();
    let e = k.sys_endpoint_create(&root).unwrap();
    let map = |k: &mut Kernel<TestMachine>, p, mem, va, off, n, acc| {
        k.sys_memory_map(&root, p, mem, va, off, n, acc)
    };
    let cp = k.process_of(&root, child).unwrap();
    let before = (k.account(&cp), k.machine.free_frames());
    assert_eq!(
        map(&mut k, child, ro, VA, 0, 1, R | W),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        map(&mut k, child, nomap, VA, 0, 1, R),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        map(&mut k, weak_child, m, VA, 0, 1, R),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        map(&mut k, child, m, VA, 0, 1, W),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        map(&mut k, child, m, VA, 0, 1, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        map(&mut k, child, m, VA + 1, 0, 1, R),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        map(&mut k, child, m, 0, 0, 1, R),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        map(&mut k, child, m, basalte_abi::USER_END - PAGE, 0, 2, R),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        map(&mut k, child, m, VA, 3, 2, R),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        map(&mut k, child, m, VA, u64::MAX, 2, R),
        Err(Error::InvalidArgument)
    );
    assert_eq!(map(&mut k, e, m, VA, 0, 1, R), Err(Error::WrongType));
    assert_eq!(map(&mut k, child, e, VA, 0, 1, R), Err(Error::WrongType));
    assert_eq!((k.account(&cp), k.machine.free_frames()), before);
    map(&mut k, child, m, VA, 0, 2, R).unwrap();
    // Chevauchement, même d'une page : `Busy`.
    assert_eq!(map(&mut k, child, m, VA + PAGE, 0, 2, R), Err(Error::Busy));
    assert_eq!(map(&mut k, child, m, VA - PAGE, 0, 2, R), Err(Error::Busy));
    map(&mut k, child, m, VA + 2 * PAGE, 0, 2, R).unwrap();
}

/// N9 : détruire une `Memory` vide ses poignées, pas les projections ; ses
/// trames reviennent au dernier retrait.
#[test]
fn a_destroyed_memory_stays_mapped_and_its_frames_come_back_at_the_last_unmap() {
    let mut k = kernel(256);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let m = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    k.sys_memory_map(&root, child, m, VA, 0, 2, R | W).unwrap();
    k.sys_memory_map(&root, child, m, VA + 8 * PAGE, 1, 1, R)
        .unwrap();
    touch(&mut k, &cp, VA, 2, R | W);
    touch(&mut k, &cp, VA + 8 * PAGE, 1, R);
    let frame = k.translate(&cp, VA + PAGE).unwrap() & PTE_ADDRESS;
    k.machine.write(frame, 0x5117);
    k.sys_object_destroy(&root, m).unwrap();
    assert_eq!(k.lookup(&root, m).map(|_| ()), Err(Error::InvalidHandle));
    // La projection est encore là, la trame aussi.
    assert_eq!(k.translate(&cp, VA + PAGE).unwrap() & PTE_ADDRESS, frame);
    assert_eq!(k.machine.read(frame), 0x5117);
    let free = k.machine.free_frames();
    k.sys_memory_unmap(&root, child, VA, 2).unwrap();
    assert_eq!(k.translate(&cp, VA), None);
    assert_eq!(
        k.machine.free_frames(),
        free,
        "une projection la tient encore"
    );
    k.sys_memory_unmap(&root, child, VA + 8 * PAGE, 1).unwrap();
    // Deux pages, leur nœud, la page de slab de l'objet `Memory` (racine),
    // celle de la dernière projection (enfant), la page de sa table des
    // projections, et les trois tables devenues vides (niveaux 3, 2 et 1).
    settle(&mut k);
    assert_eq!(k.machine.free_frames(), free + 2 + 1 + 1 + 1 + 1 + 3);
    assert!(
        k.machine
            .flushed
            .contains(&(k.r(cp.0 + P_ASPACE), VA + 8 * PAGE))
    );
    k.put(cp);
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

#[test]
fn memory_unmap_cuts_projections_at_its_bounds_and_ignores_holes() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    k.sys_memory_map(&root, child, m, VA, 0, 4, R).unwrap();
    k.sys_memory_map(&root, child, m, VA + 8 * PAGE, 0, 1, R)
        .unwrap();
    touch(&mut k, &cp, VA, 4, R);
    touch(&mut k, &cp, VA + 8 * PAGE, 1, R);
    // Une projection coupée par une borne (0.4.45) : coupée en deux, seule
    // la partie dans la plage part ; les autres pages gardent leur trame.
    let frame = k.translate(&cp, VA + PAGE);
    assert_eq!(k.sys_memory_unmap(&root, child, VA + 2 * PAGE, 1), Ok(1));
    assert!(k.translate(&cp, VA + 2 * PAGE).is_none());
    assert_eq!(k.translate(&cp, VA + PAGE), frame);
    assert!(k.translate(&cp, VA + 3 * PAGE).is_some());
    assert_eq!(k.map_count(cp.0), 3);
    assert_eq!(k.sys_memory_unmap(&root, child, VA + 3 * PAGE, 2), Ok(2));
    assert_eq!(k.map_count(cp.0), 2);
    // Rendue, la page se reprojette et prolonge la projection d'avant.
    k.sys_memory_map(&root, child, m, VA + 2 * PAGE, 2, 2, R)
        .unwrap();
    assert_eq!(k.map_count(cp.0), 2);
    check(&k, &[&root, &cp]);
    assert!(k.translate(&cp, VA).is_some());
    assert!(k.translate(&cp, VA + 8 * PAGE).is_some());
    // Une plage qui couvre les deux et les trous entre : tout part.
    k.sys_memory_unmap(&root, child, VA - PAGE, 16).unwrap();
    assert!((0..16).all(|i| k.translate(&cp, VA + i * PAGE).is_none()));
    assert_eq!(
        k.sys_memory_unmap(&root, child, VA, 0),
        Err(Error::InvalidArgument)
    );
    let weak = k
        .sys_handle_duplicate(&root, child, DUP | READ, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_memory_unmap(&root, weak, VA, 1),
        Err(Error::AccessDenied)
    );
}

#[test]
fn memory_protect_never_goes_beyond_the_rights_of_the_projection() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let ro = k.sys_memory_derive(&root, m, 0, 4, READ | MAP, 0).unwrap();
    k.sys_memory_map(&root, child, m, VA, 0, 4, R | W).unwrap();
    k.sys_memory_map(&root, child, ro, VA + 4 * PAGE, 0, 4, R)
        .unwrap();
    touch(&mut k, &cp, VA, 4, R | W);
    touch(&mut k, &cp, VA + 4 * PAGE, 4, R);
    let aspace = k.r(cp.0 + P_ASPACE);
    // Retirer l'écriture : bit effacé, TLB invalidée.
    k.sys_memory_protect(&root, child, VA + PAGE, 2, R).unwrap();
    assert_eq!(k.translate(&cp, VA + PAGE).unwrap() & 2, 0);
    assert_ne!(k.translate(&cp, VA).unwrap() & 2, 0);
    assert!(k.machine.flushed.contains(&(aspace, VA + 2 * PAGE)));
    // La rendre : permis, la projection la portait.
    k.sys_memory_protect(&root, child, VA + PAGE, 2, R | W)
        .unwrap();
    assert_ne!(k.translate(&cp, VA + 2 * PAGE).unwrap() & 2, 0);
    // Au-delà des droits de la projection en lecture seule : refusé, même
    // à cheval, et rien n'a changé.
    assert_eq!(
        k.sys_memory_protect(&root, child, VA + 3 * PAGE, 2, R | W),
        Err(Error::AccessDenied)
    );
    assert_ne!(k.translate(&cp, VA + 3 * PAGE).unwrap() & 2, 0);
    // Page non projetée dans la plage : refusé.
    assert_eq!(
        k.sys_memory_protect(&root, child, VA + 7 * PAGE, 2, R),
        Err(Error::InvalidArgument)
    );
    // Exécutable sur place alors que la source a une projection
    // inscriptible (celle-ci) : refusé, le sceau attend un compte nul.
    assert_eq!(
        k.sys_memory_protect(&root, child, VA, 1, R | X),
        Err(Error::Busy)
    );
    check(&k, &[&root, &cp]);
}

#[test]
fn a_projection_that_runs_out_of_quota_leaves_nothing_behind() {
    let mut k = kernel(256);
    let root = k.root();
    // Base (3), slab de la projection (1), tables de niveaux 3, 2 et une
    // de niveau 1 : la seconde table de niveau 1 n'a plus de place.
    // Processus, page de slab, page de la table des projections, tables.
    let child = k.sys_process_create(&root, 3 + 1 + 1 + 3, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    // Une mémoire sans arbre est projetée tout de suite.
    let m = hand_memory(&mut k, Kind::Arena, ARENA, 2);
    let mo = k.lookup(&root, m).unwrap().object;
    let across = 0x20_0000 - PAGE;
    assert_eq!(
        k.sys_memory_map(&root, child, m, across, 0, 2, R),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(k.translate(&cp, across), None);
    assert_eq!(k.r(mo + REFS), 0);
    // Une page seule tient.
    k.sys_memory_map(&root, child, m, across, 0, 1, R).unwrap();
    k.sys_memory_unmap(&root, child, across, 1).unwrap();
    // Une mémoire anonyme prend ses tables à la projection (0.35.0) : la
    // seconde table de niveau 1 n'a pas de place, rien n'est projeté ni
    // gardé (avant, la projection réussissait et la faute de la seconde
    // page tuait le processus).
    let a = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    let ao = k.lookup(&root, a).unwrap().object;
    let used = k.account(&cp).used;
    assert_eq!(
        k.sys_memory_map(&root, child, a, across, 0, 2, R),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(k.account(&cp).used, used);
    assert_eq!(k.r(ao + REFS), 0);
    // Une page seule tient, et sa faute ne prend rien de plus.
    k.sys_memory_map(&root, child, a, across, 0, 1, R).unwrap();
    let used = k.account(&cp).used;
    k.user_fault(&cp, across, R).unwrap();
    assert_eq!(k.account(&cp).used, used);
    check(&k, &[&root, &cp]);
}

#[test]
fn a_dying_process_returns_its_tables_and_projections() {
    let mut k = kernel(512);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    // Mémoire payée par l'enfant, projetée chez lui en deux endroits
    // éloignés (deux jeux de tables), puis toutes les poignées fermées.
    let m = k.sys_memory_create(&root, 8, 0, child).unwrap();
    k.sys_memory_map(&root, child, m, VA, 0, 8, R | W).unwrap();
    k.sys_memory_map(&root, child, m, 0x7F00_0000_0000, 2, 2, R)
        .unwrap();
    k.sys_handle_close(&root, m).unwrap();
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

#[test]
fn process_status_reports_the_state_and_the_pages_of_the_account() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 40, 1, 0, 0).unwrap();
    let s = k.sys_process_status(&root, child).unwrap();
    assert_eq!(s.state, basalte_abi::PROCESS_CREATED);
    assert_eq!((s.used, s.limit), (MIN_PROCESS_QUOTA, 40));
    assert_eq!((s.code, s.cpu_cycles, s.budget_waits), (0, 0, 0));
    assert_eq!(s.fault_rip, 0);
    let _ = k.sys_memory_create(&root, 4, 0, child).unwrap();
    assert_eq!(
        k.sys_process_status(&root, child).unwrap().used,
        MIN_PROCESS_QUOTA + 4 + 1 + 1
    );
    let blind = k
        .sys_handle_duplicate(&root, child, DUP | MAP, 0, 0)
        .unwrap();
    assert_eq!(k.sys_process_status(&root, blind), Err(Error::AccessDenied));
    let e = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(k.sys_process_status(&root, e), Err(Error::WrongType));
}

/// 0.37.0 (demande de Pyrite) : `process_status` dit aussi les pages
/// réservées aux enfants ; débitées, réservées et libres font la limite.
#[test]
fn process_status_reports_the_pages_reserved_for_the_children() {
    const ME: u64 = basalte_abi::INIT_SELF as u64;
    let mut k = kernel(256);
    let root = k.root();
    let parent = k.sys_process_create(&root, 100, 1, 0, 0).unwrap();
    assert_eq!(k.sys_process_status(&root, parent).unwrap().reserved, 0);
    let before = k.sys_process_status(&root, ME).unwrap();
    let child = k.sys_process_create(&root, 40, 1, 0, 0).unwrap();
    let after = k.sys_process_status(&root, ME).unwrap();
    assert_eq!(after.reserved, before.reserved + 40);
    assert_eq!((after.used, after.limit), (before.used, before.limit));
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    assert_eq!(k.sys_process_status(&root, ME).unwrap(), before);
}

// ---- Racine des périphériques et interruptions (jalon 1.4, tâche 6) ----

const DEVICE_ROOT: u64 = basalte_abi::INIT_DEVICE_ROOT as u64;
const IRQ_ROOT: u64 = basalte_abi::INIT_INTERRUPT_ROOT as u64;
const MMIO: u64 = 0xFEBC_0000;

/// Noyau avec une racine des périphériques de 40 bits : mémoire vive à
/// `[0x10_0000, 0x800_0000)`, page de l'APIC local exclue.
fn kernel_with_devices(frames: usize) -> Kernel<TestMachine> {
    let mut k = kernel(frames);
    k.install_device_root(40, [(0x10_0000, 0x800_0000), (0xFEE0_0000, 0xFEE0_1000)])
        .unwrap();
    k
}

#[test]
fn the_device_root_covers_the_physical_space_and_only_derives_and_delegates() {
    let mut k = kernel_with_devices(256);
    let root = k.root();
    let cap = k.lookup(&root, DEVICE_ROOT).unwrap();
    assert_eq!(cap.otype, ObjectType::Memory);
    assert_eq!(
        cap.rights,
        Rights::DUPLICATE | Rights::TRANSFER | Rights::MANAGE
    );
    // Ses dérivées reçoivent ce qu'il faut pour être projetées, jamais
    // `EXECUTE` ni `DMA`.
    let d = k
        .sys_memory_derive(
            &root,
            DEVICE_ROOT,
            MMIO / PAGE,
            1,
            READ | WRITE | MAP | DUP,
            0,
        )
        .unwrap();
    assert_eq!(
        k.lookup(&root, d).unwrap().rights,
        Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE
    );
    for extra in [Rights::EXECUTE, Rights::DMA] {
        assert_eq!(
            k.sys_memory_derive(
                &root,
                DEVICE_ROOT,
                MMIO / PAGE,
                1,
                READ | u64::from(extra.bits()),
                0
            ),
            Err(Error::AccessDenied),
            "{extra:?}"
        );
    }
    // Une dérivée de dérivée suit la règle ordinaire : jamais plus.
    assert_eq!(
        k.sys_memory_derive(&root, d, 0, 1, READ | MANAGE_BITS, 0),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.sys_handle_info(&root, DEVICE_ROOT, 0).unwrap().1, 1 << 40);
    assert_eq!(
        k.sys_memory_physical(&root, DEVICE_ROOT),
        Err(Error::AccessDenied)
    );
    // Posée par le noyau, elle ne se détruit pas (0.36.0).
    let dup = k
        .sys_handle_duplicate(&root, DEVICE_ROOT, DUP, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_object_destroy(&root, DEVICE_ROOT),
        Err(Error::AccessDenied)
    );
    assert!(k.lookup(&root, dup).is_ok());
}

/// L'attaque relevée sur 0.4.0 : la racine des périphériques projetée
/// telle quelle sur une trame du noyau (ici la racine de ses tables), en
/// lecture et écriture.
#[test]
fn the_device_root_itself_is_never_mapped_onto_a_kernel_frame() {
    let mut k = kernel_with_devices(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let kernel_frame = k.kernel_root;
    assert_eq!(
        k.sys_memory_map(&root, me, DEVICE_ROOT, VA, kernel_frame / PAGE, 1, R | W),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_memory_map(&root, me, DEVICE_ROOT, VA, MMIO / PAGE, 1, R),
        Err(Error::AccessDenied),
        "même hors des exclusions, la racine ne se projette pas"
    );
    assert_eq!(k.translate(&root, VA), None);
}

/// Défense en profondeur : une `Memory` de périphérique posée sur une plage
/// exclue par un chemin qui aurait oublié les exclusions n'atteint pas une
/// table de pages pour autant.
#[test]
fn a_device_memory_over_an_excluded_range_is_never_mapped() {
    let mut k = kernel_with_devices(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    // `[0xFD000, 0x101000)` : trois pages hors de la mémoire vive, puis la
    // première trame simulée (la racine des tables du noyau).
    let obj = k
        .new_object(root.0, M_SIZE, ObjectType::Memory, Kind::Device as u64)
        .unwrap();
    k.w(obj + M_PAGES, 4);
    k.w(obj + M_BASE, 0xF_D000);
    k.w(obj + M_CACHE, Cache::Uncached as u64);
    let h = u64::from(
        k.insert(
            root.0,
            obj,
            ObjectType::Memory,
            Rights::READ | Rights::WRITE | Rights::MAP,
            0,
        )
        .unwrap()
        .raw(),
    );
    assert_eq!(
        k.sys_memory_map(&root, me, h, VA, 0, 4, R | W),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.translate(&root, VA), None);
    // Les pages hors exclusion, elles, se projettent.
    k.sys_memory_map(&root, me, h, VA, 0, 3, R | W).unwrap();
    assert_eq!(
        k.translate(&root, VA + 2 * PAGE).unwrap() & PTE_ADDRESS,
        0xF_F000
    );
}

/// Suite aléatoire de dérivations, projections, protections et retraits
/// sur la racine des périphériques et ses dérivées, dans deux espaces :
/// aucune trame atteinte par une table de pages n'est jamais dans une plage
/// exclue.
#[test]
fn no_sequence_of_device_operations_reaches_an_excluded_frame() {
    let mut k = kernel_with_devices(512);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let child = k.sys_process_create(&root, 128, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let exclusions = k.exclusions.clone();
    // Adresses visées : mémoire vive simulée (trames du noyau et des
    // tables), bords des exclusions, APIC local, périphériques.
    let targets = [
        0x10_0000,
        0x10_1000,
        0x7FF_F000,
        0xF_E000,
        0x800_0000,
        0x7F_F000,
        0xFEE0_0000,
        0xFEDF_E000,
        MMIO,
        0x1_0000_0000,
    ];
    let mut handles = Vec::from([DEVICE_ROOT]);
    let mut rng = Rng(0xC1);
    let rounds = if cfg!(miri) { 60 } else { 1500 };
    for _ in 0..rounds {
        let h = handles[rng.next() as usize % handles.len()];
        let size = k.sys_handle_info(&root, h, 0).unwrap().1 / PAGE;
        let pages = 1 + rng.next() % 8;
        let offset = if h == DEVICE_ROOT {
            (targets[rng.next() as usize % targets.len()] / PAGE + rng.next() % 4).wrapping_sub(2)
        } else {
            rng.next() % size
        };
        let proc = if rng.next() & 1 == 0 { me } else { child };
        let va = VA + (rng.next() % 16) * 8 * PAGE;
        let access = if rng.next() & 1 == 0 { R } else { R | W };
        match rng.next() % 4 {
            0 => {
                let rights = rng.next() & (READ | WRITE | MAP | DUP);
                if let Ok(d) = k.sys_memory_derive(&root, h, offset, pages, rights, rng.next() % 2)
                {
                    handles.push(d);
                }
            }
            1 => {
                let _ = k.sys_memory_map(&root, proc, h, va, offset, pages, access);
            }
            2 => {
                let _ = k.sys_memory_protect(&root, proc, va, pages, access);
            }
            _ => {
                let _ = k.sys_memory_unmap(&root, proc, va, 8 * 16);
            }
        }
        for p in [&root, &cp] {
            for i in 0..16 * 8 {
                if let Some(e) = k.translate(p, VA + i * PAGE) {
                    let frame = e & PTE_ADDRESS;
                    assert!(
                        !exclusions.touches(frame, frame + PAGE),
                        "{frame:#x} atteinte par {:#x}",
                        p.0
                    );
                }
            }
        }
    }
}

#[test]
fn a_device_range_that_touches_an_exclusion_is_refused_edges_included() {
    let mut k = kernel_with_devices(256);
    let root = k.root();
    let derive = |k: &mut Kernel<TestMachine>, addr: u64, pages: u64| {
        k.sys_memory_derive(
            &root,
            DEVICE_ROOT,
            addr / PAGE,
            pages,
            READ | WRITE | MAP | DUP,
            0,
        )
    };
    // Mémoire vive : refusée, à chaque bord.
    for (addr, pages) in [
        (0x10_0000, 1),
        (0x7FF_F000, 1),
        (0xF_F000, 2),
        (0x7FF_F000, 4),
        (0x400_0000, 1),
    ] {
        assert_eq!(
            derive(&mut k, addr, pages),
            Err(Error::AccessDenied),
            "{addr:#x}"
        );
    }
    // Juste avant et juste après : permis.
    assert!(derive(&mut k, 0xF_F000, 1).is_ok());
    assert!(derive(&mut k, 0x800_0000, 1).is_ok());
    // Page de l'APIC local : refusée ; ses voisines : permises.
    assert_eq!(derive(&mut k, 0xFEE0_0000, 1), Err(Error::AccessDenied));
    assert!(derive(&mut k, 0xFEDF_F000, 1).is_ok());
    assert!(derive(&mut k, 0xFEE0_1000, 1).is_ok());
    // Jusqu'au bord de l'exclusion, puis une dérivée de cette dérivée.
    let wide = derive(&mut k, 0xFED0_0000, 0x100).unwrap();
    assert!(
        k.sys_memory_derive(&root, wide, 0xF0, 0x10, READ | DUP, 0)
            .is_ok()
    );
    assert_eq!(derive(&mut k, 0xFED0_0000, 0x101), Err(Error::AccessDenied));
    // Hors de l'espace physique : refusé.
    assert_eq!(
        derive(&mut k, (1 << 40) - PAGE, 2),
        Err(Error::InvalidArgument)
    );
}

#[test]
fn device_memory_is_mapped_uncached_or_write_combining() {
    let mut k = kernel_with_devices(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let uc = k
        .sys_memory_derive(&root, DEVICE_ROOT, MMIO / PAGE, 2, READ | WRITE | MAP, 0)
        .unwrap();
    let wc = k
        .sys_memory_derive(
            &root,
            DEVICE_ROOT,
            MMIO / PAGE + 4,
            1,
            READ | WRITE | MAP,
            1,
        )
        .unwrap();
    k.sys_memory_map(&root, child, uc, VA, 0, 2, R | W).unwrap();
    k.sys_memory_map(&root, child, wc, VA + 4 * PAGE, 0, 1, R | W)
        .unwrap();
    let e = k.translate(&cp, VA + PAGE).unwrap();
    assert_eq!(e & PTE_ADDRESS, MMIO + PAGE);
    assert_eq!(e & (8 | 16 | 128), 8 | 16, "UC : PCD|PWT");
    let e = k.translate(&cp, VA + 4 * PAGE).unwrap();
    assert_eq!(e & PTE_ADDRESS, MMIO + 4 * PAGE);
    assert_eq!(e & (8 | 16 | 128), 128, "WC : bit PAT");
    // Un mode inconnu : refusé.
    assert_eq!(
        k.sys_memory_derive(&root, DEVICE_ROOT, MMIO / PAGE, 1, READ, 2),
        Err(Error::InvalidArgument)
    );
}

#[test]
fn too_many_exclusions_install_no_device_root() {
    let mut k = kernel(256);
    let root = k.root();
    let start = k.account(&root);
    let many =
        (0..basalte_memobj::EXCLUSIONS as u64 + 1).map(|i| (i * 0x2000, i * 0x2000 + 0x1000));
    assert_eq!(k.install_device_root(40, many), Err(Error::Exhausted));
    assert_eq!(
        k.lookup(&root, DEVICE_ROOT).map(|_| ()),
        Err(Error::InvalidHandle)
    );
    assert_eq!(k.account(&root), start);
    assert_eq!(k.install_device_root(53, []), Err(Error::InvalidArgument));
    assert_eq!(k.install_device_root(12, []), Err(Error::InvalidArgument));
}

/// Défaut de 0.4.0 : les indices figés 2 à 9 de la racine sont réservés. Une capacité absente (arène, racine des périphériques)
/// laisse son indice vide pour toujours ; un objet créé ensuite ne s'y
/// pose jamais ; une capacité se pose à son indice dans n'importe quel
/// ordre ; une poignée de départ fermée ne rend pas son indice.
#[test]
fn the_boot_indices_are_reserved_whatever_is_absent_or_closed() {
    let mut k = kernel(256);
    let root = k.root();
    k.install_interrupt_root(33, 35, 0).unwrap();
    let index = |h: u64| h & u64::from(MAX_HANDLE_INDEX);
    let mut made = Vec::new();
    for _ in 0..8 {
        let h = k.sys_endpoint_create(&root).unwrap();
        assert!(
            index(h) > LAST_BOOT_INDEX,
            "objet dynamique à l'indice {}",
            index(h)
        );
        made.push(h);
    }
    for i in [2, 3, 4, 6, 7, 8, 9] {
        assert_eq!(k.lookup(&root, i).map(|_| ()), Err(Error::InvalidHandle));
    }
    // Hors d'ordre : la racine des périphériques et l'arène après 5, puis
    // l'indice 4 (tampon d'image du jalon 1.5).
    k.install_device_root(40, []).unwrap();
    k.machine.add_ram(ARENA, ARENA + ARENA_PAGES * PAGE);
    k.install_arena(ARENA, ARENA_PAGES).unwrap();
    assert_eq!(
        k.lookup(&root, DEVICE_ROOT).unwrap().otype,
        ObjectType::Memory
    );
    assert_eq!(k.lookup(&root, 3).unwrap().otype, ObjectType::Memory);
    let obj = k.lookup(&root, made[0]).unwrap().object;
    k.insert_at(root.0, 4, obj, ObjectType::Endpoint, Rights::SEND)
        .unwrap();
    assert_eq!(k.lookup(&root, 4).unwrap().object, obj);
    // Un indice réservé occupé : `Busy` ; hors réserve : refusé aussi.
    assert_eq!(
        k.insert_at(root.0, 4, obj, ObjectType::Endpoint, Rights::SEND)
            .map(|_| ()),
        Err(Error::Busy)
    );
    assert_eq!(
        k.insert_at(
            root.0,
            LAST_BOOT_INDEX + 1,
            obj,
            ObjectType::Endpoint,
            Rights::SEND
        )
        .map(|_| ()),
        Err(Error::InvalidArgument)
    );
    // Fermée, la racine des interruptions ne rend pas son indice.
    k.sys_handle_close(&root, IRQ_ROOT).unwrap();
    for _ in 0..4 {
        let h = k.sys_endpoint_create(&root).unwrap();
        assert!(index(h) > LAST_BOOT_INDEX, "indice {} resservi", index(h));
    }
    check(&k, &[&root]);
}

#[test]
fn interrupt_create_exhausts_the_reserve_and_destruction_returns_the_vector() {
    let mut k = kernel(256);
    k.install_interrupt_root(33, 35, 7).unwrap();
    let root = k.root();
    let start = k.account(&root);
    let vectors: Vec<u64> = (0..3)
        .map(|_| k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap())
        .collect();
    assert_eq!(
        k.sys_interrupt_create(&root, IRQ_ROOT, 0),
        Err(Error::Exhausted)
    );
    let msg = |k: &mut Kernel<TestMachine>, h| k.sys_interrupt_msi_message(&root, h);
    assert_eq!(msg(&mut k, vectors[0]), Ok((0xFEE0_7000, 33)));
    assert_eq!(msg(&mut k, vectors[2]), Ok((0xFEE0_7000, 35)));
    k.sys_handle_close(&root, vectors[1]).unwrap();
    // Seul libre, 34 est repris (après un tour complet de la réserve).
    let again = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    assert_eq!(msg(&mut k, again), Ok((0xFEE0_7000, 34)));
    for h in [vectors[0], vectors[2], again] {
        k.sys_handle_close(&root, h).unwrap();
    }
    assert_eq!(k.account(&root), start);
}

/// 0.26.0 (K6) : un vecteur dirigé vers un autre cœur en service ; son
/// message compatible désigne ce cœur, son entrée remappée aussi.
#[test]
fn a_vector_is_directed_to_a_chosen_serving_core() {
    let mut k = kernel(256);
    k.install_interrupt_root(33, 40, 7).unwrap();
    k.machine.online = 0b1011;
    let root = k.root();
    // Cœur 2 hors service, cœur 64 hors de toute borne : refusés, rien pris.
    for cpu in [2, 64, u64::MAX] {
        assert_eq!(
            k.sys_interrupt_create(&root, IRQ_ROOT, cpu),
            Err(Error::InvalidArgument),
            "{cpu}"
        );
    }
    let v = k.sys_interrupt_create(&root, IRQ_ROOT, 3).unwrap();
    // Identifiant APIC du cœur 3 dans la machine d'essai : 30.
    assert_eq!(k.sys_interrupt_msi_message(&root, v), Ok((0xFEE1_E000, 33)));
    assert!(k.machine.events.contains(&Event::Routed(33, 30)));
    let w = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    assert_eq!(k.sys_interrupt_msi_message(&root, w), Ok((0xFEE0_7000, 34)));
    assert!(k.machine.events.contains(&Event::Routed(34, 7)));
    // Interruptions remappées : l'entrée seule, le cœur est dans la table.
    k.machine.remapped = true;
    assert_eq!(
        k.sys_interrupt_msi_message(&root, v),
        Ok((0xFEE0_0000 | 33 << 5 | 1 << 4, 0))
    );
    // Un cœur que la machine ne sait pas désigner (table refusée) : rien
    // n'est pris, le vecteur reste libre.
    k.machine.unroutable = Some(30);
    let start = k.account(&root);
    assert_eq!(
        k.sys_interrupt_create(&root, IRQ_ROOT, 3),
        Err(Error::NotSupported)
    );
    assert_eq!(k.account(&root), start);
    let x = k.sys_interrupt_create(&root, IRQ_ROOT, 1).unwrap();
    assert_eq!(
        k.sys_interrupt_msi_message(&root, x),
        Ok((0xFEE0_0000 | 35 << 5 | 1 << 4, 0))
    );
}

#[test]
fn a_remapped_vector_gets_a_message_naming_its_entry() {
    let mut k = kernel(256);
    k.install_interrupt_root(33, 239, 300).unwrap();
    k.machine.remapped = true;
    let root = k.root();
    let v = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    // Format remappable, entrée 33 : l'identifiant APIC n'y est plus.
    assert_eq!(
        k.sys_interrupt_msi_message(&root, v),
        Ok((0xFEE0_0000 | 33 << 5 | 1 << 4, 0))
    );
}

#[test]
fn interrupt_calls_check_the_root_the_core_and_manage() {
    let mut k = kernel(256);
    k.install_interrupt_root(33, 239, 300).unwrap();
    let root = k.root();
    assert_eq!(
        k.sys_interrupt_create(&root, IRQ_ROOT, 1),
        Err(Error::InvalidArgument)
    );
    let v = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    // Un vecteur n'est pas une racine ; la racine n'a pas de message.
    assert_eq!(
        k.sys_interrupt_create(&root, v, 0),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_interrupt_msi_message(&root, IRQ_ROOT),
        Err(Error::InvalidArgument)
    );
    // Identifiant APIC au-delà de 8 bits : pas de message possible.
    assert_eq!(
        k.sys_interrupt_msi_message(&root, v),
        Err(Error::NotSupported)
    );
    let weak = k
        .sys_handle_duplicate(&root, IRQ_ROOT, DUP | READ, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_interrupt_create(&root, weak, 0),
        Err(Error::AccessDenied)
    );
    let weak_v = k.sys_handle_duplicate(&root, v, DUP | READ, 0, 0).unwrap();
    assert_eq!(
        k.sys_interrupt_msi_message(&root, weak_v),
        Err(Error::AccessDenied)
    );
    let e = k.sys_endpoint_create(&root).unwrap();
    assert_eq!(k.sys_interrupt_create(&root, e, 0), Err(Error::WrongType));
    // Le créateur a tous les droits du type.
    assert_eq!(
        k.lookup(&root, v).unwrap().rights,
        Rights::for_creator(ObjectType::Interrupt)
    );
    // Payé par l'appelant : un processus sans quota ne crée rien.
    let child = k
        .sys_process_create(&root, MIN_PROCESS_QUOTA, 1, 0, 0)
        .unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let there = k
        .copy_handle(&root, IRQ_ROOT, &cp, DUP | MANAGE_BITS)
        .unwrap();
    assert_eq!(
        k.sys_interrupt_create(&cp, u64::from(there.raw()), 0),
        Err(Error::QuotaExceeded)
    );
    // Le vecteur n'a pas été consommé : le suivant est 34.
    let w = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    let vec_of =
        |k: &Kernel<TestMachine>, h| k.r(k.lookup(&root, h).unwrap().object + I_VECTOR) & 0xFF;
    assert_eq!((vec_of(&k, v), vec_of(&k, w)), (33, 34));
}

const MANAGE_BITS: u64 = Rights::MANAGE.bits() as u64;

// ---- Défauts de 0.4.0 corrigés en 0.4.5 ----

/// M1 : le nombre de détenteurs de `RECEIVE` d'une `Endpoint` (dont le
/// jalon 1.6 tire la fin d'un canal) suit chaque poignée posée ou vidée.
#[test]
fn an_endpoint_counts_the_handles_that_hold_receive() {
    let mut k = kernel(128);
    let root = k.root();
    let e = k.sys_endpoint_create(&root).unwrap();
    let obj = k.lookup(&root, e).unwrap().object;
    let receivers = |k: &Kernel<TestMachine>| k.r(obj + E_RECEIVERS);
    assert_eq!(receivers(&k), 1);
    let both = k
        .sys_handle_duplicate(&root, e, SEND | RECEIVE | DUP, 0, 0)
        .unwrap();
    assert_eq!(receivers(&k), 2);
    let send = k.sys_handle_duplicate(&root, e, SEND, 0, 0).unwrap();
    assert_eq!(receivers(&k), 2);
    let child = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    k.copy_handle(&root, both, &cp, RECEIVE).unwrap();
    assert_eq!(receivers(&k), 3);
    k.sys_handle_close(&root, both).unwrap();
    k.sys_handle_close(&root, send).unwrap();
    assert_eq!(receivers(&k), 2);
    k.sys_object_destroy(&root, child).unwrap();
    settle(&mut k);
    assert_eq!(receivers(&k), 1);
}

/// M2 : projeter dans un autre processus débite son compte : il faut
/// `MANAGE` sur lui, `MAP` ne suffit plus ; dans son propre espace, `MAP`
/// suffit.
#[test]
fn mapping_into_another_process_needs_manage() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let map_only = k.sys_handle_duplicate(&root, child, MAP, 0, 0).unwrap();
    let m = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    assert_eq!(
        k.sys_memory_map(&root, map_only, m, VA, 0, 1, R),
        Err(Error::AccessDenied)
    );
    k.sys_memory_map(&root, child, m, VA, 0, 1, R).unwrap();
    // Le processus lui-même, par sa poignée de soi (`READ | MAP`).
    let own = k.sys_memory_create(&cp, 1, 0, 0).unwrap();
    k.sys_memory_map(&cp, 1, own, VA + PAGE, 0, 1, R).unwrap();
    // Relecture du jalon 1.5 (mémoire, M1) : retirer ou changer une partie
    // d'une projection d'un autre processus la coupe, enregistrement payé
    // par lui : `MANAGE` exigé ; sans coupe, `MAP` suffit.
    let four = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    k.sys_memory_map(&root, child, four, VA + 16 * PAGE, 0, 4, R)
        .unwrap();
    let account = k.account(&cp);
    assert_eq!(
        k.sys_memory_unmap(&root, map_only, VA + 17 * PAGE, 1),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_memory_protect(&root, map_only, VA + 17 * PAGE, 1, R),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.account(&cp), account, "rien débité");
    assert_eq!(
        k.sys_memory_unmap(&root, map_only, VA + 16 * PAGE, 4),
        Ok(4)
    );
    // Le processus lui-même coupe ses projections avec `MAP`.
    k.sys_memory_map(&cp, 1, own, VA + 32 * PAGE, 0, 1, R)
        .unwrap();
    k.put(cp);
}

/// Relecture du jalon 1.5 (mémoire, M2) : `memory_unmap` ne coupe qu'à
/// l'arrêt de son parcours borné ; table pleine, une coupe inutile à `end`
/// ne fait plus échouer l'appel.
#[test]
fn unmap_cuts_at_its_stop_not_at_the_end_of_the_range() {
    let mut k = kernel(4096);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let pages = 600;
    let big = k.sys_memory_create(&root, pages, 0, 0).unwrap();
    k.sys_memory_map(&root, me, big, VA, 0, pages, R | W)
        .unwrap();
    touch(&mut k, &root, VA, pages, R | W);
    let two = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    k.sys_memory_map(&root, me, two, VA + pages * PAGE, 0, 2, R)
        .unwrap();
    let one = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    let max = basalte_uspace::MAX_MAPPINGS;
    for i in 0..max - 2 {
        k.sys_memory_map(&root, me, one, VA + (pages + 8 + 2 * i) * PAGE, 0, 1, R)
            .unwrap();
    }
    assert_eq!(k.map_count(root.0), max);
    // Fin au milieu de la projection de deux pages ; le parcours s'arrête
    // bien avant (pages présentes au-delà du budget).
    let n = k.sys_memory_unmap(&root, me, VA, pages + 1).unwrap();
    assert!(n < pages, "{n} pages");
    assert_eq!(
        k.map_count(root.0),
        max,
        "aucune coupe à la fin de la plage"
    );
    check(&k, &[&root]);
}

/// M2 : une projection retirée rend les tables devenues vides ; répétée à
/// des adresses qui demandent chacune de nouvelles tables, elle ne laisse
/// rien au compte du processus.
#[test]
fn unmapping_returns_the_tables_it_emptied() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let m = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    let start = k.account(&cp);
    // Un premier passage prend les pages de `m` (qui restent à `m`).
    k.sys_memory_map(&root, child, m, VA, 0, 2, R).unwrap();
    touch(&mut k, &cp, VA, 2, R);
    k.sys_memory_unmap(&root, child, VA, 2).unwrap();
    let before = (k.account(&cp), k.machine.free_frames());
    assert_eq!(before.0, start);
    for va in [VA, VA + (2 << 20), VA + (1 << 30), VA + (512 << 30)] {
        k.sys_memory_map(&root, child, m, va, 0, 2, R).unwrap();
        touch(&mut k, &cp, va, 2, R);
        assert!(k.account(&cp).used > before.0.used);
        // Tables des niveaux 3, 2 et 1 qui mènent à `va`.
        let mut tables = Vec::new();
        let mut table = k.r(cp.0 + P_ASPACE);
        for shift in [39, 30, 21] {
            table = k.r(table + 8 * ((va >> shift) & 0x1FF)) & PTE_ADDRESS;
            tables.push(table);
        }
        k.machine.events.clear();
        k.sys_memory_unmap(&root, child, va, 2).unwrap();
        assert_eq!((k.account(&cp), k.machine.free_frames()), before, "{va:#x}");
        // Chaque table rendue l'est juste après une invalidation.
        let ev = &k.machine.events;
        for t in tables {
            let at = ev.iter().position(|&e| e == Event::Free(t)).unwrap();
            assert!(matches!(ev[at - 1], Event::Invalidate(..)), "{ev:?}");
        }
    }
    // Deux projections dans la même table, la seconde sur sa dernière
    // entrée : la première retirée garde la table de la seconde.
    k.sys_memory_map(&root, child, m, VA, 0, 1, R).unwrap();
    k.sys_memory_map(&root, child, m, VA + 511 * PAGE, 1, 1, R)
        .unwrap();
    touch(&mut k, &cp, VA, 1, R);
    touch(&mut k, &cp, VA + 511 * PAGE, 1, R);
    k.sys_memory_unmap(&root, child, VA, 1).unwrap();
    assert!(k.translate(&cp, VA + 511 * PAGE).is_some());
    k.sys_memory_unmap(&root, child, VA + 511 * PAGE, 1)
        .unwrap();
    assert_eq!((k.account(&cp), k.machine.free_frames()), before);
}

/// M3 : le nombre de poignées d'un objet est sur 32 bits, sous son type ;
/// à la limite, une poignée de plus est refusée et le type reste intact.
#[test]
fn the_handle_count_of_an_object_never_carries_into_its_type() {
    let mut k = kernel(64);
    let root = k.root();
    let e = k.sys_endpoint_create(&root).unwrap();
    let obj = k.lookup(&root, e).unwrap().object;
    let meta = k.r(obj + META);
    k.w(obj + META, meta - 1 + u64::from(u32::MAX - 1));
    k.sys_handle_duplicate(&root, e, SEND, 0, 0).unwrap();
    assert_eq!(k.r(obj + META) & 0xFFFF_FFFF, u64::from(u32::MAX));
    assert_eq!(
        k.sys_handle_duplicate(&root, e, SEND, 0, 0),
        Err(Error::TableFull)
    );
    assert_eq!(k.r(obj + META) >> 32, meta >> 32, "type et genre intacts");
}

/// M5 : le travail fait sous le verrou par un appel est borné :
/// `MAX_MAP_PAGES` pages au plus par `memory_map`, `memory_unmap`,
/// `memory_protect`.
#[test]
fn an_eager_mapping_covers_at_most_max_map_pages_per_call() {
    let mut k = kernel(1024);
    let root = k.root();
    let max = basalte_abi::MAX_MAP_PAGES;
    // Une mémoire sans arbre (ici une arène) est projetée tout de suite :
    // au plus `MAX_MAP_PAGES` entrées par appel.
    let m = hand_memory(&mut k, Kind::Arena, 0x100_0000, max + 1);
    assert_eq!(
        k.sys_memory_map(&root, 1, m, VA, 0, max + 1, R),
        Err(Error::InvalidArgument)
    );
    k.sys_memory_map(&root, 1, m, VA, 0, max, R).unwrap();
    assert_eq!(k.sys_memory_protect(&root, 1, VA, max, R), Ok(max));
    assert_eq!(k.sys_memory_unmap(&root, 1, VA, max), Ok(max));
}

/// Donne au compte de la racine une limite de `pages` pages (une mémoire
/// de plusieurs Gio est débitée à sa création, sans trame prise).
fn widen_root(k: &mut Kernel<TestMachine>, pages: u64) {
    let root = k.root().0;
    let mut a = k.account_of(root);
    a.limit = pages;
    k.set_account(root, a);
}

/// Prend par la faute de page les pages `[va, va + pages)` de `p`.
fn touch(k: &mut Kernel<TestMachine>, p: &ProcessRef, va: u64, pages: u64, access: u64) {
    for i in 0..pages {
        k.user_fault(p, va + i * PAGE, access).unwrap();
    }
}

/// Une projection d'une mémoire anonyme n'écrit aucune entrée : 1 Gio en
/// un appel, sans trame de la mémoire, ses tables réservées d'avance
/// (0.35.0) ; la faute de page prend la seule trame de la page (accès de
/// la projection) si la projection le permet, sinon rien.
#[test]
fn a_lazy_mapping_writes_no_entry_until_a_fault_takes_its_page() {
    let mut k = kernel(1024);
    widen_root(&mut k, 1 << 22);
    let root = k.root();
    let pages = basalte_abi::MAX_LAZY_MAP_PAGES;
    let m = k.sys_memory_create(&root, pages, 0, 0).unwrap();
    let mo = k.lookup(&root, m).unwrap().object;
    let free = k.machine.free_frames();
    k.sys_memory_map(&root, 1, m, VA, 0, pages, R | W).unwrap();
    // Une page de slab pour l'enregistrement, une pour la table des
    // projections, et les tables : 512 feuilles (VA alignée sur 2 Mio),
    // deux tables de niveau 2 (la plage passe une frontière de 1 Gio), une
    // de niveau 3 au plus. Aucune trame de la mémoire.
    let tables = free - 2 - k.machine.free_frames();
    assert!((514..=515).contains(&tables), "{tables} tables");
    assert_eq!(k.translate(&root, VA), None);
    let last = VA + (pages - 1) * PAGE;
    let before = k.machine.free_frames();
    k.user_fault(&root, last + 123, R | W).unwrap();
    // La trame et les nœuds de l'arbre des trames de la mémoire (1 Gio :
    // deux niveaux) ; aucune table de pages.
    assert_eq!(k.machine.free_frames(), before - 3, "trame et arbre seuls");
    let e = k.translate(&root, last).unwrap();
    assert_eq!(e & PTE_ADDRESS, k.back_frame(mo, pages - 1).unwrap());
    assert_eq!(e & 0b111, 0b111, "présente, inscriptible, utilisateur");
    assert_ne!(e & (1 << 63), 0, "jamais exécutable");
    // Déjà présente avec les droits demandés : faute d'un fil qu'un autre
    // cœur a devancé (0.16.0), le fil reprend sans rien prendre de plus.
    let used = k.machine.free_frames();
    k.user_fault(&root, last, R | W).unwrap();
    assert_eq!(k.translate(&root, last), Some(e));
    assert_eq!(k.machine.free_frames(), used);
    // Exécution : la projection ne la permet pas, rien n'est pris.
    assert_eq!(k.user_fault(&root, VA, R | X), Err(Error::AccessDenied));
    assert_eq!(k.translate(&root, VA), None);
    // Hors de toute projection, ou hors de l'espace utilisateur.
    assert_eq!(k.user_fault(&root, VA - PAGE, R), Err(Error::BadAddress));
    assert_eq!(k.user_fault(&root, last + PAGE, R), Err(Error::BadAddress));
    assert_eq!(k.user_fault(&root, u64::MAX, R), Err(Error::BadAddress));
    // En lecture seule : prise sans le bit d'écriture ; une écriture est
    // refusée.
    let m2 = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    k.sys_memory_map(&root, 1, m2, 0x10_0000, 1, 1, R).unwrap();
    assert_eq!(
        k.user_fault(&root, 0x10_0000, R | W),
        Err(Error::AccessDenied)
    );
    k.user_fault(&root, 0x10_0000, R).unwrap();
    // Présente sans le droit demandé : violation, quel que soit le cœur.
    assert_eq!(
        k.user_fault(&root, 0x10_0000, R | W),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.user_fault(&root, 0x10_0000, R | X),
        Err(Error::AccessDenied)
    );
    let mo2 = k.lookup(&root, m2).unwrap().object;
    let e = k.translate(&root, 0x10_0000).unwrap();
    assert_eq!(e & PTE_ADDRESS, k.back_frame(mo2, 1).unwrap());
    assert_eq!(e & 2, 0);
    check(&k, &[&root]);
}

/// Pages de tables lues pendant `f` (au plus une par trame).
fn pages_read<T>(
    k: &mut Kernel<TestMachine>,
    f: impl FnOnce(&mut Kernel<TestMachine>) -> T,
) -> (T, usize) {
    k.machine.reads.borrow_mut().replace(BTreeSet::new());
    let out = f(k);
    let read = k.machine.reads.borrow_mut().take().unwrap().len();
    (out, read)
}

fn invalidations(k: &Kernel<TestMachine>) -> usize {
    k.machine
        .events
        .iter()
        .filter(|e| matches!(e, Event::Invalidate(..)))
        .count()
}

/// `memory_protect` et `memory_unmap` écrivent ou effacent au plus 512
/// entrées par appel et rendent le nombre de pages traitées ; l'appelant
/// reprend à la suite. Une projection coupée par l'arrêt garde le reste
/// de ses pages, avec leur accès.
#[test]
fn protect_and_unmap_touch_at_most_512_entries_per_call_and_say_how_far() {
    // Sous Miri, moins de pages : toujours plus de 512.
    let pages = if cfg!(miri) { 600 } else { 1300 };
    let mut k = kernel(2 * pages as usize + 64);
    let root = k.root();
    // Deux projections qui ne commencent pas au début d'une table.
    let (a, b) = (VA + 100 * PAGE, VA + 2048 * PAGE + 37 * PAGE);
    for va in [a, b] {
        let m = k.sys_memory_create(&root, pages, 0, 0).unwrap();
        k.sys_memory_map(&root, 1, m, va, 0, pages, R | W).unwrap();
        touch(&mut k, &root, va, pages, R | W);
    }
    let mut done = 0;
    let mut calls = 0;
    while done < pages {
        let before = invalidations(&k);
        let n = k
            .sys_memory_protect(&root, 1, a + done * PAGE, pages - done, R)
            .unwrap();
        assert!((1..=512).contains(&n), "{n} pages");
        assert!(invalidations(&k) - before <= 512);
        // Les pages traitées sont en lecture seule, la suivante pas encore.
        assert_eq!(
            k.translate(&root, a + (done + n - 1) * PAGE).unwrap() & 2,
            0
        );
        if done + n < pages {
            assert_eq!(k.translate(&root, a + (done + n) * PAGE).unwrap() & 2, 2);
        }
        check(&k, &[&root]);
        done += n;
        calls += 1;
    }
    assert_eq!(calls, pages.div_ceil(512));
    // Retrait d'une projection entière, en plusieurs appels : celle-ci
    // raccourcit à chaque arrêt et garde ses pages d'après.
    let (mut done, mut calls) = (0, 0);
    while done < pages {
        let before = invalidations(&k);
        let n = k
            .sys_memory_unmap(&root, 1, b + done * PAGE, pages - done)
            .unwrap();
        assert!((1..=512).contains(&n), "{n} pages");
        assert!(invalidations(&k) - before <= 3 * 512);
        assert_eq!(k.translate(&root, b + (done + n - 1) * PAGE), None);
        assert_eq!(
            k.user_fault(&root, b + (done + n - 1) * PAGE, R),
            Err(Error::BadAddress)
        );
        if done + n < pages {
            assert!(k.translate(&root, b + (done + n) * PAGE).is_some());
        }
        check(&k, &[&root]);
        done += n;
        calls += 1;
    }
    assert_eq!(calls, pages.div_ceil(512));
    assert_eq!(k.translate(&root, b), None);
}

/// Deux projections voisines de 1 Gio (la borne d'une projection
/// paresseuse, 0.35.0), dont une page est prise dans une table de niveau 1
/// sur quatre : leurs 1024 tables sont réservées. Défaire ou protéger toute
/// la plage parcourt au plus 512 tables par appel ; les pages lues sont
/// celles des tables, plus quelques pages fixes (processus, table des
/// projections, slab).
#[test]
fn a_long_sparse_range_walks_at_most_512_tables_per_call() {
    // Sous Miri, deux projections de 16 tables : les tables sont réservées
    // à la projection (0.35.0), deux fois 1 Gio en demandaient plus de
    // mille, une heure de Miri. Miri n'exerce donc pas ici la reprise de
    // `unmap` et de `protect` après 512 tables ; l'essai d'hôte, si.
    let (tables, spacing): (u64, u64) = if cfg!(miri) { (3, 8) } else { (200, 4) };
    let mut k = kernel(4096);
    widen_root(&mut k, 1 << 22);
    let root = k.root();
    let half = if cfg!(miri) {
        16 * 512
    } else {
        basalte_abi::MAX_LAZY_MAP_PAGES
    };
    let pages = 2 * half;
    for i in 0..2 {
        let m = k.sys_memory_create(&root, half, 0, 0).unwrap();
        k.sys_memory_map(&root, 1, m, VA + i * half * PAGE, 0, half, R | W)
            .unwrap();
    }
    for i in 0..tables {
        k.user_fault(&root, VA + i * spacing * 512 * PAGE, R | W)
            .unwrap();
    }
    let mut done = 0;
    let mut calls = 0;
    while done < pages {
        let (n, read) = pages_read(&mut k, |k| {
            k.sys_memory_protect(&root, 1, VA + done * PAGE, pages - done, R)
        });
        assert!(read <= 512 + 16, "{read} pages lues");
        done += n.unwrap();
        calls += 1;
    }
    // Plus de 512 tables : deux appels au moins (32 sous Miri : un seul).
    assert!(calls >= 2 || cfg!(miri));
    let used = k.account(&root).used;
    let mut done = 0;
    let mut calls = 0;
    while done < pages {
        let (n, read) = pages_read(&mut k, |k| {
            k.sys_memory_unmap(&root, 1, VA + done * PAGE, pages - done)
        });
        assert!(read <= 512 + 16, "{read} pages lues");
        done += n.unwrap();
        calls += 1;
    }
    // Sous Miri, les tables vidées rendues en chemin laissent sauter de
    // plus grands pans : un appel suffit.
    assert!(calls >= 2 || cfg!(miri));
    // Trames de la mémoire toujours tenues par elle ; tables rendues.
    assert!(k.account(&root).used <= used - tables);
    check(&k, &[&root]);
}

// ---- Ce qui servira aux jalons 1.5 à 1.7, posé dès 1.4 ----

/// Un vecteur rendu n'est pas repris tout de suite : un périphérique
/// encore programmé sur lui interromprait son nouveau détenteur. Les
/// vecteurs sont pris en tournant ; un vecteur rendu ne revient qu'après
/// tous les autres libres.
#[test]
fn a_freed_vector_is_reused_only_after_every_other_free_vector() {
    let mut k = kernel(256);
    k.install_interrupt_root(33, 40, 0).unwrap();
    let root = k.root();
    let vec_of = |k: &mut Kernel<TestMachine>, h| k.sys_interrupt_msi_message(&root, h).unwrap().1;
    let a = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
    assert_eq!(vec_of(&mut k, a), 33);
    k.sys_handle_close(&root, a).unwrap();
    let got: Vec<u64> = (0..8)
        .map(|_| {
            let h = k.sys_interrupt_create(&root, IRQ_ROOT, 0).unwrap();
            vec_of(&mut k, h)
        })
        .collect();
    assert_eq!(got, [34, 35, 36, 37, 38, 39, 40, 33]);
}

/// Mémoire marquée à la main (aucun créateur au jalon 1.4).
fn hand_memory(k: &mut Kernel<TestMachine>, kind: Kind, base: u64, pages: u64) -> u64 {
    let root = k.root();
    let obj = k
        .new_object(root.0, M_SIZE, ObjectType::Memory, kind as u64)
        .unwrap();
    k.w(obj + M_PAGES, pages);
    k.w(obj + M_BASE, base);
    k.w(obj + M_CACHE, Cache::WriteBack as u64);
    let all = Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE;
    u64::from(
        k.insert(root.0, obj, ObjectType::Memory, all, 0)
            .unwrap()
            .raw(),
    )
}

/// `ReadOnlyRam` (image de démarrage au jalon 1.5, copie des tables ACPI
/// au jalon 1.7) est en lecture seule par son genre, quels que soient les
/// droits de la poignée.
#[test]
fn read_only_ram_is_never_mapped_writable_whatever_the_rights() {
    let mut k = kernel_with_arena(64);
    let root = k.root();
    let h = hand_memory(&mut k, Kind::ReadOnlyRam, ARENA, 2);
    assert_eq!(
        k.sys_memory_map(&root, 1, h, VA, 0, 2, R | W),
        Err(Error::AccessDenied)
    );
    k.sys_memory_map(&root, 1, h, VA, 0, 2, R).unwrap();
    assert_eq!(
        k.sys_memory_protect(&root, 1, VA, 2, R | W),
        Err(Error::AccessDenied)
    );
}

/// Une `Memory` scellée (jalon 1.5 : à sa première projection
/// exécutable) ne se projette plus en écriture, ni par une fenêtre, ni
/// par `memory_protect` d'une projection en lecture faite avant : le
/// sceau est sur la mémoire source, pas sur une poignée ni une fenêtre.
#[test]
fn a_sealed_memory_is_never_writable_again_through_any_window() {
    let mut k = kernel(256);
    let root = k.root();
    let m = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let w = k
        .sys_memory_derive(&root, m, 1, 2, READ | WRITE | MAP | DUP, 0)
        .unwrap();
    let ww = k
        .sys_memory_derive(&root, w, 0, 1, READ | WRITE | MAP, 0)
        .unwrap();
    k.sys_memory_map(&root, 1, w, VA, 0, 2, R).unwrap();
    let src = k.lookup(&root, m).unwrap().object;
    k.seal(k.lookup(&root, ww).unwrap().object, &mut 512)
        .unwrap();
    for h in [m, w, ww] {
        assert_eq!(
            k.sys_memory_map(&root, 1, h, VA + 16 * PAGE, 0, 1, R | W),
            Err(Error::AccessDenied)
        );
    }
    assert_eq!(
        k.sys_memory_protect(&root, 1, VA, 2, R | W),
        Err(Error::AccessDenied)
    );
    k.sys_memory_map(&root, 1, ww, VA + 16 * PAGE, 0, 1, R)
        .unwrap();
    assert!(k.flags(src) & FLAG_SEALED != 0, "sceau posé sur la source");
}

// ---- Projections exécutables (jalon 1.5, tâche 2) ----

/// Trame prise à la machine simulée, hors de tout compte, comme une page
/// que le noyau remplit puis expose en lecture seule.
fn outside_frame(k: &mut Kernel<TestMachine>) -> u64 {
    k.machine.alloc_frame().unwrap()
}

#[test]
fn a_read_only_memory_maps_executable_without_write_or_nx() {
    let mut k = kernel(256);
    let root = k.root();
    let frame = outside_frame(&mut k);
    let rights = Rights::READ | Rights::EXECUTE | Rights::MAP;
    let m = k.read_only_memory(&root, frame, 1, rights).unwrap();
    let child = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    assert_eq!(k.sys_memory_map(&root, child, m, VA, 0, 1, R | X), Ok(()));
    let e = k.translate(&cp, VA).unwrap();
    assert_eq!(basalte_memobj::frame_of(e), frame);
    assert_eq!(e & (1 << 63), 0, "exécutable : pas de NX");
    assert_eq!(e & 2, 0, "jamais inscriptible");
    assert_eq!(e & 4, 4, "page utilisateur");
    // L'écriture est refusée par le genre.
    assert_eq!(
        k.sys_memory_map(&root, child, m, VA + PAGE, 0, 1, R | W),
        Err(Error::AccessDenied)
    );
    k.put(cp);
    k.put(root);
}

#[test]
fn a_read_only_memory_never_carries_write_or_dma() {
    let mut k = kernel(256);
    let root = k.root();
    let frame = outside_frame(&mut k);
    for extra in [Rights::WRITE, Rights::DMA] {
        assert_eq!(
            k.read_only_memory(&root, frame, 1, Rights::READ | extra),
            Err(Error::InvalidArgument)
        );
    }
    assert_eq!(
        k.read_only_memory(&root, frame, 0, Rights::READ),
        Err(Error::InvalidArgument)
    );
    k.put(root);
}

#[test]
fn a_read_only_memory_without_execute_is_not_mapped_executable() {
    let mut k = kernel(256);
    let root = k.root();
    let frame = outside_frame(&mut k);
    let m = k
        .read_only_memory(&root, frame, 1, Rights::READ | Rights::MAP)
        .unwrap();
    let me = u64::from(basalte_abi::INIT_SELF);
    assert_eq!(
        k.sys_memory_map(&root, me, m, VA, 0, 1, R | X),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.sys_memory_map(&root, me, m, VA, 0, 1, R), Ok(()));
    let e = k.translate(&root, VA).unwrap();
    assert_ne!(e & (1 << 63), 0, "non exécutable");
    k.put(root);
}

/// Nombre de projections inscriptibles de la source de la poignée `h`.
fn writers(k: &Kernel<TestMachine>, root: &ProcessRef, h: u64) -> u64 {
    let obj = k.lookup(root, h).unwrap().object;
    k.r(k.source_of(obj) + M_WRITERS)
}

#[test]
fn the_seal_waits_until_no_process_maps_the_source_writable() {
    // Plan, « Projections exécutables » : P projette RW une fenêtre W de la
    // source S, Q projette S en RX : refusé (`Busy`) ; P repasse W en R :
    // accepté, S scellée, plus jamais inscriptible.
    let mut k = kernel(512);
    let root = k.root();
    let pp = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let qq = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let (p, q) = (
        k.process_of(&root, pp).unwrap(),
        k.process_of(&root, qq).unwrap(),
    );
    let s = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    let w = k
        .sys_memory_derive(&root, s, 1, 2, READ | WRITE | MAP, 0)
        .unwrap();
    k.sys_memory_map(&root, pp, w, VA, 0, 2, R | W).unwrap();
    assert_eq!(writers(&k, &root, s), 1);
    check(&k, &[&root, &p, &q]);
    assert_eq!(
        k.sys_memory_map(&root, qq, s, VA, 0, 4, R | X),
        Err(Error::Busy)
    );
    // Une page de W en lecture seule : la projection garde une page
    // inscriptible, le compte ne bouge pas.
    k.sys_memory_protect(&root, pp, VA, 1, R).unwrap();
    assert_eq!(writers(&k, &root, s), 1);
    check(&k, &[&root, &p, &q]);
    assert_eq!(
        k.sys_memory_map(&root, qq, s, VA, 0, 4, R | X),
        Err(Error::Busy)
    );
    k.sys_memory_protect(&root, pp, VA + PAGE, 1, R).unwrap();
    assert_eq!(writers(&k, &root, s), 0);
    check(&k, &[&root, &p, &q]);
    k.sys_memory_map(&root, qq, s, VA, 0, 4, R | X).unwrap();
    touch(&mut k, &q, VA, 1, R | X);
    assert_eq!(k.translate(&q, VA).unwrap() & (1 << 63), 0, "exécutable");
    check(&k, &[&root, &p, &q]);
    // Scellée : plus aucun accès en écriture, par aucune poignée.
    for h in [s, w] {
        assert_eq!(
            k.sys_memory_map(&root, pp, h, VA + 64 * PAGE, 0, 1, R | W),
            Err(Error::AccessDenied)
        );
    }
    assert_eq!(
        k.sys_memory_protect(&root, pp, VA, 2, R | W),
        Err(Error::AccessDenied)
    );
    check(&k, &[&root, &p, &q]);
}

#[test]
fn unmapping_and_dying_give_the_writable_count_back() {
    let mut k = kernel(512);
    let root = k.root();
    let pp = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let p = k.process_of(&root, pp).unwrap();
    let s = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    k.sys_memory_map(&root, pp, s, VA, 0, 1, R | W).unwrap();
    k.sys_memory_map(&root, pp, s, VA + 4 * PAGE, 1, 1, R | W)
        .unwrap();
    assert_eq!(writers(&k, &root, s), 2);
    k.sys_memory_unmap(&root, pp, VA, 1).unwrap();
    assert_eq!(writers(&k, &root, s), 1);
    check(&k, &[&root, &p]);
    // Le processus meurt : sa dernière projection inscriptible part.
    k.sys_object_destroy(&root, pp).unwrap();
    settle(&mut k);
    assert_eq!(writers(&k, &root, s), 0);
    k.put(p);
    // Rien ne la projette plus en écriture : le sceau est permis.
    let me = u64::from(basalte_abi::INIT_SELF);
    k.sys_memory_map(&root, me, s, VA, 0, 2, R | X).unwrap();
    k.put(root);
}

#[test]
fn arena_and_device_memory_are_never_executable() {
    let mut k = kernel_with_arena(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let arena = u64::from(basalte_abi::INIT_DMA_ARENA);
    assert!(matches!(
        k.sys_memory_map(&root, me, arena, VA, 0, 1, R | X),
        Err(Error::NotSupported | Error::AccessDenied)
    ));
    k.put(root);
}

#[test]
#[cfg_attr(
    miri,
    ignore = "4 096 projections : une dizaine de minutes sous Miri ; exécuté par test-host"
)]
fn mappings_stay_sorted_and_the_one_past_max_mappings_is_exhausted() {
    let mut k = kernel(1024);
    let root = k.root();
    let pp = k.sys_process_create(&root, 512, 1, 0, 0).unwrap();
    let p = k.process_of(&root, pp).unwrap();
    let m = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    let max = basalte_uspace::MAX_MAPPINGS;
    // Dans l'ordre, sauf le début, le milieu et la fin, insérés ensuite :
    // insertions aux trois sortes de places (peu de glissements : Miri).
    let late = [0, max / 2, max - 1];
    let order = (0..max).filter(|i| !late.contains(i)).chain(late);
    for i in order {
        k.sys_memory_map(&root, pp, m, VA + 2 * i * PAGE, 0, 1, R)
            .unwrap();
    }
    assert_eq!(k.map_count(p.0), max);
    check(&k, &[&root, &p]);
    assert_eq!(
        k.sys_memory_map(&root, pp, m, VA + 2 * max * PAGE, 0, 1, R),
        Err(Error::Exhausted)
    );
    // Chevauchement trouvé par la table triée, au début, au milieu, à la
    // fin.
    for i in [0, max / 2, max - 1] {
        assert_eq!(
            k.sys_memory_map(&root, pp, m, VA + 2 * i * PAGE, 0, 1, R),
            Err(Error::Busy)
        );
    }
    // Un retrait au milieu rend une place.
    k.sys_memory_unmap(&root, pp, VA + 2 * (max / 2) * PAGE, 1)
        .unwrap();
    k.sys_memory_map(&root, pp, m, VA + 2 * max * PAGE, 0, 1, R)
        .unwrap();
    check(&k, &[&root, &p]);
    // 512 projections retirées : une page de la table revient.
    let used = k.account(&p).used;
    k.sys_memory_unmap(&root, pp, VA, 512).unwrap();
    k.sys_memory_unmap(&root, pp, VA + 512 * PAGE, 512).unwrap();
    check(&k, &[&root, &p]);
    assert!(k.account(&p).used < used);
    k.put(p);
    k.put(root);
}

#[test]
fn an_index_past_the_served_ones_finds_no_slot() {
    let mut k = kernel(256);
    let root = k.root();
    let next = k.r(root.0 + P_NEXT_INDEX);
    assert!(k.slot_of(root.0, next - 1).is_some());
    // La page existe encore au-delà : seul le contrôle d'indice refuse.
    assert_eq!(k.slot_of(root.0, next), None);
    assert_eq!(k.slot_of(root.0, u64::from(u32::MAX)), None);
    k.put(root);
}

// ---- Tables du noyau isolées (jalon 1.5, tâche 3) ----

#[test]
fn an_isolated_space_has_a_pair_of_roots_with_the_common_tree_in_its_user_view() {
    let mut k = kernel_with_view(256, Some(COMMON_TREE));
    let root = k.root();
    assert!(k.user_view_ok(&root));
    assert_eq!(k.min_process_quota(), MIN_PROCESS_QUOTA + 1);
    assert_eq!(
        k.sys_process_create(&root, MIN_PROCESS_QUOTA, 1, 0, 0),
        Err(Error::QuotaExceeded)
    );
    let child = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let space = k.r(cp.0 + P_ASPACE);
    assert_eq!(space % (2 * PAGE), 0, "paire alignée sur 8 Kio");
    // Vue du noyau : la moitié haute du noyau ; vue utilisateur : rien
    // d'autre que l'arbre commun.
    assert_eq!(k.r(space + 8 * 511), KERNEL_ENTRY_511);
    assert_eq!(k.r(space + PAGE + 8 * 511), COMMON_TREE);
    assert_eq!(k.r(space + PAGE + 8 * 256), 0);
    assert_eq!(k.account(&cp).used, MIN_PROCESS_QUOTA + 1);
    assert!(k.user_view_ok(&cp));
    // Une projection écrit l'entrée de la racine dans les deux vues.
    let me = u64::from(basalte_abi::INIT_SELF);
    let m = k.sys_memory_create(&cp, 1, 0, 0).unwrap();
    assert_eq!(k.sys_memory_map(&cp, me, m, VA, 0, 1, R | W), Ok(()));
    touch(&mut k, &cp, VA, 1, R | W);
    assert_ne!(k.r(space), 0);
    assert_eq!(k.r(space + PAGE), k.r(space));
    assert!(k.user_view_ok(&cp));
    // Le retrait vide l'entrée de la racine dans les deux vues (défaut de
    // 0.4.18 : la vue utilisateur gardait la table de niveau 3 rendue).
    assert_eq!(k.sys_memory_unmap(&cp, me, VA, 1), Ok(1));
    assert_eq!(k.r(space), 0);
    assert_eq!(k.r(space + PAGE), 0);
    assert!(k.user_view_ok(&cp));
    // La mort rend la paire.
    assert_eq!(k.sys_object_destroy(&root, child), Ok(()));
    k.put(cp);
    settle(&mut k);
    assert!(k.machine.events.contains(&Event::Free(space + PAGE)));
    k.put(root);
}

#[test]
fn a_flat_space_keeps_a_single_root_page() {
    let mut k = kernel(256);
    let root = k.root();
    assert_eq!(k.min_process_quota(), MIN_PROCESS_QUOTA);
    let child = k
        .sys_process_create(&root, MIN_PROCESS_QUOTA, 1, 0, 0)
        .unwrap();
    let cp = k.process_of(&root, child).unwrap();
    assert_eq!(k.account(&cp).used, MIN_PROCESS_QUOTA);
    assert!(k.user_view_ok(&cp));
    k.put(cp);
    k.put(root);
}

// ---- Fils (jalon 1.5) ----

#[test]
fn a_thread_is_paid_by_its_process_and_keeps_it_until_put() {
    let mut k = kernel(256);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let h = k.sys_process_create(&root, 8, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, h).unwrap();
    let used = k.account(&cp).used;
    let t = k.thread_new(&cp, XSAVE).unwrap();
    assert!(k.account(&cp).used > used, "fil non débité");
    let p = k.thread_process(&t);
    assert_eq!(p, cp);
    k.put(p);
    // Le processus tué garde son compte tant que son fil vit.
    k.sys_object_destroy(&root, h).unwrap();
    assert_eq!(k.thread_new(&cp, XSAVE).err(), Some(Error::BadState));
    k.put(cp);
    assert_eq!(k.outstanding(), 2);
    assert_ne!((k.account(&root), k.machine.free_frames()), start);
    k.put_thread(t);
    assert_eq!(k.outstanding(), 1);
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

#[test]
fn a_thread_frame_lies_inside_its_record() {
    let mut k = kernel(256);
    let root = k.root();
    let t = k.thread_new(&root, XSAVE).unwrap();
    let frame = k.thread_frame(&t);
    assert_eq!(frame % 8, 0);
    assert_eq!(frame - t.0, layout::T_FRAME);
    for i in 0..THREAD_FRAME_BYTES / 8 {
        assert_eq!(k.r(frame + 8 * i), 0, "cadre non mis à zéro");
    }
    k.put_thread(t);
    k.put(root);
}

#[test]
fn the_boot_image_is_read_only_memory_at_index_6() {
    let mut k = kernel(256);
    let root = k.root();
    let base = 0x40_0000;
    k.install_boot_image(base, 3).unwrap();
    let cap = k
        .lookup(&root, u64::from(basalte_abi::INIT_BOOT_IMAGE))
        .unwrap();
    assert_eq!(cap.otype, ObjectType::Memory);
    // `DUPLICATE` (jalon 1.7) : `init` la donne aux services qui la
    // déclarent (`boot-image`), qui la reçoivent sans `DUPLICATE`.
    // `EXECUTE` et `TRANSFER` (0.17.0, A1) : une fenêtre d'un programme de
    // l'image se projette exécutable sans copie et se donne par message.
    assert_eq!(
        cap.rights,
        Rights::READ | Rights::MAP | Rights::EXECUTE | Rights::DUPLICATE | Rights::TRANSFER
    );
    let me = u64::from(basalte_abi::INIT_SELF);
    let six = u64::from(basalte_abi::INIT_BOOT_IMAGE);
    let va = 0x100_0000;
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let granted = k
        .sys_process_grant(
            &root,
            child,
            six,
            u64::from((Rights::READ | Rights::MAP).bits()),
        )
        .unwrap();
    let cp = k.process_of(&root, child).unwrap();
    assert_eq!(
        k.sys_memory_map(
            &cp,
            me,
            granted,
            va,
            0,
            1,
            basalte_abi::ACCESS_READ | basalte_abi::ACCESS_WRITE
        ),
        Err(Error::AccessDenied),
        "donnée, l'image reste en lecture seule"
    );
    k.put(cp);
    k.sys_object_destroy(&root, child).unwrap();
    assert_eq!(
        k.sys_memory_map(
            &root,
            me,
            six,
            va,
            0,
            3,
            basalte_abi::ACCESS_READ | basalte_abi::ACCESS_WRITE
        ),
        Err(Error::AccessDenied)
    );
    k.sys_memory_map(&root, me, six, va, 0, 3, basalte_abi::ACCESS_READ)
        .unwrap();
    let entry = k.translate(&root, va + 2 * PAGE).unwrap();
    assert_eq!(entry & PTE_ADDRESS, base + 2 * PAGE);
    assert_eq!(entry & 2, 0, "image projetée inscriptible");
    assert_eq!(k.install_boot_image(base, 0), Err(Error::InvalidArgument));
    k.put(root);
}

/// 0.17.0 (A1 de Pyrite) : une fenêtre d'une entrée de l'image de
/// démarrage, dérivée sans `WRITE`, est projetée exécutable par deux
/// processus sur les mêmes trames, sans rien leur débiter que leurs
/// tables ; ni la projection, ni une protection, ni une dérivée ne la
/// rendent jamais inscriptible.
#[test]
fn a_boot_image_window_is_shared_executable_and_never_writable() {
    let mut k = kernel(256);
    let root = k.root();
    let base = 0x40_0000;
    k.install_boot_image(base, 80).unwrap();
    let six = u64::from(basalte_abi::INIT_BOOT_IMAGE);
    let all = READ | WRITE | MAP | DUP | TRANSFER | Rights::EXECUTE.bits() as u64;
    assert_eq!(
        k.sys_memory_derive(&root, six, 2, 64, all, 0),
        Err(Error::AccessDenied),
        "WRITE ne se déduit jamais de l'image"
    );
    let rx = READ | MAP | DUP | TRANSFER | Rights::EXECUTE.bits() as u64;
    let window = k.sys_memory_derive(&root, six, 2, 64, rx, 0).unwrap();
    let (a, b) = (
        k.sys_process_create(&root, 64, 1, 0, 0).unwrap(),
        k.sys_process_create(&root, 64, 1, 0, 0).unwrap(),
    );
    for child in [a, b] {
        let cp = k.process_of(&root, child).unwrap();
        let before = k.r(cp.0 + P_USED);
        k.sys_memory_map(&root, child, window, VA, 0, 64, R | X)
            .unwrap();
        let debited = k.r(cp.0 + P_USED) - before;
        assert!(
            debited <= 8,
            "seules des tables sont débitées, pas les 64 pages de l'image : {debited}"
        );
        for i in 0..64 {
            let e = k.translate(&cp, VA + i * PAGE).unwrap();
            assert_eq!(e & PTE_ADDRESS, base + (2 + i) * PAGE, "même trame");
            assert_eq!(e & 2, 0, "jamais inscriptible");
            assert_eq!(e & (1 << 63), 0, "exécutable");
        }
        assert_eq!(
            k.sys_memory_protect(&root, child, VA, 64, R | W),
            Err(Error::AccessDenied)
        );
        assert_eq!(
            k.sys_memory_map(&root, child, window, VA + 128 * PAGE, 0, 1, R | W),
            Err(Error::AccessDenied)
        );
        k.put(cp);
    }
    k.sys_object_destroy(&root, a).unwrap();
    k.sys_object_destroy(&root, b).unwrap();
    k.put(root);
}

/// 0.6.21 : le journal du noyau, lisible par `init` à l'indice 8 : une
/// `ReadOnlyRam` (jamais de projection inscriptible, dans aucun
/// processus), `READ`, `MAP` et `DUPLICATE`, posée une seule fois.
#[test]
fn the_kernel_log_is_read_only_memory_at_index_8() {
    let mut k = kernel(256);
    let root = k.root();
    let base = 0x80_0000;
    assert_eq!(basalte_abi::INIT_KERNEL_LOG, 8);
    assert_eq!(k.install_kernel_log(base, 0), Err(Error::InvalidArgument));
    assert!(k.lookup(&root, 8).is_err(), "indice servi malgré le refus");
    k.install_kernel_log(base, 16).unwrap();
    let cap = k.lookup(&root, 8).unwrap();
    assert_eq!(cap.otype, ObjectType::Memory);
    assert_eq!(cap.rights, Rights::READ | Rights::MAP | Rights::DUPLICATE);
    assert_ne!(k.flags(cap.object) & FLAG_SEALED, 0);
    assert_eq!(k.install_kernel_log(base, 16), Err(Error::Busy));
    let me = u64::from(basalte_abi::INIT_SELF);
    let va = 0x100_0000;
    let rw = basalte_abi::ACCESS_READ | basalte_abi::ACCESS_WRITE;
    assert_eq!(
        k.sys_memory_map(&root, me, 8, va, 0, 16, rw),
        Err(Error::AccessDenied)
    );
    // Dix-sept pages : au-delà de l'objet.
    assert!(
        k.sys_memory_map(&root, me, 8, va, 0, 17, basalte_abi::ACCESS_READ)
            .is_err()
    );
    k.sys_memory_map(&root, me, 8, va, 0, 16, basalte_abi::ACCESS_READ)
        .unwrap();
    let entry = k.translate(&root, va + 15 * PAGE).unwrap();
    assert_eq!(entry & PTE_ADDRESS, base + 15 * PAGE);
    assert_eq!(entry & 2, 0, "journal projeté inscriptible");
    // Donné à un service, il reste en lecture seule.
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let granted = k
        .sys_process_grant(
            &root,
            child,
            8,
            u64::from((Rights::READ | Rights::MAP).bits()),
        )
        .unwrap();
    let cp = k.process_of(&root, child).unwrap();
    assert_eq!(
        k.sys_memory_map(&cp, me, granted, va, 0, 1, rw),
        Err(Error::AccessDenied)
    );
    k.put(cp);
    k.sys_object_destroy(&root, child).unwrap();
    // Un objet créé ne prend jamais l'indice 8, même libre.
    let mut fresh = kernel(256);
    let froot = fresh.root();
    let h = fresh.sys_memory_create(&froot, 1, 0, 0).unwrap();
    assert!(h & 0x7FFF > 8, "objet créé à un indice de départ");
    fresh.put(froot);
    k.put(root);
}

#[test]
fn read_only_ram_is_sealed_from_birth_and_never_counts_a_writer() {
    // Le texte d'`init` est projeté depuis l'image sans copie : ni elle, ni
    // une dérivée, ni une `ReadOnlyRam` exécutable du noyau ne gagne jamais
    // une projection inscriptible, dans aucun processus.
    let mut k = kernel(256);
    let root = k.root();
    let base = 0x40_0000;
    k.install_boot_image(base, 4).unwrap();
    let six = u64::from(basalte_abi::INIT_BOOT_IMAGE);
    let text = k
        .read_only_memory(
            &root,
            base,
            2,
            Rights::READ | Rights::EXECUTE | Rights::MAP | Rights::DUPLICATE,
        )
        .unwrap();
    let part = k
        .sys_memory_derive(&root, text, 1, 1, READ | MAP, 0)
        .unwrap();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    for h in [six, text, part] {
        let obj = k.lookup(&root, h).unwrap().object;
        assert_ne!(k.flags(obj) & FLAG_SEALED, 0, "scellée à la naissance");
        assert_eq!(k.r(k.source_of(obj) + M_WRITERS), 0);
        assert_eq!(
            k.sys_memory_map(&root, child, h, VA, 0, 1, R | W),
            Err(Error::AccessDenied)
        );
    }
    k.sys_memory_map(&root, child, text, VA, 0, 2, R | X)
        .unwrap();
    assert_eq!(
        k.sys_memory_protect(&root, child, VA, 2, R | W),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.translate(&cp, VA).unwrap() & 2, 0);
    // (Pas d'oracle `check` : les trames de l'image ne sont pas prises.)
    k.put(cp);
    k.put(root);
}

/// Zone XSAVE de x87, SSE et AVX (`CPUID.(0DH,0):EBX` d'un processeur
/// courant).
const XSAVE: u64 = 832;

#[test]
fn a_thread_has_an_xsave_area_aligned_on_64_bytes_paid_by_its_process() {
    let mut k = kernel(256);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let before = k.account(&root).used;
    let mut threads = Vec::new();
    let mut areas = Vec::new();
    for _ in 0..8 {
        let t = k.thread_new(&root, XSAVE).unwrap();
        let area = k.thread_xsave(&t);
        assert_eq!(area % 64, 0, "zone XSAVE mal alignée");
        assert!(
            areas
                .iter()
                .all(|&a: &u64| a + XSAVE <= area || area + XSAVE <= a)
        );
        assert_eq!(k.thread_fs_base(&t), 0);
        areas.push(area);
        threads.push(t);
    }
    assert!(k.account(&root).used > before);
    for t in threads {
        k.put_thread(t);
    }
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    for bytes in [0, 2049] {
        assert_eq!(
            k.thread_new(&root, bytes).err(),
            Some(Error::InvalidArgument)
        );
    }
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

#[test]
fn the_xsave_area_is_freed_even_when_its_owner_word_was_overwritten() {
    // `XSAVE` écrit toute la zone : rien du noyau ne doit y être rangé.
    let mut k = kernel(256);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let t = k.thread_new(&root, XSAVE).unwrap();
    let area = k.thread_xsave(&t);
    for i in 0..XSAVE / 8 {
        k.w(area + 8 * i, 0xDEAD_BEEF_0000_0000 | i);
    }
    k.put_thread(t);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

// ---- Alias du noyau des trames scellées ----

/// Trames prises de la mémoire anonyme désignée par `h`, dans l'ordre des
/// pages.
fn frames_of(k: &Kernel<TestMachine>, root: &ProcessRef, h: u64) -> Vec<u64> {
    let src = k.source_of(k.lookup(root, h).unwrap().object);
    let height = k.r(src + M_HEIGHT) as u32;
    (0..k.r(src + M_PAGES))
        .filter_map(|i| basalte_memobj::lookup(&k.machine, src + M_ROOT, height, i))
        .collect()
}

#[test]
fn sealing_takes_every_page_and_seals_each_kernel_alias_until_the_frames_are_freed() {
    let mut k = kernel(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let s = k.sys_memory_create(&root, 6, 0, 0).unwrap();
    // Une seule page projetée : le sceau prend les six.
    k.sys_memory_map(&root, me, s, VA, 2, 1, R | X).unwrap();
    let frames = frames_of(&k, &root, s);
    assert_eq!(frames.len(), 6, "toutes les pages prises au sceau");
    assert_eq!(
        k.machine.sealed,
        frames.iter().copied().collect::<BTreeSet<_>>()
    );
    // Une seconde projection exécutable ne scelle rien de plus.
    k.sys_memory_map(&root, me, s, VA + 8 * PAGE, 0, 6, R | X)
        .unwrap();
    assert_eq!(k.machine.sealed.len(), 6);
    // La mémoire meurt : chaque alias redevient inscriptible avant que sa
    // trame soit mise à zéro et rendue (la machine panique sinon).
    k.sys_memory_unmap(&root, me, VA, 16).unwrap();
    k.sys_handle_close(&root, s).unwrap();
    // Morte par pas, dans la liste de travail du démontage.
    settle(&mut k);
    assert!(k.machine.sealed.is_empty());
    for f in frames {
        assert!(k.machine.events.contains(&Event::Free(f)));
    }
    k.put(root);
}

/// Un sceau que le noyau ne peut pas finir (plus de trame pour découper
/// une grande page de la projection physique) ne projette rien ; la source
/// reste en cours de scellement (jamais plus inscriptible : un sceau
/// commencé ne se défait pas) et un nouvel appel reprend où il s'était
/// arrêté. La mort de la mémoire rend inscriptibles les alias déjà
/// scellés.
#[test]
fn a_seal_the_kernel_cannot_finish_maps_nothing_and_resumes_later() {
    let mut k = kernel(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let s = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    k.machine.seal_budget = Some(2);
    assert_eq!(
        k.sys_memory_map(&root, me, s, VA, 0, 4, R | X),
        Err(Error::OutOfMemory)
    );
    assert_eq!(k.machine.sealed.len(), 2, "le travail fait reste");
    assert_eq!(k.map_count(root.0), 0, "rien de projeté");
    // Plus jamais inscriptible.
    assert_eq!(
        k.sys_memory_map(&root, me, s, VA, 0, 4, R | W),
        Err(Error::AccessDenied)
    );
    // `memory_protect` vers l'exécution reprend le sceau, et échoue de
    // même sans rien changer.
    k.sys_memory_map(&root, me, s, VA, 0, 4, R).unwrap();
    k.machine.seal_budget = Some(1);
    assert_eq!(
        k.sys_memory_protect(&root, me, VA, 4, R | X),
        Err(Error::OutOfMemory)
    );
    assert_eq!(k.machine.sealed.len(), 3);
    assert_eq!(k.user_fault(&root, VA, R | X), Err(Error::AccessDenied));
    touch(&mut k, &root, VA, 1, R);
    assert_ne!(
        k.translate(&root, VA).unwrap() & (1 << 63),
        0,
        "pas exécutable"
    );
    k.machine.seal_budget = None;
    assert_eq!(k.sys_memory_protect(&root, me, VA, 4, R | X), Ok(4));
    assert_eq!(k.machine.sealed.len(), 4);
    // Une mémoire morte en cours de scellement rend ses alias.
    let t = k.sys_memory_create(&root, 4, 0, 0).unwrap();
    k.machine.seal_budget = Some(2);
    assert_eq!(
        k.sys_memory_map(&root, me, t, VA + 8 * PAGE, 0, 4, R | X),
        Err(Error::OutOfMemory)
    );
    assert_eq!(k.machine.sealed.len(), 6);
    k.sys_handle_close(&root, t).unwrap();
    settle(&mut k);
    assert_eq!(k.machine.sealed.len(), 4);
    k.put(root);
}

/// Le sceau prend au plus 512 pages par appel : `memory_map` exécutable
/// rend `WouldBlock` sans rien projeter tant qu'il n'est pas fini, et la
/// source n'est plus inscriptible dès le premier pas.
#[test]
fn a_seal_takes_at_most_512_pages_per_call_and_maps_nothing_until_done() {
    let pages = if cfg!(miri) { 600 } else { 1300 };
    let mut k = kernel(pages as usize + 64);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let s = k.sys_memory_create(&root, pages, 0, 0).unwrap();
    let mut calls = 0;
    loop {
        calls += 1;
        let before = k.machine.sealed.len() as u64;
        match k.sys_memory_map(&root, me, s, VA, 0, pages, R | X) {
            Ok(()) => break,
            Err(e) => assert_eq!(e, Error::WouldBlock),
        }
        assert_eq!(k.machine.sealed.len() as u64, before + 512);
        assert_eq!(k.map_count(root.0), 0, "rien de projeté");
        assert_eq!(
            k.sys_memory_map(&root, me, s, VA + (2 << 30), 0, 1, R | W),
            Err(Error::AccessDenied),
            "plus inscriptible dès le premier pas"
        );
        check(&k, &[&root]);
    }
    assert_eq!(calls, pages.div_ceil(512));
    assert_eq!(k.machine.sealed.len() as u64, pages);
    check(&k, &[&root]);
}

/// Défaut de 0.4.53 (relecture mémoire, I1) : `memory_protect` vers X
/// scellait chaque mémoire de la plage avec sa propre borne, soit jusqu'à
/// 512 pages par mémoire en un appel. Le budget est commun à l'appel :
/// au plus 512 scellements, `WouldBlock` à épuisement, puis reprise.
/// Relecture du jalon 1.5 (mémoire, M7) : une mémoire scellée en partie
/// (`M_SEALED_UPTO` au milieu, taille non multiple de 512) meurt en ne
/// descellant que les trames scellées (descellement d'une autre trame :
/// panique de la machine de test), et toutes le sont.
#[test]
fn a_partly_sealed_memory_unseals_exactly_its_sealed_frames_at_death() {
    let pages = 700;
    let mut k = kernel(pages as usize + 128);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let m = k.sys_memory_create(&root, pages, 0, 0).unwrap();
    k.sys_memory_map(&root, me, m, VA, 0, pages, R).unwrap();
    // Toutes les pages ont leur trame ; seules les 512 premières sont
    // scellées.
    touch(&mut k, &root, VA, pages, R);
    assert_eq!(
        k.sys_memory_protect(&root, me, VA, pages, R | X),
        Err(Error::WouldBlock)
    );
    assert_eq!(k.machine.sealed.len(), 512);
    let mut done = 0;
    while done < pages {
        done += k
            .sys_memory_unmap(&root, me, VA + done * PAGE, pages - done)
            .unwrap();
    }
    k.sys_handle_close(&root, m).unwrap();
    settle(&mut k);
    assert!(k.machine.sealed.is_empty(), "trames restées scellées");
    check(&k, &[&root]);
}

/// Fins de pas de sceau vues par la machine.
fn seal_ends(k: &Kernel<TestMachine>) -> usize {
    k.machine
        .events
        .iter()
        .filter(|e| matches!(e, Event::SealDone))
        .count()
}

#[test]
fn protect_to_execute_seals_at_most_512_pages_per_call_across_memories() {
    let pages = 300;
    let mut k = kernel(2 * pages as usize + 128);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    for i in 0..2 {
        let m = k.sys_memory_create(&root, pages, 0, 0).unwrap();
        k.sys_memory_map(&root, me, m, VA + i * pages * PAGE, 0, pages, R)
            .unwrap();
    }
    let (mut calls, mut done) = (0, 0);
    while done < 2 * pages {
        calls += 1;
        assert!(calls < 10);
        let before = k.machine.sealed.len() as u64;
        let ends = seal_ends(&k);
        let r = k.sys_memory_protect(&root, me, VA + done * PAGE, 2 * pages - done, R | X);
        let sealed = k.machine.sealed.len() as u64 - before;
        assert!(sealed <= 512, "appel {calls}");
        // Une fin de pas (éviction des PCID du noyau) par mémoire scellée
        // dans l'appel, jamais une par trame (relecture mémoire, M5).
        let ends = seal_ends(&k) - ends;
        assert!(
            (sealed == 0 && ends == 0) || (1..=2).contains(&ends),
            "appel {calls} : {sealed} trames, {ends} fins de pas"
        );
        match r {
            Ok(n) => done += n,
            Err(e) => assert_eq!(e, Error::WouldBlock),
        }
        check(&k, &[&root]);
    }
    assert_eq!(k.machine.sealed.len() as u64, 2 * pages);
    check(&k, &[&root]);
}

/// La mort d'une mémoire passe par la liste de travail du démontage : au
/// plus `REAP_STEP` pas (une page et les nœuds qu'elle vide, ou un
/// sous-arbre vide sauté) à chaque service ; ses trames ne reviennent
/// qu'après la dernière projection, et son compte n'est remboursé qu'à la
/// fin.
/// Relecture du jalon 1.5 (processus, M2) : les listes de travail du
/// démontage sont servies dans l'ordre d'arrivée (une mort récente ne
/// passe pas devant les anciennes), et une mémoire morte ne retient pas
/// les processus mourants (service alterné).
#[test]
fn the_teardown_serves_in_arrival_order_and_alternates_memories_and_processes() {
    let mut k = kernel(4096);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let mut kids = Vec::new();
    for _ in 0..3 {
        let h = k.sys_process_create(&root, 256, 1, 0, 0).unwrap();
        let m = k.sys_memory_create(&root, 16, 0, 0).unwrap();
        k.sys_memory_map(&root, h, m, VA, 0, 16, R).unwrap();
        k.sys_handle_close(&root, m).unwrap();
        let p = k.process_of(&root, h).unwrap();
        touch(&mut k, &p, VA, 16, R);
        kids.push((h, p));
    }
    for (h, _) in &kids {
        k.sys_process_kill(&root, *h).unwrap();
    }
    let mut order = Vec::new();
    for _ in 0..1000 {
        k.reap(0, 16);
        for (i, (_, p)) in kids.iter().enumerate() {
            if k.r(p.0 + P_REAP_PHASE) == process::PHASE_DONE && !order.contains(&i) {
                order.push(i);
            }
        }
    }
    assert_eq!(order, [0, 1, 2], "démontages dans l'ordre des morts");
    for (h, p) in kids {
        k.put(p);
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    // Une grande mémoire morte, puis un processus tué : le premier service
    // fait aussi avancer le processus.
    let pages = 600;
    let s = k.sys_memory_create(&root, pages, 0, 0).unwrap();
    k.sys_memory_map(&root, me, s, VA, 0, pages, R | W).unwrap();
    touch(&mut k, &root, VA, pages, R | W);
    k.sys_handle_close(&root, s).unwrap();
    let mut done = 0;
    while done < pages {
        done += k
            .sys_memory_unmap(&root, me, VA + done * PAGE, pages - done)
            .unwrap();
    }
    let h = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let p = k.process_of(&root, h).unwrap();
    k.sys_process_kill(&root, h).unwrap();
    assert!(k.reap(0, REAP_STEP), "la mémoire n'est pas finie");
    // Le démontage du processus a passé ses premières étapes (enfants,
    // fils) pendant que la mémoire avançait.
    assert!(
        k.r(p.0 + P_REAP_PHASE) > process::PHASE_THREADS,
        "processus retenu"
    );
    k.put(p);
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_dying_memory_returns_its_frames_by_bounded_steps() {
    let pages = if cfg!(miri) { 300 } else { 1300 };
    let mut k = kernel(pages as usize + 64);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let me = u64::from(basalte_abi::INIT_SELF);
    let s = k.sys_memory_create(&root, pages, 0, 0).unwrap();
    k.sys_memory_map(&root, me, s, VA, 0, pages, R | W).unwrap();
    touch(&mut k, &root, VA, pages, R | W);
    k.sys_handle_close(&root, s).unwrap();
    // Tenue par sa projection : rien ne part.
    assert!(!k.reap(0, REAP_STEP));
    let mut done = 0;
    while done < pages {
        done += k
            .sys_memory_unmap(&root, me, VA + done * PAGE, pages - done)
            .unwrap();
    }
    let mut calls = 0;
    let steps = k.reap_steps();
    loop {
        let free = k.machine.free_frames();
        let more = k.reap(0, REAP_STEP);
        assert!(k.machine.free_frames() - free <= 3 * REAP_STEP as usize);
        calls += 1;
        if !more {
            break;
        }
        assert_ne!(k.account(&root), start.0, "remboursée à la fin seulement");
    }
    assert!(calls > pages / REAP_STEP, "{calls} services");
    // Chaque pas qui a servi une unité est compté (`system_stats`) ; un
    // service sans travail ne l'est pas.
    assert_eq!(k.reap_steps() - steps, calls);
    assert!(!k.reap(0, REAP_STEP));
    assert_eq!(k.reap_steps() - steps, calls);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    check(&k, &[&root]);
}

/// Les projections voisines identiques (contiguës, même `Memory`, décalage
/// continu, mêmes droits et même accès) sont refusionnées après
/// `memory_protect` et `memory_map` : des coupes répétées n'épuisent pas
/// la limite des projections.
#[test]
fn neighbouring_identical_mappings_are_merged_back() {
    let mut k = kernel(256);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let me = u64::from(basalte_abi::INIT_SELF);
    let m = k.sys_memory_create(&root, 16, 0, 0).unwrap();
    let count = |k: &Kernel<TestMachine>| k.map_count(root.0);
    k.sys_memory_map(&root, me, m, VA, 0, 8, R | W).unwrap();
    touch(&mut k, &root, VA, 8, R | W);
    for i in 0..8 {
        k.sys_memory_protect(&root, me, VA + i * PAGE, 1, R)
            .unwrap();
        assert_eq!(count(&k), if i < 7 { 2 } else { 1 }, "page {i}");
    }
    for i in (0..8).step_by(2) {
        k.sys_memory_protect(&root, me, VA + i * PAGE, 1, R | W)
            .unwrap();
    }
    assert_eq!(count(&k), 8);
    k.sys_memory_protect(&root, me, VA, 8, R).unwrap();
    assert_eq!(count(&k), 1);
    // Plus de coupes que la limite des projections.
    let rounds = if cfg!(miri) {
        20
    } else {
        basalte_uspace::MAX_MAPPINGS + 8
    };
    for _ in 0..rounds {
        k.sys_memory_protect(&root, me, VA + 3 * PAGE, 1, R | W)
            .unwrap();
        k.sys_memory_protect(&root, me, VA + 3 * PAGE, 1, R)
            .unwrap();
    }
    assert_eq!(count(&k), 1);
    check(&k, &[&root]);
    // `memory_map` : la suite d'une projection, à son décalage continu,
    // la prolonge ; un décalage rompu, un autre accès ou d'autres droits
    // non.
    k.sys_memory_map(&root, me, m, VA + 8 * PAGE, 8, 2, R)
        .unwrap();
    assert_eq!(count(&k), 1);
    k.sys_memory_map(&root, me, m, VA + 10 * PAGE, 12, 1, R)
        .unwrap();
    assert_eq!(count(&k), 2, "décalage rompu");
    // Même accès, droits permis différents (l'accès différent est éprouvé
    // par `memory_protect` ci-dessus).
    let ro = k.sys_handle_duplicate(&root, m, READ | MAP, 0, 0).unwrap();
    k.sys_memory_map(&root, me, ro, VA + 11 * PAGE, 13, 1, R)
        .unwrap();
    assert_eq!(count(&k), 3, "autres droits");
    k.sys_memory_map(&root, me, m, VA + 12 * PAGE, 14, 1, R)
        .unwrap();
    assert_eq!(count(&k), 4, "autres droits");
    // Les pages relues par la projection fusionnée : même trame qu'avant.
    let frame = k.translate(&root, VA + 9 * PAGE);
    k.sys_memory_protect(&root, me, VA + 9 * PAGE, 1, R)
        .unwrap();
    assert_eq!(k.translate(&root, VA + 9 * PAGE), frame);
    check(&k, &[&root]);
    let mut done = 0;
    while done < 13 {
        done += k
            .sys_memory_unmap(&root, me, VA + done * PAGE, 13 - done)
            .unwrap();
    }
    assert_eq!(count(&k), 0);
    for h in [ro, m] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
}

// ---- Fils : thread_create, files d'exécution (jalon 1.5, tâche 6) ----

fn spec(entry: u64, stack: u64) -> basalte_abi::ThreadSpec {
    basalte_abi::ThreadSpec {
        version: basalte_abi::THREAD_SPEC_VERSION,
        entry,
        stack,
        ..Default::default()
    }
}

#[test]
fn thread_create_validates_every_field_of_its_spec() {
    let mut k = kernel(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let good = spec(VA, VA + 16 * PAGE);
    let top = basalte_uspace::USER_TOP;
    let cases = [
        (
            basalte_abi::ThreadSpec { version: 2, ..good },
            Error::InvalidArgument,
        ),
        (spec(0, VA), Error::InvalidArgument),
        (spec(top, VA), Error::InvalidArgument),
        (spec(0xFFFF_8000_0000_0000, VA), Error::InvalidArgument),
        (spec(VA, VA + 8), Error::InvalidArgument),
        (spec(VA, top + 16), Error::InvalidArgument),
        (spec(VA, 0), Error::InvalidArgument),
        (
            basalte_abi::ThreadSpec {
                fs_base: 0x0000_8000_0000_0000,
                ..good
            },
            Error::InvalidArgument,
        ),
        (
            basalte_abi::ThreadSpec {
                fs_base: u64::MAX,
                ..good
            },
            Error::InvalidArgument,
        ),
        (
            basalte_abi::ThreadSpec {
                handles: 7 << 32,
                ..good
            },
            Error::InvalidArgument,
        ),
        (
            basalte_abi::ThreadSpec {
                handles: 7 << 32,
                end_bits: 1,
                ..good
            },
            Error::InvalidHandle,
        ),
        (
            basalte_abi::ThreadSpec {
                end_bits: 1,
                ..good
            },
            Error::InvalidArgument,
        ),
        (
            basalte_abi::ThreadSpec {
                handles: 0x7777,
                ..good
            },
            Error::InvalidHandle,
        ),
    ];
    let before = k.account(&root);
    for (bad, error) in cases {
        assert_eq!(
            k.sys_thread_create(&root, me, &bad, 64).err(),
            Some(error),
            "{bad:?}"
        );
    }
    assert_eq!(k.account(&root), before, "rien débité par un refus");
    // `fs_base` au sommet de la moitié basse : permis.
    let tls = basalte_abi::ThreadSpec {
        fs_base: 0x0000_7FFF_FFFF_F000,
        ..good
    };
    let (h, t) = k.sys_thread_create(&root, me, &tls, 64).unwrap();
    assert_eq!(k.thread_fs_base(&t), tls.fs_base);
    assert_eq!(k.lookup(&root, h).unwrap().object, t.0);
    assert!(k.thread_finished(t));
    k.sys_handle_close(&root, h).unwrap();
    assert_eq!(k.account(&root), before);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn thread_create_needs_map_on_itself_and_manage_on_another_process() {
    let mut k = kernel(512);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 2, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let good = spec(VA, VA + 16 * PAGE);
    let map_only = k
        .sys_handle_duplicate(&root, child, READ | MAP, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_thread_create(&root, map_only, &good, 64).err(),
        Some(Error::AccessDenied)
    );
    let (h, t) = k.sys_thread_create(&root, child, &good, 64).unwrap();
    // Payé par l'enfant ; la poignée est chez l'appelant.
    assert!(k.account(&cp).used > 0);
    assert!(k.lookup(&root, h).is_ok());
    // Le fil compte parmi ceux de l'enfant.
    assert_eq!(k.r(cp.0 + P_THREADS), 1);
    assert!(k.thread_finished(t));
    k.sys_handle_close(&root, h).unwrap();
    check(&k, &[&root, &cp]);
    k.put(cp);
    k.put(root);
}

#[test]
fn a_message_buffer_is_held_with_its_page_until_the_thread_ends() {
    let mut k = kernel(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let m = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    let ro = k.sys_memory_derive(&root, m, 0, 2, READ | MAP, 0).unwrap();
    let with = |h: u64, page: u64| basalte_abi::ThreadSpec {
        handles: h,
        message_page: page,
        ..spec(VA, VA + 16 * PAGE)
    };
    assert_eq!(
        k.sys_thread_create(&root, me, &with(ro, 0), 64).err(),
        Some(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_thread_create(&root, me, &with(m, 2), 64).err(),
        Some(Error::InvalidArgument)
    );
    let (h, t) = k.sys_thread_create(&root, me, &with(m, 1), 64).unwrap();
    let mem = k.lookup(&root, m).unwrap().object;
    // La mémoire vit par le fil, poignées fermées ; sa page est prise.
    k.sys_handle_close(&root, m).unwrap();
    k.sys_handle_close(&root, ro).unwrap();
    assert_eq!(k.r(t.0 + T_MSG_MEM), mem);
    assert_ne!(k.r(t.0 + T_MSG_FRAME), 0);
    assert!(k.machine.is_taken(k.r(t.0 + T_MSG_FRAME)));
    let frame = k.r(t.0 + T_MSG_FRAME);
    k.thread_finished(t);
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    assert!(
        k.machine.events.contains(&Event::Free(frame)),
        "page rendue avec le fil"
    );
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn the_first_thread_of_init_takes_a_message_buffer_once_under_the_same_rules() {
    let mut k = kernel(256);
    let root = k.root();
    let m = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    let ro = k.sys_memory_derive(&root, m, 0, 2, READ | MAP, 0).unwrap();
    let t = k.thread_new(&root, XSAVE).unwrap();
    assert_eq!(
        k.thread_set_messages(&root, &t, ro, 0).err(),
        Some(Error::AccessDenied)
    );
    assert_eq!(
        k.thread_set_messages(&root, &t, m, 2).err(),
        Some(Error::InvalidArgument)
    );
    assert_eq!(k.r(t.0 + T_MSG_MEM), 0);
    k.thread_set_messages(&root, &t, m, 1).unwrap();
    assert_eq!(
        k.thread_set_messages(&root, &t, m, 0).err(),
        Some(Error::BadState)
    );
    let mem = k.lookup(&root, m).unwrap().object;
    k.sys_handle_close(&root, m).unwrap();
    k.sys_handle_close(&root, ro).unwrap();
    assert_eq!(k.r(t.0 + T_MSG_MEM), mem);
    let frame = k.r(t.0 + T_MSG_FRAME);
    assert!(frame != 0 && k.machine.is_taken(frame));
    k.thread_finished(t);
    settle(&mut k);
    assert!(
        k.machine.events.contains(&Event::Free(frame)),
        "page rendue avec le fil"
    );
    check(&k, &[&root]);
    k.put(root);
}

/// Relecture du jalon 1.5 (processus, M3) : un `thread_create` refusé
/// faute de place dans la table de l'appelant ne tue pas la cible démarrée
/// sans fil, et rend tout ce qu'il a pris.
#[test]
fn a_thread_create_refused_by_the_caller_table_leaves_the_target_alive() {
    let mut k = kernel(1024);
    let root = k.root();
    let h = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let p = k.process_of(&root, h).unwrap();
    let account = k.account(&p);
    // Table de l'appelant pleine : plus aucune case neuve, aucune libre.
    let next = k.r(root.0 + P_NEXT_INDEX);
    k.w(root.0 + P_NEXT_INDEX, u64::from(MAX_HANDLE_INDEX) + 1);
    assert_eq!(k.r(root.0 + P_FREE_SLOT), 0);
    assert_eq!(
        k.sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
            .map(|_| ()),
        Err(Error::TableFull)
    );
    k.w(root.0 + P_NEXT_INDEX, next);
    settle(&mut k);
    assert_eq!(k.state(p.0), PROCESS_RUNNING, "cible tuée par l'échec");
    assert_eq!(k.r(p.0 + P_THREADS), 0);
    assert_eq!(k.account(&p), account, "fil rendu");
    check(&k, &[&root, &p]);
    k.put(p);
}

#[test]
fn threads_are_elected_by_band_then_arrival_and_a_dying_process_never_runs() {
    let mut k = kernel(1024);
    let root = k.root();
    let make = |k: &mut Kernel<TestMachine>, band: u64| {
        let h = k.sys_process_create(&root, 64, band, 0, 0).unwrap();
        let (_, t) = k
            .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
            .unwrap();
        k.sys_process_start(&root, 0, h).unwrap();
        (k.process_of(&root, h).unwrap(), t)
    };
    let (p3, a3) = make(&mut k, 3);
    let (p1, a1) = make(&mut k, 1);
    let (p2, a2) = make(&mut k, 2);
    let ids = [a3.0, a1.0, a2.0];
    for t in [a3, a1, a2] {
        k.thread_ready(0, t);
    }
    let t = k.thread_pick(0).unwrap();
    assert_eq!(t.0, ids[1], "bande 1 d'abord");
    // Le courant (bande 1) ne cède pas à des bandes moins prioritaires.
    assert!(!k.thread_preempt_at_tick(0, &t));
    // Le processus de bande 2 meurt : son fil est fini sans être élu.
    let probe = k.thread_pick(0).unwrap();
    assert_eq!(probe.0, ids[2]);
    k.thread_process_ends(&probe, End::Exited(0));
    k.thread_ready(0, probe);
    let next = k.thread_pick(0).unwrap();
    assert_eq!(next.0, ids[0], "le fil du mourant est passé");
    assert_eq!(k.r(p2.0 + P_THREADS), 0);
    assert_eq!(k.thread_pick(0), None);
    // La racine ne meurt jamais par ce chemin.
    let me = u64::from(basalte_abi::INIT_SELF);
    let (rh, rt) = k
        .sys_thread_create(&root, me, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    assert!(k.thread_in_root(&rt));
    k.thread_process_ends(&rt, End::Exited(0));
    assert_eq!(k.state(root.0), PROCESS_RUNNING);
    // Au battement, un fil prêt plus prioritaire (racine : bande 0) fait
    // céder le courant (bande 3).
    k.thread_ready(0, rt);
    assert!(k.thread_preempt_at_tick(0, &next));
    k.thread_drain(0);
    for t in [t, next] {
        k.thread_finished(t);
    }
    k.sys_handle_close(&root, rh).unwrap();
    check(&k, &[&root, &p1, &p2, &p3]);
    for p in [p1, p2, p3] {
        k.put(p);
    }
    k.put(root);
}

#[test]
fn thread_set_tls_refuses_a_non_canonical_or_kernel_base() {
    let mut k = kernel(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let (h, t) = k
        .sys_thread_create(&root, me, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    for bad in [0x0000_8000_0000_0000, 0xFFFF_8000_0000_0000, u64::MAX] {
        assert_eq!(k.thread_set_tls(&t, bad), Err(Error::InvalidArgument));
    }
    k.thread_set_tls(&t, 0x1234_5000).unwrap();
    assert_eq!(k.thread_fs_base(&t), 0x1234_5000);
    k.thread_finished(t);
    k.sys_handle_close(&root, h).unwrap();
    k.put(root);
}

/// Trois fils du processus racine, pour les attentes.
fn three_threads(k: &mut Kernel<TestMachine>, root: &ProcessRef) -> Vec<(u64, ThreadRef)> {
    let me = u64::from(basalte_abi::INIT_SELF);
    (0..3)
        .map(|_| {
            k.sys_thread_create(root, me, &spec(VA, VA + 16 * PAGE), 64)
                .unwrap()
        })
        .collect()
}

#[test]
fn notify_and_wait_serve_waiters_in_order_of_arrival_with_all_bits_present() {
    let mut k = kernel(256);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    // Bits présents : rendus et effacés tout de suite ; puis rien.
    k.sys_notify(&root, 0, n, 0b101).unwrap();
    k.sys_notify(&root, 0, n, 0b010).unwrap();
    assert_eq!(k.sys_wait(&root, n, 0), Ok(Waited::Bits(0b111)));
    assert_eq!(k.sys_wait(&root, n, 0), Err(Error::WouldBlock));
    // Droits : `SEND` pour `notify`, `RECEIVE` pour `wait`.
    let send = k.sys_handle_duplicate(&root, n, SEND, 0, 0).unwrap();
    let recv = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    assert_eq!(k.sys_wait(&root, send, 0), Err(Error::AccessDenied));
    assert_eq!(k.sys_notify(&root, 0, recv, 1), Err(Error::AccessDenied));
    assert_eq!(k.sys_notify(&root, 0, 0xDEAD, 1), Err(Error::InvalidHandle));
    // Trois fils attendent dans l'ordre 0, 1, 2.
    let mut threads = three_threads(&mut k, &root);
    let ids: Vec<u64> = threads.iter().map(|(_, t)| t.0).collect();
    for (_, t) in threads.drain(..) {
        let Ok(Waited::Block(b)) = k.sys_wait(&root, recv, NO_DEADLINE) else {
            panic!("attente attendue");
        };
        k.thread_block(0, t, b);
    }
    assert_eq!(k.thread_pick(0), None, "aucun fil prêt");
    // Chaque `notify` réveille le premier arrivé, qui reçoit tous les bits.
    k.sys_notify(&root, 0, send, 0b1).unwrap();
    k.sys_notify(&root, 0, send, 0b10).unwrap();
    let first = k.thread_pick(0).unwrap();
    let second = k.thread_pick(0).unwrap();
    assert_eq!((first.0, second.0), (ids[0], ids[1]));
    assert_eq!(k.thread_pick(0), None);
    assert_eq!(k.thread_take_result(&first), Some((SUCCESS_CODE, 0b1)));
    assert_eq!(k.thread_take_result(&first), None);
    assert_eq!(k.thread_take_result(&second), Some((SUCCESS_CODE, 0b10)));
    // Bits nuls : rien ne se réveille.
    k.sys_notify(&root, 0, send, 0).unwrap();
    assert_eq!(k.thread_pick(0), None);
    // La notification, poignées fermées, vit tant qu'un fil l'attend.
    for h in [n, send, recv] {
        k.sys_handle_close(&root, h).unwrap();
    }
    let obj = k.r(ids[2] + T_WAIT_ON);
    assert_ne!(obj, 0);
    assert_eq!(k.otype(obj), ObjectType::Notification as u64);
    k.signal(0, obj, 0b100);
    let third = k.thread_pick(0).unwrap();
    assert_eq!(third.0, ids[2]);
    for t in [first, second, third] {
        k.thread_finished(t);
    }
    check(&k, &[&root]);
    k.put(root);
}

const SUCCESS_CODE: u64 = basalte_abi::SUCCESS;

#[test]
fn a_deadline_is_never_served_early_and_at_most_one_tick_late() {
    let mut k = kernel(256);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let tick = basalte_sched::TICK_NS;
    let mut threads = three_threads(&mut k, &root);
    let ids: Vec<u64> = threads.iter().map(|(_, t)| t.0).collect();
    // Échéances : 3,5 battements, 7 battements pile, pas d'échéance.
    for ((_, t), deadline) in threads
        .drain(..)
        .zip([3 * tick + tick / 2, 7 * tick, NO_DEADLINE])
    {
        let Ok(Waited::Block(b)) = k.sys_wait(&root, n, deadline) else {
            panic!("attente attendue");
        };
        k.thread_block(0, t, b);
    }
    // Battement 3 : 3,5 n'est pas atteint.
    k.thread_tick(0, 3);
    assert_eq!(k.thread_pick(0), None, "jamais en avance");
    k.thread_tick(0, 4);
    let a = k.thread_pick(0).unwrap();
    assert_eq!(a.0, ids[0]);
    assert_eq!(k.thread_take_result(&a), Some((Error::TimedOut.code(), 0)));
    k.thread_tick(0, 6);
    assert_eq!(k.thread_pick(0), None);
    k.thread_tick(0, 7);
    let b = k.thread_pick(0).unwrap();
    assert_eq!(b.0, ids[1]);
    // Sortis de la liste d'attente : un `notify` sert le troisième seul.
    k.sys_notify(&root, 0, n, 1).unwrap();
    let c = k.thread_pick(0).unwrap();
    assert_eq!(c.0, ids[2]);
    assert_eq!(k.thread_take_result(&c), Some((SUCCESS_CODE, 1)));
    // Réveillé par `notify` avant son échéance : retiré de la roue.
    let mut more = three_threads(&mut k, &root);
    let (_, d) = more.remove(0);
    let did = d.0;
    let Ok(Waited::Block(bl)) = k.sys_wait(&root, n, 20 * tick) else {
        panic!("attente attendue");
    };
    k.thread_block(0, d, bl);
    k.sys_notify(&root, 0, n, 2).unwrap();
    let d = k.thread_pick(0).unwrap();
    assert_eq!(d.0, did);
    k.thread_tick(0, 100);
    assert_eq!(k.thread_pick(0), None, "plus dans la roue");
    for t in [a, b, c, d] {
        k.thread_finished(t);
    }
    for (_, t) in more {
        k.thread_finished(t);
    }
    k.sys_handle_close(&root, n).unwrap();
    check(&k, &[&root]);
    k.put(root);
}

/// Repos sans fin (archive `dist`) : seule une échéance inscrite dans une
/// roue du cœur peut encore réveiller un fil sans interruption de
/// périphérique ; une attente sans échéance n'en inscrit aucune.
#[test]
fn deadlines_armed_tells_whether_a_wheel_of_the_core_holds_a_deadline() {
    let mut k = kernel(256);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    assert!(!k.deadlines_armed());
    let mut threads = three_threads(&mut k, &root);
    let (_, forever) = threads.remove(0);
    let Ok(Waited::Block(b)) = k.sys_wait(&root, n, NO_DEADLINE) else {
        panic!("attente attendue");
    };
    k.thread_block(0, forever, b);
    assert!(!k.deadlines_armed(), "aucune échéance inscrite");
    let (_, timed) = threads.remove(0);
    let Ok(Waited::Block(b)) = k.sys_wait(&root, n, 2 * basalte_sched::TICK_NS) else {
        panic!("attente attendue");
    };
    k.thread_block(0, timed, b);
    assert!(k.deadlines_armed());
    k.thread_tick(0, 2);
    let timed = k.thread_pick(0).unwrap();
    assert!(!k.deadlines_armed(), "échéance servie");
    k.sys_notify(&root, 0, n, 1).unwrap();
    let forever = k.thread_pick(0).unwrap();
    for t in [timed, forever] {
        k.thread_finished(t);
    }
    for (_, t) in threads {
        k.thread_finished(t);
    }
    k.sys_handle_close(&root, n).unwrap();
    k.put(root);
}

#[test]
fn system_stats_needs_read_on_an_interrupt_root_and_a_served_cpu() {
    let mut k = kernel(256);
    let root = k.root();
    k.install_interrupt_root(33, 35, 0).unwrap();
    let irq_root = u64::from(basalte_abi::INIT_INTERRUPT_ROOT);
    assert_eq!(k.sys_system_stats(&root, irq_root, 0, 0), Ok(()));
    assert_eq!(
        k.sys_system_stats(&root, irq_root, 0, basalte_abi::SYSTEM_STATS_SCHED),
        Ok(())
    );
    assert_eq!(
        k.sys_system_stats(&root, irq_root, 0, basalte_abi::SYSTEM_STATS_SCHED + 1),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        k.sys_system_stats(&root, irq_root, 1, 0),
        Err(Error::InvalidArgument)
    );
    let read = k.sys_handle_duplicate(&root, irq_root, READ, 0, 0).unwrap();
    assert_eq!(k.sys_system_stats(&root, read, 0, 0), Ok(()));
    let none = k.sys_handle_duplicate(&root, irq_root, 0, 0, 0).unwrap();
    assert_eq!(
        k.sys_system_stats(&root, none, 0, 0),
        Err(Error::AccessDenied)
    );
    let vector = k.sys_interrupt_create(&root, irq_root, 0).unwrap();
    assert_eq!(
        k.sys_system_stats(&root, vector, 0, 0),
        Err(Error::InvalidArgument)
    );
    let n = k.sys_notification_create(&root).unwrap();
    assert_eq!(k.sys_system_stats(&root, n, 0, 0), Err(Error::WrongType));
    k.put(root);
}

#[test]
fn a_wake_in_a_more_urgent_band_makes_the_current_thread_yield() {
    let mut k = kernel(256);
    let root = k.root();
    let h = k.sys_process_create(&root, 64, 3, 0, 0).unwrap();
    let (_, current) = k
        .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    let n = k.sys_notification_create(&root).unwrap();
    let mut threads = three_threads(&mut k, &root);
    let (_, w) = threads.remove(0);
    let Ok(Waited::Block(b)) = k.sys_wait(&root, n, NO_DEADLINE) else {
        panic!("attente attendue");
    };
    k.thread_block(0, w, b);
    assert!(!k.thread_should_yield(0, &current));
    k.sys_notify(&root, 0, n, 1).unwrap();
    // Bande 0 réveillée, bande 3 courante : elle cède.
    assert!(k.thread_should_yield(0, &current));
    // À bande égale, un réveil ne fait pas céder.
    let (_, same) = threads.remove(0);
    assert!(!k.thread_should_yield(0, &same));
    let w = k.thread_pick(0).unwrap();
    for t in [w, same, current] {
        k.thread_finished(t);
    }
    for (_, t) in threads {
        k.thread_finished(t);
    }
    k.put(root);
}

#[test]
fn after_a_call_a_thread_resumes_yields_or_ends_and_ending_comes_first() {
    let mut k = kernel(256);
    let root = k.root();
    let h = k.sys_process_create(&root, 64, 3, 0, 0).unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let (_, t) = k
        .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_ready(0, t);
    let current = k.thread_pick(0).unwrap();
    assert_eq!(k.thread_after_call(0, &current), AfterCall::Resume);
    // Un fil de la bande 0 prêt : le fil courant (bande 3) cède.
    let (_, urgent) = k
        .sys_thread_create(
            &root,
            u64::from(basalte_abi::INIT_SELF),
            &spec(VA, VA + 16 * PAGE),
            64,
        )
        .unwrap();
    k.thread_ready(0, urgent);
    assert_eq!(k.thread_after_call(0, &current), AfterCall::Yield);
    // Son processus meurt pendant l'appel (comme `process_kill` de
    // lui-même) : il ne reprend pas, même si un autre fil attend.
    k.sys_process_kill(&root, h).unwrap();
    assert_eq!(k.thread_after_call(0, &current), AfterCall::End);
    k.thread_finished(current);
    let urgent = k.thread_pick(0).unwrap();
    k.thread_finished(urgent);
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    k.put(root);
}

#[test]
fn a_thread_signals_its_end_notification_when_it_finishes() {
    let mut k = kernel(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let n = k.sys_notification_create(&root).unwrap();
    let recv = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    let with_end = |h: u64, bits: u64| basalte_abi::ThreadSpec {
        handles: h << 32,
        end_bits: bits,
        ..spec(VA, VA + 16 * PAGE)
    };
    // `SEND` exigé ; bits nuls refusés.
    assert_eq!(
        k.sys_thread_create(&root, me, &with_end(recv, 1), 64).err(),
        Some(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_thread_create(&root, me, &with_end(n, 0), 64).err(),
        Some(Error::InvalidArgument)
    );
    let (h, t) = k
        .sys_thread_create(&root, me, &with_end(n, 0b100), 64)
        .unwrap();
    // La notification vit tant que le fil la tient, poignées fermées.
    k.sys_handle_close(&root, n).unwrap();
    assert_eq!(k.sys_wait(&root, recv, 0), Err(Error::WouldBlock));
    k.thread_finished(t);
    // Le fil était le dernier à pouvoir la signaler : ses bits, et
    // orpheline (0.35.0, P1).
    assert_eq!(
        k.sys_wait(&root, recv, 0),
        Ok(Waited::Bits(0b100 | basalte_abi::NOTIFY_ORPHANED))
    );
    k.sys_handle_close(&root, recv).unwrap();
    k.sys_handle_close(&root, h).unwrap();
    check(&k, &[&root]);
    k.put(root);
}

// ---- Cycle de vie des processus (tâche 7) ----

/// État de `p` lu par `process_status` depuis la racine : (état, cause et
/// vecteur, code).
fn status(k: &mut Kernel<TestMachine>, root: &ProcessRef, h: u64) -> (u64, u64, u64) {
    let s = k.sys_process_status(root, h).unwrap();
    (s.state & 0xFF, s.state >> 8, s.code)
}

#[test]
fn a_thread_of_a_created_process_waits_for_process_start() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 32, 1, 0, 0).unwrap();
    let (th, t) = k
        .sys_thread_create(&root, child, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_ready(0, t);
    assert_eq!(k.thread_pick(0), None, "attend process_start");
    assert_eq!(status(&mut k, &root, child), (PROCESS_CREATED, 0, 0));
    let read = k
        .sys_handle_duplicate(&root, child, READ | DUP, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_process_start(&root, 0, read),
        Err(Error::AccessDenied)
    );
    k.sys_process_start(&root, 0, child).unwrap();
    assert_eq!(status(&mut k, &root, child).0, PROCESS_RUNNING);
    assert_eq!(k.sys_process_start(&root, 0, child), Err(Error::BadState));
    let t = k.thread_pick(0).expect("élu une fois démarré");
    assert_eq!(k.thread_pick(0), None);
    // La fin de son dernier fil finit le processus : `Exited(0)`.
    assert!(k.thread_finished(t));
    assert_eq!(
        status(&mut k, &root, child),
        (PROCESS_DYING, CAUSE_EXITED, 0)
    );
    settle(&mut k);
    assert_eq!(status(&mut k, &root, child).0, PROCESS_DEAD);
    assert_eq!(
        k.lookup(&root, th),
        Err(Error::InvalidHandle),
        "les poignées d'un fil d'un mort sont fermées : son compte se vide"
    );
    k.sys_handle_close(&root, read).unwrap();
    k.sys_handle_close(&root, child).unwrap();
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn process_grant_copies_a_handle_into_a_created_child_only() {
    let mut k = kernel(256);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let child = k.sys_process_create(&root, 32, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let n = k.sys_notification_create(&root).unwrap();
    let plain = k.sys_handle_duplicate(&root, n, SEND, 0, 0).unwrap();
    assert_eq!(
        k.sys_process_grant(&root, child, plain, SEND),
        Err(Error::AccessDenied),
        "DUPLICATE exigé sur h"
    );
    let send_dup = k.sys_handle_duplicate(&root, n, SEND | DUP, 0, 0).unwrap();
    assert_eq!(
        k.sys_process_grant(&root, child, send_dup, RECEIVE),
        Err(Error::AccessDenied),
        "droits au-delà de ceux de h"
    );
    let read = k
        .sys_handle_duplicate(&root, child, READ | DUP, 0, 0)
        .unwrap();
    assert_eq!(
        k.sys_process_grant(&root, read, n, SEND),
        Err(Error::AccessDenied),
        "MANAGE exigé sur proc"
    );
    let there = k.sys_process_grant(&root, child, n, SEND).unwrap();
    let cap = k.lookup(&cp, there).unwrap();
    assert_eq!(
        (cap.otype, cap.rights),
        (ObjectType::Notification, Rights::SEND)
    );
    k.sys_process_start(&root, 0, child).unwrap();
    assert_eq!(
        k.sys_process_grant(&root, child, n, SEND),
        Err(Error::BadState)
    );
    for h in [n, plain, send_dup, read, child] {
        k.sys_handle_close(&root, h).unwrap();
    }
    k.put(cp);
    settle(&mut k);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

#[test]
fn a_dead_process_signals_its_end_notification_once_its_quota_is_back() {
    let mut k = kernel(512);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let n = k.sys_notification_create(&root).unwrap();
    let recv = k.sys_handle_duplicate(&root, n, RECEIVE, 0, 0).unwrap();
    assert_eq!(
        k.sys_process_create(&root, 32, 1, recv, 1),
        Err(Error::AccessDenied),
        "SEND exigé"
    );
    assert_eq!(
        k.sys_process_create(&root, 32, 1, 0, 1),
        Err(Error::InvalidArgument)
    );
    let child = k.sys_process_create(&root, 64, 1, n, 0b100).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    // L'enfant a de quoi démonter : des poignées et des tables.
    for _ in 0..100 {
        k.sys_notification_create(&cp).unwrap();
    }
    let m = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    for g in 0..4 {
        k.sys_memory_map(&root, child, m, VA + g * (1 << 30), 0, 1, R)
            .unwrap();
    }
    k.put(cp);
    // Un fil de la racine attend la fin.
    let me = u64::from(basalte_abi::INIT_SELF);
    let (wh, w) = k
        .sys_thread_create(&root, me, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    let Ok(Waited::Block(b)) = k.sys_wait(&root, recv, NO_DEADLINE) else {
        panic!("attente attendue");
    };
    k.thread_block(0, w, b);
    k.sys_process_kill(&root, child).unwrap();
    assert_eq!(
        status(&mut k, &root, child),
        (PROCESS_DYING, CAUSE_KILLED, EXIT_KILLED)
    );
    assert_eq!(k.sys_process_kill(&root, child), Ok(()), "déjà mourant");
    // Par pas : chacun borné, la notification seulement à la fin.
    let mut steps = 0;
    loop {
        k.machine.events.clear();
        let more = k.reap(0, REAP_STEP);
        let frees = k
            .machine
            .events
            .iter()
            .filter(|e| matches!(e, Event::Free(_)))
            .count();
        assert!(frees as u64 <= REAP_STEP, "{frees} trames en un pas");
        steps += 1;
        if !more {
            break;
        }
        assert_eq!(status(&mut k, &root, child).0, PROCESS_DYING);
        assert_eq!(k.thread_pick(0), None, "pas de fin avant Dead");
    }
    assert!(steps > 4, "{steps} pas");
    assert_eq!(status(&mut k, &root, child).0, PROCESS_DEAD);
    assert_eq!(k.account(&root).reserved, 0, "quota revenu");
    let w = k.thread_pick(0).expect("réveillé à Dead");
    assert_eq!(k.thread_take_result(&w), Some((0, 0b100)));
    k.thread_finished(w);
    for h in [wh, n, recv, m, child] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

#[test]
fn the_threads_of_a_dying_process_leave_their_queue_and_their_wait() {
    let mut k = kernel(512);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    k.sys_process_start(&root, 0, child).unwrap();
    let n = k.sys_notification_create(&cp).unwrap();
    let mut handles = Vec::new();
    for _ in 0..3 {
        let (h, t) = k
            .sys_thread_create(&root, child, &spec(VA, VA + 16 * PAGE), 64)
            .unwrap();
        handles.push(h);
        k.thread_ready(0, t);
    }
    // Le premier attend avec échéance, le second sans, le troisième est en
    // file.
    for deadline in [5 * basalte_sched::TICK_NS, NO_DEADLINE] {
        let t = k.thread_pick(0).unwrap();
        let Ok(Waited::Block(b)) = k.sys_wait(&cp, n, deadline) else {
            panic!("attente attendue");
        };
        k.thread_block(0, t, b);
    }
    k.put(cp);
    k.sys_process_kill(&root, child).unwrap();
    settle(&mut k);
    assert_eq!(status(&mut k, &root, child).0, PROCESS_DEAD);
    // Ni file, ni roue, ni poignée de fil.
    assert_eq!(k.thread_pick(0), None);
    k.thread_tick(0, 100);
    assert_eq!(k.thread_pick(0), None);
    for h in handles {
        assert_eq!(k.lookup(&root, h), Err(Error::InvalidHandle));
    }
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

/// Défaut de 0.4.53 (relecture, C1) : un fil sorti sans finir garde son
/// état étendu chargé ; son processus meurt par le démontage d'un ancêtre,
/// et sa zone XSAVE revenait au slab sans que la machine le sache (le
/// rangement suivant écrivait dans la case rendue). Chaque zone d'un fil
/// fini doit être oubliée avant qu'une trame ne revienne.
#[test]
fn a_reaped_thread_state_is_forgotten_before_its_area_returns() {
    let mut k = kernel(1024);
    let root = k.root();
    // racine → D → X, un fil de X en file (sorti au battement).
    let d = k.sys_process_create(&root, 200, 1, 0, 0).unwrap();
    let dp = k.process_of(&root, d).unwrap();
    k.sys_process_start(&root, 0, d).unwrap();
    let x = k.sys_process_create(&dp, 64, 1, 0, 0).unwrap();
    let (_, xt) = k
        .sys_thread_create(&dp, x, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.sys_process_start(&dp, 0, x).unwrap();
    let area = k.thread_xsave(&xt);
    k.thread_ready(0, xt);
    k.machine.events.clear();
    k.sys_process_kill(&root, d).unwrap();
    settle(&mut k);
    assert_forgotten_first(&k, area);
    k.put(dp);
    k.sys_handle_close(&root, d).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Même défaut par l'élection : le fil en file d'un processus qui vient de
/// mourir est fini par `thread_pick`, sa zone oubliée avant d'être rendue.
#[test]
fn a_thread_finished_by_the_election_has_its_state_forgotten() {
    let mut k = kernel(512);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let (th, t) = k
        .sys_thread_create(&root, child, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.sys_process_start(&root, 0, child).unwrap();
    let area = k.thread_xsave(&t);
    k.thread_ready(0, t);
    k.sys_process_kill(&root, child).unwrap();
    k.machine.events.clear();
    assert_eq!(k.thread_pick(0), None);
    // La poignée du fil le garde : sa zone part avec la dernière référence.
    for h in [th, child] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    assert_forgotten_first(&k, area);
    check(&k, &[&root]);
    k.put(root);
}

/// La zone `area` a été oubliée, avant le retour de sa trame s'il a eu lieu.
fn assert_forgotten_first(k: &Kernel<TestMachine>, area: u64) {
    let ev = &k.machine.events;
    let forgotten = ev.iter().position(|&e| e == Event::ThreadState(area));
    let page_back = ev
        .iter()
        .position(|&e| e == Event::Free(area & !(PAGE - 1)));
    assert!(
        forgotten.is_some(),
        "zone {area:#x} jamais oubliée : {ev:?}"
    );
    assert!(page_back.is_none_or(|back| forgotten < Some(back)));
}

/// Défaut de 0.4.53 (relecture, I1) : le démontage n'était servi qu'aux
/// élections ; un fil qui calcule seul, sans appel, l'arrêtait. Chaque
/// battement en sert un pas : un processus tué meurt sans aucune élection.
#[test]
fn the_teardown_progresses_on_ticks_without_any_election() {
    let mut k = kernel(1024);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let m = k.sys_memory_create(&root, 8, 0, 0).unwrap();
    k.sys_memory_map(&root, child, m, VA, 0, 8, R | W).unwrap();
    k.sys_process_kill(&root, child).unwrap();
    let mut ticks = 0;
    while status(&mut k, &root, child).0 != PROCESS_DEAD {
        ticks += 1;
        assert!(ticks < 1000, "démontage arrêté sans élection");
        k.served_at_tick(0, ticks);
    }
    assert!(ticks > 1, "démontage d'un seul pas : test sans objet");
    for h in [child, m] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Même relecture : le fil courant d'un processus qui meurt cède au
/// battement même seul prêt (l'élection le finit), au lieu de calculer
/// sans fin pendant que son démontage l'attend.
#[test]
fn a_running_thread_of_a_dying_process_yields_at_the_tick() {
    let mut k = kernel(512);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let (th, t) = k
        .sys_thread_create(&root, child, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.sys_process_start(&root, 0, child).unwrap();
    k.thread_ready(0, t);
    let t = k.thread_pick(0).unwrap();
    assert!(!k.thread_preempt_at_tick(0, &t), "seul prêt, il reprend");
    k.sys_process_kill(&root, child).unwrap();
    assert!(k.thread_preempt_at_tick(0, &t));
    k.thread_ready(0, t);
    assert_eq!(k.thread_pick(0), None);
    for h in [th, child] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Enfant démarré de la racine dont `threads` fils attendent, dans
/// l'ordre, la notification `n` de la racine (poignée donnée par
/// `process_grant`) jusqu'à `deadline` : (poignée de l'enfant, ses fils).
fn waiting_child(
    k: &mut Kernel<TestMachine>,
    root: &ProcessRef,
    n: u64,
    threads: usize,
    deadline: u64,
) -> (u64, Vec<u64>) {
    let child = k.sys_process_create(root, 512, 1, 0, 0).unwrap();
    let granted = k.sys_process_grant(root, child, n, RECEIVE).unwrap();
    k.sys_process_start(root, 0, child).unwrap();
    let cp = k.process_of(root, child).unwrap();
    let mut ts = Vec::new();
    for _ in 0..threads {
        let (h, t) = k
            .sys_thread_create(root, child, &spec(VA, VA + 16 * PAGE), 64)
            .unwrap();
        k.sys_handle_close(root, h).unwrap();
        ts.push(t.0);
        k.thread_ready(0, t);
        let t = k.thread_pick(0).unwrap();
        let Ok(Waited::Block(b)) = k.sys_wait(&cp, granted, deadline) else {
            panic!("attente attendue");
        };
        k.thread_block(0, t, b);
    }
    k.put(cp);
    (child, ts)
}

/// Défaut de 0.4.53 (relecture, I2) : le fil en tête d'une notification
/// appartient à un processus tué, que son démontage n'a pas encore
/// atteint ; `notify` lui donnait tous les bits, il était fini sans avoir
/// tourné, et le fil suivant (vivant) n'était jamais réveillé.
#[test]
fn a_notification_skips_the_waiters_of_a_dying_process() {
    let mut k = kernel(4096);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let (a, _) = waiting_child(&mut k, &root, n, 1, NO_DEADLINE);
    let (b, tb) = waiting_child(&mut k, &root, n, 1, NO_DEADLINE);
    k.sys_process_kill(&root, a).unwrap();
    k.sys_notify(&root, 0, n, 0b101).unwrap();
    let t = k.thread_pick(0).expect("le fil vivant réveillé");
    assert_eq!(t.0, tb[0]);
    assert_eq!(
        k.thread_take_result(&t),
        Some((basalte_abi::SUCCESS, 0b101))
    );
    k.thread_finished(t);
    for h in [a, b, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Même défaut, au-delà de la borne d'un signal : les bits restent dans
/// la notification, et le démontage, en sortant les fils du mourant, les
/// repasse au premier fil vivant.
#[test]
fn bits_left_past_the_skip_bound_reach_the_live_waiter_at_the_teardown() {
    let mut k = kernel(4096);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let (a, _) = waiting_child(&mut k, &root, n, SIGNAL_SKIP as usize + 1, NO_DEADLINE);
    let (b, tb) = waiting_child(&mut k, &root, n, 1, NO_DEADLINE);
    k.sys_process_kill(&root, a).unwrap();
    k.sys_notify(&root, 0, n, 0b11).unwrap();
    // Borne atteinte : personne de vivant réveillé, rien de perdu.
    assert_eq!(k.thread_pick(0), None);
    settle(&mut k);
    let t = k
        .thread_pick(0)
        .expect("le fil vivant réveillé par le démontage");
    assert_eq!(t.0, tb[0]);
    assert_eq!(k.thread_take_result(&t), Some((basalte_abi::SUCCESS, 0b11)));
    k.thread_finished(t);
    for h in [a, b, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Défaut de 0.4.71 (re-relecture, N1) : au-delà de la borne d'un signal,
/// le fil mourant en tête sortait par son échéance (`thread_tick`) avant
/// que le démontage ne l'atteigne ; personne ne repassait les bits, et le
/// fil vivant derrière lui restait bloqué. Toute sortie d'attente les
/// repasse désormais au suivant.
#[test]
fn bits_left_past_the_skip_bound_reach_the_live_waiter_when_the_dying_head_times_out() {
    let mut k = kernel(4096);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let deadline = 5 * basalte_sched::TICK_NS;
    let (a, _) = waiting_child(&mut k, &root, n, SIGNAL_SKIP as usize + 1, deadline);
    let (b, tb) = waiting_child(&mut k, &root, n, 1, NO_DEADLINE);
    k.sys_process_kill(&root, a).unwrap();
    k.sys_notify(&root, 0, n, 0b110).unwrap();
    assert_eq!(k.thread_pick(0), None);
    // Le démontage n'a pas encore touché A : son fil en tête expire.
    k.thread_tick(0, 5);
    let t = k
        .thread_pick(0)
        .expect("le fil vivant réveillé à la sortie du fil échu");
    assert_eq!(t.0, tb[0]);
    assert_eq!(
        k.thread_take_result(&t),
        Some((basalte_abi::SUCCESS, 0b110))
    );
    k.thread_finished(t);
    for h in [a, b, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Même défaut, sortie par l'échéance d'un fil vivant en tête qui n'a pas
/// encore été servi : les bits gardés passent au fil vivant suivant.
#[test]
fn a_waiter_leaving_by_its_deadline_hands_the_kept_bits_to_the_next_one() {
    let mut k = kernel(4096);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let deadline = 5 * basalte_sched::TICK_NS;
    let (a, _) = waiting_child(&mut k, &root, n, SIGNAL_SKIP as usize + 2, deadline);
    let (b, tb) = waiting_child(&mut k, &root, n, 1, NO_DEADLINE);
    k.sys_process_kill(&root, a).unwrap();
    k.sys_notify(&root, 0, n, 0b1).unwrap();
    assert_eq!(k.thread_pick(0), None);
    k.thread_tick(0, 5);
    let mut seen = None;
    while let Some(t) = k.thread_pick(0) {
        if t.0 == tb[0] {
            seen = k.thread_take_result(&t);
        }
        k.thread_finished(t);
    }
    assert_eq!(seen, Some((basalte_abi::SUCCESS, 0b1)));
    for h in [a, b, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Défaut de 0.4.53 (relecture, I3) : un battement réveillait tous les
/// fils échus d'un coup (pic de travail proportionnel à leur nombre). Au
/// plus `WAKE_STEP` par battement servi ; le reste au suivant.
#[test]
fn a_tick_wakes_at_most_wake_step_threads() {
    let mut k = kernel(4096);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let count = WAKE_STEP as usize + 36;
    let (child, ts) = waiting_child(&mut k, &root, n, count, 5 * basalte_sched::TICK_NS);
    let mut woken = Vec::new();
    for tick in [5, 6] {
        k.thread_tick(0, tick);
        let before = woken.len();
        while let Some(t) = k.thread_pick(0) {
            assert_eq!(k.thread_take_result(&t), Some((Error::TimedOut.code(), 0)));
            woken.push(t.0);
            k.thread_finished(t);
        }
        assert!(
            woken.len() - before <= WAKE_STEP as usize,
            "battement {tick}"
        );
    }
    assert_eq!(woken.len(), count, "le reste servi au battement suivant");
    woken.sort_unstable();
    let mut want = ts;
    want.sort_unstable();
    assert_eq!(woken, want);
    for h in [child, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn process_kill_takes_the_subtree_and_orphans_go_to_the_grandparent() {
    let mut k = kernel(1024);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    // racine → D → I → X, et S frère de D.
    let d = k.sys_process_create(&root, 200, 1, 0, 0).unwrap();
    let s = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
    let dp = k.process_of(&root, d).unwrap();
    let i = k.sys_process_create(&dp, 120, 1, 0, 0).unwrap();
    let ip = k.process_of(&dp, i).unwrap();
    let x = k.sys_process_create(&ip, 32, 1, 0, 0).unwrap();
    let xp = k.process_of(&ip, x).unwrap();
    // X, démarré, a un fil en file : il survit à I (un enfant `Created`
    // n'y survivrait pas : sa dernière poignée part avec la table de I).
    let (_, xt) = k
        .sys_thread_create(&ip, x, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.sys_process_start(&ip, 0, x).unwrap();
    k.thread_ready(0, xt);
    // I sort (code 3) par son unique fil.
    k.sys_process_start(&dp, 0, i).unwrap();
    let (_, it) = k
        .sys_thread_create(&dp, i, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_process_ends(&it, End::Exited(3));
    assert!(k.thread_must_end(&it));
    k.thread_finished(it);
    settle(&mut k);
    assert_eq!(k.r(xp.0 + P_PARENT), dp.0, "X rattaché à D");
    assert_eq!(k.r(ip.0 + P_CHILD), 0);
    assert_eq!(k.state(xp.0), PROCESS_RUNNING);
    // Le compte de I porte encore X (son enregistrement et sa réserve) :
    // I est `Dead` quand même (0.10.2), sa limite réduite à ce reste.
    assert_eq!(k.state(ip.0), PROCESS_DEAD);
    let left = k.account_of(ip.0);
    assert_eq!((left.reserved, left.limit), (32, left.used + 32));
    assert_eq!((k.r(ip.0 + P_CAUSE), k.r(ip.0 + P_CODE)), (CAUSE_EXITED, 3));
    // Tuer D tue X (au démontage de D), pas S.
    k.sys_process_kill(&root, d).unwrap();
    assert_eq!(k.state(dp.0), PROCESS_DYING);
    settle(&mut k);
    assert_eq!(status(&mut k, &root, s).0, PROCESS_CREATED);
    // X est mort ; I et D gardent l'enregistrement de leur enfant (payé
    // par eux, tenu ici) : morts quand même, ce reste débité.
    assert_eq!(k.state(xp.0), PROCESS_DEAD);
    assert_eq!(k.state(ip.0), PROCESS_DEAD);
    assert_eq!(k.state(dp.0), PROCESS_DEAD);
    assert!(k.account_of(dp.0).used > 0);
    for p in [dp, ip, xp] {
        k.put(p);
    }
    for h in [d, s] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    assert_eq!(k.r(root.0 + P_CHILD), 0);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

/// La règle porte sur le sous-arbre entier et s'applique aussi à la fin
/// naturelle du dernier fil. Un frère du superviseur reste vivant.
#[test]
fn the_death_of_a_supervisor_releases_descendants_before_its_notification() {
    use basalte_abi::PROCESS_SUPERVISOR;
    for end in [
        None,
        Some(End::Exited(7)),
        Some(End::Fault {
            vector: 14,
            error: 6,
            address: 0,
            rip: VA,
        }),
    ] {
        let mut k = kernel(512);
        let root = k.root();
        let start = (k.account(&root), k.machine.free_frames());
        let done = k.sys_notification_create(&root).unwrap();
        let sibling = k.sys_process_create(&root, 16, 1, 0, 0).unwrap();
        let a = k
            .sys_process_create(&root, 200, PROCESS_SUPERVISOR | 1, done, 8)
            .unwrap();
        let ap = k.process_of(&root, a).unwrap();
        assert_eq!(k.r(ap.0 + P_BAND), 1);
        assert_eq!(
            k.sys_process_create(&ap, 16, PROCESS_SUPERVISOR, 0, 0),
            Err(Error::AccessDenied)
        );
        assert_eq!(
            k.sys_process_create(&ap, 16, PROCESS_SUPERVISOR | 4, 0, 0),
            Err(Error::InvalidArgument)
        );
        let b = k.sys_process_create(&ap, 96, 1, 0, 0).unwrap();
        let bp = k.process_of(&ap, b).unwrap();
        let c = k.sys_process_create(&bp, 32, 1, 0, 0).unwrap();
        let cp = k.process_of(&bp, c).unwrap();
        let entry = spec(VA, VA + 16 * PAGE);
        let (_, t) = k.sys_thread_create(&root, a, &entry, 64).unwrap();
        k.sys_process_start(&root, 0, a).unwrap();
        for (creator, child) in [(&ap, b), (&bp, c)] {
            let (_, ct) = k.sys_thread_create(creator, child, &entry, 64).unwrap();
            k.thread_ready(0, ct);
            k.sys_process_start(creator, 0, child).unwrap();
        }
        if let Some(reason) = end {
            k.thread_process_ends(&t, reason);
        }
        assert!(k.thread_finished(t));
        assert_eq!(k.state(ap.0), PROCESS_DYING);
        assert_eq!(k.state(bp.0), PROCESS_RUNNING);
        k.reap(0, 1);
        assert_eq!(k.state(bp.0), PROCESS_DYING);
        assert_eq!(k.state(cp.0), PROCESS_RUNNING);
        settle(&mut k);
        assert_eq!(k.state(cp.0), PROCESS_DEAD);
        assert_eq!(k.r(cp.0 + P_CAUSE), CAUSE_KILLED);
        assert_eq!(k.r(bp.0 + P_CAUSE), CAUSE_KILLED);
        // Descendants morts, A notifié (0.10.2) même si leurs
        // enregistrements, tenus ici, restent débités à A et B.
        assert_eq!(k.sys_wait(&root, done, 0), Ok(Waited::Bits(8)));
        assert_eq!(k.state(ap.0), PROCESS_DEAD);
        assert!(k.account(&root).reserved > 16, "le reste de A, réservé");
        for proc in [cp, bp, ap] {
            k.put(proc);
        }
        settle(&mut k);
        assert_eq!(k.sys_wait(&root, done, 0), Err(Error::WouldBlock));
        assert_eq!(status(&mut k, &root, a).0, PROCESS_DEAD);
        assert_eq!(status(&mut k, &root, sibling).0, PROCESS_CREATED);
        for h in [sibling, a, done] {
            k.sys_handle_close(&root, h).unwrap();
        }
        settle(&mut k);
        assert_eq!((k.account(&root), k.machine.free_frames()), start);
        check(&k, &[&root]);
        k.put(root);
    }
}

/// `process_kill` ne marque que le processus visé : la descente dans le
/// sous-arbre est faite par son démontage, un enfant par unité, et un
/// descendant déjà mourant tue encore les siens.
#[test]
fn process_kill_marks_one_process_and_its_teardown_kills_the_subtree() {
    let mut k = kernel(1024);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    // racine → A → {B, C}, B → E ; B sort avant la mort de A.
    let a = k.sys_process_create(&root, 300, 1, 0, 0).unwrap();
    let ap = k.process_of(&root, a).unwrap();
    let b = k.sys_process_create(&ap, 120, 1, 0, 0).unwrap();
    let c = k.sys_process_create(&ap, 32, 1, 0, 0).unwrap();
    let bp = k.process_of(&ap, b).unwrap();
    let cp = k.process_of(&ap, c).unwrap();
    let e = k.sys_process_create(&bp, 32, 1, 0, 0).unwrap();
    let ep = k.process_of(&bp, e).unwrap();
    // B a un fil, qui sortira après la mort de A.
    let (_, bt) = k
        .sys_thread_create(&ap, b, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_ready(0, bt);
    k.sys_process_start(&ap, 0, b).unwrap();
    k.sys_process_kill(&root, a).unwrap();
    assert_eq!(k.state(ap.0), PROCESS_DYING);
    for p in [&bp, &cp, &ep] {
        assert!(k.state(p.0) < PROCESS_DYING, "un seul processus par appel");
    }
    // B sort de lui-même (pas encore démonté) avant que A ne le tue : il
    // tuera encore E.
    let bt = k.thread_pick(0).unwrap();
    k.thread_process_ends(&bt, End::Exited(0));
    k.thread_finished(bt);
    assert_eq!(k.r(bp.0 + P_CAUSE), CAUSE_EXITED);
    // Une unité à la fois : C, premier enfant de A, est tué par une unité
    // du démontage de A ; le tourniquet (0.36.0) sert aussi B, rangé sous
    // A, d'où quelques unités de plus qu'avant.
    let mut units = 0;
    while k.r(cp.0 + P_CAUSE) != CAUSE_KILLED {
        k.reap(0, 1);
        units += 1;
        assert!(units <= 4, "C tué en {units} unités");
    }
    settle(&mut k);
    for p in [&ap, &bp, &cp, &ep] {
        assert!(k.state(p.0) >= PROCESS_DYING);
    }
    assert_eq!(
        k.r(ep.0 + P_CAUSE),
        CAUSE_KILLED,
        "le sous-arbre de B aussi"
    );
    assert_eq!(k.state(ep.0), PROCESS_DEAD);
    for p in [ap, bp, cp, ep] {
        k.put(p);
    }
    k.sys_handle_close(&root, a).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    assert_eq!(k.r(root.0 + P_CHILD), 0);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

/// `process_start` rend prêts au plus [`START_STEP`] fils garés par appel
/// et rend `WouldBlock` tant qu'il en reste ; un fil créé entre deux appels
/// est prêt aussitôt.
#[test]
fn process_start_readies_parked_threads_in_bounded_steps() {
    let mut k = kernel(1024);
    let root = k.root();
    let child = k.sys_process_create(&root, 200, 1, 0, 0).unwrap();
    let total = START_STEP + 2;
    for _ in 0..total {
        let (_, t) = k
            .sys_thread_create(&root, child, &spec(VA, VA + 16 * PAGE), 64)
            .unwrap();
        k.thread_ready(0, t);
    }
    assert_eq!(k.sys_process_start(&root, 0, child), Err(Error::WouldBlock));
    assert_eq!(status(&mut k, &root, child).0, PROCESS_RUNNING);
    // Les fils élus reviennent en file : on compte les fils en file.
    let mut queued = 0;
    let mut seen = Vec::new();
    while let Some(t) = k.thread_pick(0) {
        seen.push(t);
        queued += 1;
    }
    assert_eq!(queued, START_STEP);
    for t in seen {
        k.thread_ready(0, t);
    }
    let (_, late) = k
        .sys_thread_create(&root, child, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_ready(0, late);
    k.sys_process_start(&root, 0, child).unwrap();
    assert_eq!(k.sys_process_start(&root, 0, child), Err(Error::BadState));
    let mut all = Vec::new();
    while let Some(t) = k.thread_pick(0) {
        all.push(t);
    }
    assert_eq!(all.len() as u64, total + 1);
    k.sys_process_kill(&root, child).unwrap();
    for t in all {
        k.thread_finished(t);
    }
    settle(&mut k);
    assert_eq!(status(&mut k, &root, child).0, PROCESS_DEAD);
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_fault_is_kept_with_its_vector_and_address() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 32, 1, 0, 0).unwrap();
    k.sys_process_start(&root, 0, child).unwrap();
    let (th, t) = k
        .sys_thread_create(&root, child, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_charge(&t, 1234, 0);
    k.thread_process_ends(
        &t,
        End::Fault {
            vector: 14,
            error: 0x1_0007,
            address: 0xdead,
            rip: 0x4000_1234,
        },
    );
    k.thread_finished(t);
    let s = k.sys_process_status(&root, child).unwrap();
    // L'instruction fautive (K4) : gardée à part de l'adresse de la faute.
    assert_eq!(s.fault_rip, 0x4000_1234);
    // Octet bas du code d'erreur (présente, écriture, utilisateur) en 24–31.
    assert_eq!(
        s.state,
        PROCESS_DYING | CAUSE_FAULT << 8 | 14 << 16 | 7 << 24
    );
    assert_eq!((s.code, s.cpu_cycles), (0xdead, 1234));
    k.sys_handle_close(&root, th).unwrap();
    k.sys_handle_close(&root, child).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

const MS: u64 = 1_000_000;

/// Enfant démarré de bande `band`, de budget `time` par 100 ms s'il n'est
/// pas nul, avec un fil prêt dans la file du cœur 0.
fn budgeted(
    k: &mut Kernel<TestMachine>,
    root: &ProcessRef,
    band: u64,
    time: u64,
) -> (u64, ProcessRef, u64) {
    let h = k.sys_process_create(root, 64, band, 0, 0).unwrap();
    if time != 0 {
        k.sys_process_set_budget(root, h, time, 100 * MS).unwrap();
    }
    k.sys_process_start(root, 0, h).unwrap();
    let (th, t) = k
        .sys_thread_create(root, h, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_ready(0, t);
    let p = k.process_of(root, h).unwrap();
    (h, p, th)
}

#[test]
fn process_set_budget_needs_manage_a_created_process_bounds_and_an_unlimited_caller() {
    let mut k = kernel(512);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let c = k.sys_process_create(&root, 128, 1, 0, 0).unwrap();
    let set = |k: &mut Kernel<TestMachine>, caller: &ProcessRef, h: u64, time: u64, period: u64| {
        k.sys_process_set_budget(caller, h, time, period)
    };
    assert_eq!(set(&mut k, &root, c, 20 * MS, 100 * MS), Ok(()));
    // Encore `Created` : un nouveau réglage remplace le précédent.
    assert_eq!(set(&mut k, &root, c, 30 * MS, 200 * MS), Ok(()));
    for (time, period) in [(9 * MS, 100 * MS), (10 * MS, 99 * MS), (u64::MAX, u64::MAX)] {
        assert_eq!(
            set(&mut k, &root, c, time, period),
            Err(Error::InvalidArgument)
        );
    }
    let read = k.sys_handle_duplicate(&root, c, READ, 0, 0).unwrap();
    assert_eq!(
        set(&mut k, &root, read, 20 * MS, 100 * MS),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        set(&mut k, &root, 999, 20 * MS, 100 * MS),
        Err(Error::InvalidHandle)
    );
    let n = k.sys_notification_create(&root).unwrap();
    assert_eq!(
        set(&mut k, &root, n, 20 * MS, 100 * MS),
        Err(Error::WrongType)
    );
    // La poignée de soi-même n'a pas `MANAGE`.
    assert_eq!(
        set(&mut k, &root, me, 20 * MS, 100 * MS),
        Err(Error::AccessDenied)
    );
    // Un enfant de `c` rejoint son groupe ; `c`, limité, ne peut rien
    // régler, pas même plus petit.
    let cp = k.process_of(&root, c).unwrap();
    let g = k.sys_process_create(&cp, 32, 1, 0, 0).unwrap();
    let gp = k.process_of(&cp, g).unwrap();
    assert_eq!(k.r(gp.0 + P_GROUP), cp.0);
    assert_eq!(
        set(&mut k, &cp, g, 10 * MS, 100 * MS),
        Err(Error::AccessDenied)
    );
    // Une poignée `MANAGE` sur ce membre, tenue par le groupe racine (au
    // jalon 1.6, par message) : le membre ne sort pas de son groupe
    // limité (relecture du jalon 1.5, processus, M4).
    let held = u64::from(
        k.insert(root.0, gp.0, ObjectType::Process, Rights::MANAGE, 0)
            .unwrap()
            .raw(),
    );
    assert_eq!(
        set(&mut k, &root, held, 10 * MS, 100 * MS),
        Err(Error::AccessDenied)
    );
    assert_eq!(k.r(gp.0 + P_GROUP), cp.0);
    k.sys_handle_close(&root, held).unwrap();
    k.sys_process_start(&root, 0, c).unwrap();
    assert_eq!(
        set(&mut k, &root, c, 20 * MS, 100 * MS),
        Err(Error::BadState)
    );
    // La racine est illimitée : un enfant direct reste dans son groupe.
    let free = k.sys_process_create(&root, 32, 1, 0, 0).unwrap();
    let fp = k.process_of(&root, free).unwrap();
    assert_eq!(k.r(fp.0 + P_GROUP), 0);
    for p in [cp, gp, fp] {
        k.put(p);
    }
    k.sys_handle_close(&root, c).unwrap();
    k.sys_handle_close(&root, read).unwrap();
    k.sys_handle_close(&root, free).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn an_exhausted_group_leaves_the_queues_until_its_next_period() {
    let mut k = kernel(512);
    let root = k.root();
    k.thread_tick(0, 1);
    let (h, p, th) = budgeted(&mut k, &root, 3, 20 * MS);
    // Période : battements 1 à 10 ; 20 ms.
    let t = k.thread_pick(0).unwrap();
    k.thread_charge(&t, 7, 10 * MS);
    assert!(!k.thread_preempt_at_tick(0, &t));
    assert_eq!(k.thread_after_call(0, &t), AfterCall::Resume);
    k.thread_charge(&t, 7, 10 * MS);
    assert!(k.thread_preempt_at_tick(0, &t));
    assert_eq!(k.thread_after_call(0, &t), AfterCall::Yield);
    let at = t.0;
    k.thread_ready(0, t);
    // Mis de côté dès qu'il cède, pas seulement à son élection.
    assert_eq!(k.r(at + T_STATE), TS_THROTTLED);
    assert_eq!(k.queues[0].best(), None);
    assert_eq!(k.thread_pick(0), None, "groupe épuisé : hors des files");
    let s = k.sys_process_status(&root, h).unwrap();
    assert_eq!((s.cpu_cycles, s.budget_waits), (14, 1));
    k.thread_tick(0, 10);
    assert_eq!(k.thread_pick(0), None, "jamais avant la période suivante");
    k.thread_tick(0, 11);
    let t = k.thread_pick(0).expect("rendu à la période suivante");
    k.thread_ready(0, t);
    assert!(k.thread_pick(0).is_some_and(|t| {
        k.thread_finished(t);
        true
    }));
    k.put(p);
    k.sys_handle_close(&root, th).unwrap();
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_group_spans_its_descendants_and_queued_threads_are_set_aside_when_picked() {
    let mut k = kernel(512);
    let root = k.root();
    k.thread_tick(0, 1);
    let (h, p, th) = budgeted(&mut k, &root, 2, 10 * MS);
    // Un petit-enfant, créé par l'enfant : même groupe.
    let g = k.sys_process_create(&p, 32, 3, 0, 0).unwrap();
    k.sys_process_start(&p, 0, g).unwrap();
    let (gth, gt) = k
        .sys_thread_create(&p, g, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_ready(0, gt);
    // Un fil hors de tout groupe limité.
    let (free, fp, fth) = budgeted(&mut k, &root, 3, 0);
    let t = k.thread_pick(0).unwrap();
    // Le fil de l'enfant épuise le groupe : celui du petit-enfant, déjà
    // en file, est mis de côté à son élection ; le fil libre tourne.
    k.thread_charge(&t, 1, 10 * MS);
    k.thread_ready(0, t);
    let next = k.thread_pick(0).unwrap();
    assert_eq!(k.r(next.0 + T_PROCESS), fp.0);
    assert_eq!(k.sys_process_status(&p, g).unwrap().budget_waits, 1);
    assert_eq!(k.sys_process_status(&root, h).unwrap().budget_waits, 1);
    // La recharge du groupe est une échéance du cœur.
    assert!(k.deadlines_armed());
    // Période suivante : les deux reviennent, bande 2 d'abord.
    k.thread_tick(0, 11);
    let first = k.thread_pick(0).unwrap();
    let second = k.thread_pick(0).unwrap();
    assert_eq!(k.r(first.0 + T_PROCESS), p.0);
    assert_eq!(k.r(second.0 + T_PROCESS), k.lookup(&p, g).unwrap().object);
    for t in [next, first, second] {
        k.thread_finished(t);
    }
    // Le dernier fil de l'enfant a fini : il meurt, sa table (`gth`) est
    // fermée par son démontage.
    let _ = gth;
    k.put(p);
    k.put(fp);
    for h in [th, fth, h, free] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_set_aside_thread_dies_with_its_process_and_leaves_no_trace() {
    let mut k = kernel(512);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    k.thread_tick(0, 1);
    let (h, p, th) = budgeted(&mut k, &root, 3, 10 * MS);
    let t = k.thread_pick(0).unwrap();
    k.thread_charge(&t, 1, 10 * MS);
    k.thread_ready(0, t);
    assert_eq!(k.r(p.0 + P_GROUP_DEADLINE), 11, "groupe dans la roue");
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    assert_eq!(k.r(p.0 + P_GROUP_DEADLINE), 0, "groupe sorti de la roue");
    assert_eq!(status(&mut k, &root, h).0, PROCESS_DEAD);
    k.thread_tick(0, 50);
    assert_eq!(k.thread_pick(0), None);
    k.put(p);
    // Les poignées du fil sont fermées par le démontage.
    assert_eq!(k.sys_handle_close(&root, th), Err(Error::InvalidHandle));
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

#[test]
fn a_refill_moves_a_bounded_number_of_threads_per_tick() {
    let mut k = kernel(4096);
    let root = k.root();
    k.thread_tick(0, 1);
    let h = k.sys_process_create(&root, 1024, 3, 0, 0).unwrap();
    k.sys_process_set_budget(&root, h, 10 * MS, 100 * MS)
        .unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let p = k.process_of(&root, h).unwrap();
    let n = REFILL_STEP + 6;
    let mut handles = Vec::new();
    for _ in 0..n {
        let (th, t) = k
            .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
            .unwrap();
        handles.push(th);
        k.thread_ready(0, t);
    }
    let t = k.thread_pick(0).unwrap();
    k.thread_charge(&t, 1, 10 * MS);
    k.thread_ready(0, t);
    // Deux élections : chacune saute au plus `PICK_STEP` fils.
    assert_eq!(k.thread_pick(0), None);
    assert_eq!(k.thread_pick(0), None);
    assert!(!k.thread_queued(0));
    assert_eq!(k.sys_process_status(&root, h).unwrap().budget_waits, n);
    let count = |k: &mut Kernel<TestMachine>| {
        let mut picked = Vec::new();
        while let Some(t) = k.thread_pick(0) {
            picked.push(t);
        }
        let c = picked.len() as u64;
        for t in picked {
            k.thread_ready(0, t);
        }
        // Rendus à la file : ils y restent pour le battement suivant.
        c
    };
    k.thread_tick(0, 11);
    assert_eq!(count(&mut k), REFILL_STEP);
    k.thread_tick(0, 12);
    assert_eq!(count(&mut k), n);
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    k.put(p);
    for th in handles {
        assert_eq!(k.sys_handle_close(&root, th), Err(Error::InvalidHandle));
    }
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Relecture du jalon 1.5 (processus, M7) : une double fin de fil n'était
/// vue que par `debug_assert` (décompte saturé sinon). Refusée dans tous
/// les profils : ni fil décompté, ni référence rendue, refus compté.
#[test]
fn a_second_finish_of_the_same_thread_is_refused_and_counted() {
    let mut k = kernel(4096);
    let root = k.root();
    let h = k.sys_process_create(&root, 512, 1, 0, 0).unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let p = k.process_of(&root, h).unwrap();
    let mut handles = Vec::new();
    for _ in 0..2 {
        let (th, t) = k
            .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
            .unwrap();
        handles.push(th);
        k.thread_ready(0, t);
    }
    let t = k.thread_pick(0).unwrap();
    let raw = t.0;
    assert!(!k.thread_finished(t));
    assert_eq!(k.r(p.0 + P_THREADS), 1);
    // Fil tenu par sa poignée : son enregistrement vit encore.
    assert!(!k.thread_finished(ThreadRef(raw)));
    assert_eq!(k.finish_refusals(), 1);
    assert_eq!(k.r(p.0 + P_THREADS), 1, "rien décompté");
    let last = k.thread_pick(0).unwrap();
    assert!(k.thread_finished(last), "le dernier fil finit le processus");
    for th in handles {
        k.sys_handle_close(&root, th).unwrap();
    }
    k.put(p);
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    k.finish_refusals = 0;
    check(&k, &[&root]);
    k.put(root);
}

/// Défaut de 0.4.71 (re-relecture, N2) : la roue arrêtée à sa borne
/// n'était pas vue du répartiteur (`serve_tick` ne rendait que l'état du
/// démontage) : le cœur se reposait avec des échus en attente.
#[test]
fn serve_tick_reports_the_expired_threads_left_by_the_wake_bound() {
    let mut k = kernel(4096);
    let root = k.root();
    let n = k.sys_notification_create(&root).unwrap();
    let count = WAKE_STEP as usize + 1;
    let (child, _) = waiting_child(&mut k, &root, n, count, 5 * basalte_sched::TICK_NS);
    assert!(k.served_at_tick(0, 5), "un échu reste : pas de repos");
    assert!(!k.served_at_tick(0, 5), "tout servi");
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
    for h in [child, n] {
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Même défaut : les budgets lisaient l'horloge de la roue des échéances,
/// en retard quand elle s'arrête à sa borne ; une période finie au
/// battement servi n'était pas vue (fil tenu pour épuisé).
#[test]
fn budgets_read_the_served_tick_even_when_the_wheel_stops_early() {
    let mut k = kernel(8192);
    let root = k.root();
    k.thread_tick(0, 1);
    let h = k.sys_process_create(&root, 1024, 3, 0, 0).unwrap();
    k.sys_process_set_budget(&root, h, 10 * MS, 100 * MS)
        .unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let (th, t) = k
        .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_ready(0, t);
    let t = k.thread_pick(0).unwrap();
    k.thread_charge(&t, 1, 10 * MS);
    assert!(k.thread_exhausted(t.0));
    // Période de 10 battements, de 1 à 11 : finie au battement 11, où la
    // roue s'arrête avant sa case (plus de `WAKE_STEP` échus).
    let n = k.sys_notification_create(&root).unwrap();
    let (child, _) = waiting_child(
        &mut k,
        &root,
        n,
        WAKE_STEP as usize + 1,
        11 * basalte_sched::TICK_NS,
    );
    k.thread_tick(0, 11);
    assert!(!k.thread_exhausted(t.0), "période suivante");
    k.thread_ready(0, t);
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
    k.sys_process_kill(&root, h).unwrap();
    for h in [th, h, child, n] {
        let _ = k.sys_handle_close(&root, h);
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Relecture du jalon 1.5 (processus, M5) : deux groupes rechargés au même
/// battement, chacun avec plus de `REFILL_STEP` fils mis de côté ; celui
/// qui n'a rien reçu passe en tête au battement suivant (pas d'ordre fixe).
#[test]
fn refills_rotate_between_groups_due_at_the_same_tick() {
    let mut k = kernel(8192);
    let root = k.root();
    k.thread_tick(0, 1);
    let n = REFILL_STEP + 6;
    let mut groups = Vec::new();
    for _ in 0..2 {
        let h = k.sys_process_create(&root, 1024, 3, 0, 0).unwrap();
        k.sys_process_set_budget(&root, h, 10 * MS, 100 * MS)
            .unwrap();
        k.sys_process_start(&root, 0, h).unwrap();
        for _ in 0..n {
            let (_, t) = k
                .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
                .unwrap();
            k.thread_ready(0, t);
        }
        groups.push((h, k.process_of(&root, h).unwrap()));
    }
    // Chaque groupe épuise sa période au battement 1.
    // (L'élection met de côté au passage les fils du groupe déjà épuisé.)
    for _ in 0..2 {
        let t = loop {
            if let Some(t) = k.thread_pick(0) {
                break t;
            }
        };
        k.thread_charge(&t, 1, 10 * MS);
        k.thread_ready(0, t);
    }
    while k.thread_pick(0).is_none() && k.thread_queued(0) {}
    assert!(!k.thread_queued(0));
    // Fils rendus à la file par battement, par groupe.
    let count = |k: &mut Kernel<TestMachine>, g: u64| {
        let mut picked = Vec::new();
        while let Some(t) = k.thread_pick(0) {
            picked.push(t);
        }
        let c = picked.iter().filter(|t| k.r(t.0 + T_PROCESS) == g).count() as u64;
        for t in picked {
            k.thread_ready(0, t);
        }
        c
    };
    k.thread_tick(0, 11);
    let first = [count(&mut k, groups[0].1.0), count(&mut k, groups[1].1.0)];
    assert_eq!(first.iter().sum::<u64>(), REFILL_STEP);
    let starved = usize::from(first[0] == REFILL_STEP);
    assert_eq!(first[starved], 0);
    k.thread_tick(0, 12);
    assert_eq!(
        count(&mut k, groups[starved].1.0),
        REFILL_STEP,
        "le groupe privé au battement 11 passe en tête au 12"
    );
    for (h, p) in groups {
        k.sys_process_kill(&root, h).unwrap();
        settle(&mut k);
        k.put(p);
        k.sys_handle_close(&root, h).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_group_still_in_debt_after_its_period_keeps_its_threads_aside() {
    let mut k = kernel(512);
    let root = k.root();
    k.thread_tick(0, 1);
    let (h, p, th) = budgeted(&mut k, &root, 3, 20 * MS);
    let t = k.thread_pick(0).unwrap();
    // Un battement perdu : 40 ms comptés pour 20 permis.
    k.thread_charge(&t, 1, 40 * MS);
    k.thread_ready(0, t);
    k.thread_tick(0, 11);
    assert_eq!(k.thread_pick(0), None, "dette : encore une période de côté");
    assert_eq!(k.sys_process_status(&root, h).unwrap().budget_waits, 1);
    k.thread_tick(0, 21);
    let t = k.thread_pick(0).expect("dette payée");
    k.thread_finished(t);
    k.put(p);
    let _ = th;
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
}

/// Enregistrements de processus vivants : l'arbre depuis la racine (un
/// processus y reste tant que son enregistrement vit).
/// Tourniquet de démontage (0.36.0) : chaque processus actif (travail
/// propre ou enfant actif) autre que la racine est une fois, et une seule,
/// dans la file de son créateur ; les inactifs n'y sont pas ; chaque file
/// est bien chaînée et son compte est sa longueur ; profondeur bornée.
fn check_reap_queues(k: &Kernel<TestMachine>, tree: &BTreeSet<u64>) {
    let mut queued = BTreeMap::new();
    for &p in tree {
        let mut c = k.r(p + P_RQ_HEAD);
        let mut prev = 0;
        let mut n = 0;
        while c != 0 {
            assert_eq!(k.r(c + OWNER), p, "file de {p:#x} : {c:#x} d'un autre");
            assert_eq!(k.r(c + P_REAP_PREV), prev, "lien arrière de {c:#x}");
            assert!(queued.insert(c, p).is_none(), "{c:#x} rangé deux fois");
            prev = c;
            c = k.r(c + P_REAP_NEXT);
            n += 1;
            assert!(n <= tree.len(), "file de {p:#x} bouclée");
        }
        assert_eq!(k.r(p + P_RQ_TAIL), prev, "queue de la file de {p:#x}");
        assert_eq!(
            k.r(p + P_RQ_ACTIVE),
            n as u64,
            "compte de la file de {p:#x}"
        );
        assert!(k.r(p + P_DEPTH) <= MAX_TREE_DEPTH);
        // Ceux qu'il a créés, tous et eux seuls ; le parcours d'un
        // `process_kill` tardif désigne l'un d'eux.
        let (mut c, mut prev, mut created) = (k.r(p + P_CREATED), 0, BTreeSet::new());
        while c != 0 {
            assert_eq!(k.r(c + P_CREATED_PREV), prev);
            assert!(created.insert(c), "liste des créés de {p:#x} bouclée");
            prev = c;
            c = k.r(c + P_CREATED_NEXT);
        }
        let cursor = k.r(p + P_KILL_CURSOR);
        assert!(cursor == 0 || created.contains(&cursor));
        let owned = tree.iter().copied();
        assert_eq!(
            created,
            owned
                .filter(|&c| c != k.root && k.r(c + OWNER) == p)
                .collect()
        );
    }
    for &p in tree {
        let own = (k.state(p) == PROCESS_DYING && k.r(p + P_REAP_PHASE) != process::PHASE_DONE)
            || k.r(p + P_MEM_DYING) != 0
            || k.r(p + P_KILL_CURSOR) != 0;
        let active = own || k.r(p + P_RQ_HEAD) != 0;
        let is_root = p == k.root;
        assert_eq!(
            queued.contains_key(&p),
            active && !is_root,
            "{p:#x} actif {active}, rangé {}",
            queued.contains_key(&p)
        );
        assert_eq!(k.r(p + P_RQ_QUEUED) != 0, queued.contains_key(&p));
    }
}

fn live_processes(k: &Kernel<TestMachine>) -> BTreeSet<u64> {
    let mut seen = BTreeSet::new();
    let mut stack = Vec::from([k.root]);
    while let Some(p) = stack.pop() {
        assert_eq!(k.otype(p), ObjectType::Process as u64);
        assert!(seen.insert(p), "processus {p:#x} vu deux fois");
        let mut c = k.r(p + P_CHILD);
        while c != 0 {
            stack.push(c);
            c = k.r(c + P_SIB_NEXT);
        }
    }
    seen
}

/// Poignée de `parent` vers l'objet `obj`, s'il en a une.
fn handle_to(k: &Kernel<TestMachine>, parent: u64, obj: u64) -> Option<u64> {
    (1..k.r(parent + P_NEXT_INDEX)).find_map(|index| {
        let slot = k.slot_of(parent, index)?;
        (k.r(slot + S_OBJECT) == obj).then(|| {
            let gen_index = k.r(slot + S_GEN);
            let h = Handle::new((gen_index >> 32) as u32, gen_index as u32).unwrap();
            u64::from(h.raw())
        })
    })
}

/// Chaque membre d'un groupe de budget désigne un porteur vivant, qui se
/// désigne lui-même : aucun membre ne survit à l'enregistrement de son
/// porteur.
fn check_groups(k: &Kernel<TestMachine>) {
    let live = live_processes(k);
    for &p in &live {
        let g = k.r(p + P_GROUP);
        if g != 0 {
            assert!(live.contains(&g), "{p:#x} : porteur {g:#x} rendu");
            assert_eq!(k.r(g + P_GROUP), g, "{p:#x} : {g:#x} ne porte plus");
        }
    }
}

#[test]
fn no_member_of_a_budget_group_outlives_its_holder() {
    let seeds: &[u64] = if cfg!(miri) {
        &[7]
    } else {
        &[7, 11, 23, 0xBEEF, 0x5EED]
    };
    let steps = if cfg!(miri) { 120 } else { 1500 };
    for &seed in seeds {
        let mut k = kernel(4096);
        let root = k.root();
        let start = (k.account(&root), k.machine.free_frames());
        let mut rng = Rng(seed);
        let mut tick = 1;
        k.thread_tick(0, tick);
        let mut current: Option<ThreadRef> = None;
        for _ in 0..steps {
            let live: Vec<u64> = live_processes(&k).into_iter().collect();
            let p = live[rng.next() as usize % live.len()];
            let parent = k.r(p + P_PARENT);
            match rng.next() % 9 {
                // Un enfant de `p`, dans son groupe.
                0 | 1 => {
                    let caller = k.reference(p);
                    let band = (k.r(p + P_BAND) + rng.next() % 2).min(3);
                    let quota = 8 + rng.next() % 24;
                    let _ = k.sys_process_create(&caller, quota, band, 0, 0);
                    k.put(caller);
                }
                // Budget réglé par son parent : refusé hors du groupe
                // racine ou une fois démarré.
                2 if parent != 0 => {
                    if let Some(h) = handle_to(&k, parent, p) {
                        let caller = k.reference(parent);
                        let time = (10 + rng.next() % 40) * MS;
                        let set = k.sys_process_set_budget(&caller, h, time, 100 * MS);
                        if set.is_ok() {
                            assert_eq!(k.r(p + P_GROUP), p);
                        }
                        k.put(caller);
                    }
                }
                3 if parent != 0 => {
                    if let Some(h) = handle_to(&k, parent, p) {
                        let caller = k.reference(parent);
                        let _ = k.sys_process_start(&caller, 0, h);
                        k.put(caller);
                    }
                }
                4 if parent != 0 => {
                    if let Some(h) = handle_to(&k, parent, p) {
                        let caller = k.reference(parent);
                        let made = k.sys_thread_create(&caller, h, &spec(VA, VA + 16 * PAGE), 64);
                        if let Ok((_, t)) = made {
                            k.thread_ready(0, t);
                        }
                        k.put(caller);
                    }
                }
                // Tué par son parent, ou sa dernière poignée fermée.
                5 if parent != 0 => {
                    if let Some(h) = handle_to(&k, parent, p) {
                        let caller = k.reference(parent);
                        let _ = if rng.next().is_multiple_of(2) {
                            k.sys_process_kill(&caller, h)
                        } else {
                            k.sys_handle_close(&caller, h)
                        };
                        k.put(caller);
                    }
                }
                // Le fil courant tourne, puis cède, finit ou est élu.
                6 => match current.take() {
                    None => current = k.thread_pick(0),
                    Some(t) if k.thread_must_end(&t) => {
                        k.thread_finished(t);
                    }
                    Some(t) => {
                        k.thread_charge(&t, 1, (rng.next() % 30) * MS);
                        if rng.next().is_multiple_of(4) {
                            k.thread_finished(t);
                        } else {
                            k.thread_ready(0, t);
                        }
                    }
                },
                7 => {
                    tick += 1 + rng.next() % 12;
                    k.thread_tick(0, tick);
                }
                _ => {
                    k.reap(0, 1 + rng.next() % 8);
                }
            }
            check_groups(&k);
        }
        if let Some(t) = current.take() {
            k.thread_finished(t);
        }
        // Tout meurt : chaque enfant de la racine, tué avec son sous-arbre,
        // puis sa poignée fermée.
        for _ in 0..10_000 {
            let c = k.r(root.0 + P_CHILD);
            if c == 0 {
                break;
            }
            if let Some(h) = handle_to(&k, root.0, c) {
                let _ = k.sys_process_kill(&root, h);
            }
            // Les poignées de fils tiennent leur processus : toutes fermées.
            for index in LAST_BOOT_INDEX + 1..k.r(root.0 + P_NEXT_INDEX) {
                let obj = k.slot_of(root.0, index).map_or(0, |s| k.r(s + S_OBJECT));
                if obj != 0 {
                    let h = handle_to(&k, root.0, obj).unwrap();
                    k.sys_handle_close(&root, h).unwrap();
                }
            }
            settle(&mut k);
            tick += 1;
            k.thread_tick(0, tick);
            while let Some(t) = k.thread_pick(0) {
                k.thread_finished(t);
            }
            settle(&mut k);
            check_groups(&k);
        }
        k.thread_drain(0);
        settle(&mut k);
        check(&k, &[&root]);
        assert_eq!(k.r(root.0 + P_CHILD), 0);
        assert_eq!((k.account(&root), k.machine.free_frames()), start);
        k.put(root);
    }
}

#[test]
fn a_created_process_whose_last_handle_closes_dies_with_its_parked_threads() {
    let mut k = kernel(512);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let h = k.sys_process_create(&root, 32, 1, 0, 0).unwrap();
    let (th, t) = k
        .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
        .unwrap();
    k.thread_ready(0, t);
    k.sys_handle_close(&root, th).unwrap();
    // Plus personne ne peut le démarrer : il meurt, son fil garé aussi.
    k.sys_handle_close(&root, h).unwrap();
    settle(&mut k);
    assert_eq!(k.r(root.0 + P_CHILD), 0, "enregistrement rendu");
    check(&k, &[&root]);
    assert_eq!((k.account(&root), k.machine.free_frames()), start);
    k.put(root);
}

#[test]
fn an_election_skips_at_most_pick_step_threads_and_counts_late_set_asides() {
    let mut k = kernel(4096);
    let root = k.root();
    k.thread_tick(0, 1);
    let h = k.sys_process_create(&root, 1024, 3, 0, 0).unwrap();
    k.sys_process_set_budget(&root, h, 10 * MS, 100 * MS)
        .unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let p = k.process_of(&root, h).unwrap();
    // Le premier fil tourne ; les autres attendent en file, groupe pas
    // encore épuisé.
    let n = PICK_STEP + 6;
    for _ in 0..=n {
        let (_, t) = k
            .sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
            .unwrap();
        k.thread_ready(0, t);
    }
    let (free, fp, _) = budgeted(&mut k, &root, 3, 0);
    let t = k.thread_pick(0).unwrap();
    k.thread_charge(&t, 1, 10 * MS);
    // Mis de côté en cédant : pas à une élection.
    k.thread_ready(0, t);
    assert_eq!(k.thread_late_set_asides(0), 0);
    // Une élection saute au plus `PICK_STEP` fils, puis rend la main.
    assert_eq!(k.thread_pick(0), None);
    assert!(k.thread_queued(0), "il reste des fils en file");
    assert_eq!(k.thread_late_set_asides(0), PICK_STEP);
    let next = k.thread_pick(0).expect("le fil libre");
    assert_eq!(k.r(next.0 + T_PROCESS), fp.0);
    assert!(!k.thread_queued(0));
    assert_eq!(k.thread_late_set_asides(0), n);
    assert_eq!(k.sys_process_status(&root, h).unwrap().budget_waits, n + 1);
    k.thread_finished(next);
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    k.put(p);
    k.put(fp);
    for idx in LAST_BOOT_INDEX + 1..k.r(root.0 + P_NEXT_INDEX) {
        let obj = k.slot_of(root.0, idx).map_or(0, |s| k.r(s + S_OBJECT));
        if obj != 0 {
            let raw = handle_to(&k, root.0, obj).unwrap();
            k.sys_handle_close(&root, raw).unwrap();
        }
    }
    let _ = free;
    settle(&mut k);
    check(&k, &[&root]);
    assert_eq!(k.r(root.0 + P_CHILD), 0);
    k.put(root);
}

// ---- Attente par adresse ----

/// Lecteur d'un mot qui vaut `v`, et qui note qu'il a été appelé.
fn word(
    v: u32,
    read: &core::cell::Cell<bool>,
) -> impl FnOnce(&mut Kernel<TestMachine>) -> Result<u32, Error> + '_ {
    move |_| {
        read.set(true);
        Ok(v)
    }
}

/// `futex_wait` de `t` (fil de `p`) sur `addr` (mot à 0), sans échéance :
/// le fil attend.
fn futex_block(
    k: &mut Kernel<TestMachine>,
    p: &ProcessRef,
    t: ThreadRef,
    addr: u64,
    deadline: u64,
) {
    let read = core::cell::Cell::new(false);
    let b = loop {
        match k.sys_futex_wait(p, addr, 0, deadline, word(0, &read)) {
            Ok(Waited::Block(b)) => break b,
            Ok(Waited::Bits(FUTEX_AGAIN)) => continue,
            other => panic!("attente attendue : {other:?}"),
        }
    };
    k.thread_block(0, t, b);
}

/// `futex_wake` recommencé tant que le parcours est partiel.
fn futex_wake(k: &mut Kernel<TestMachine>, p: &ProcessRef, addr: u64, n: u64) -> u64 {
    loop {
        let w = k.sys_futex_wake(p, 0, addr, n).unwrap();
        if !w.partial {
            return w.woken;
        }
        assert_eq!(w.woken, 0);
    }
}

/// Fils neufs de `p` (`INIT_SELF` s'il est la racine, sinon par la
/// poignée `h` de la racine).
fn threads_of(
    k: &mut Kernel<TestMachine>,
    caller: &ProcessRef,
    h: u64,
    n: usize,
) -> Vec<ThreadRef> {
    (0..n)
        .map(|_| {
            k.sys_thread_create(caller, h, &spec(VA, VA + 16 * PAGE), 64)
                .unwrap()
                .1
        })
        .collect()
}

/// Les seaux de `p` sont des listes circulaires bien formées de clés
/// distinctes, rangées au bon seau ; chaque clé est une liste circulaire de
/// fils en attente de `p` sur son adresse. Rend le nombre de fils vus.
fn check_futex(k: &Kernel<TestMachine>, p: u64) -> u64 {
    let page = k.r(p + P_FUTEX);
    if page == 0 {
        return 0;
    }
    let mut seen = 0;
    for i in 0..futex::FUTEX_BUCKETS {
        let head = k.r(page + 8 * i);
        if head == 0 {
            continue;
        }
        let mut keys = BTreeSet::new();
        let mut key = head;
        let mut descents = 0;
        loop {
            let next_key = k.r(key + T_KEY_NEXT);
            if k.r(next_key + T_FUTEX) <= k.r(key + T_FUTEX) {
                descents += 1;
            }
            let addr = k.r(key + T_FUTEX);
            assert_eq!(futex::bucket_index(addr), i, "clé au mauvais seau");
            assert!(keys.insert(addr), "clé {addr:#x} deux fois");
            assert_eq!(k.r(k.r(key + T_KEY_NEXT) + T_KEY_PREV), key);
            let mut t = key;
            loop {
                assert_eq!(k.r(t + T_STATE), TS_WAITING);
                assert_eq!(k.r(t + T_PROCESS), p);
                assert_eq!(k.r(t + T_FUTEX), addr);
                assert_eq!(k.r(t + T_WAIT_ON), 0);
                assert_eq!(k.r(k.r(t + T_NEXT) + T_WAIT_PREV), t);
                if t != key {
                    assert_eq!(k.r(t + T_KEY_NEXT), 0, "un seul fil de tête par clé");
                }
                seen += 1;
                t = k.r(t + T_NEXT);
                if t == key {
                    break;
                }
            }
            key = k.r(key + T_KEY_NEXT);
            if key == head {
                break;
            }
        }
        assert_eq!(descents, 1, "anneau trié par adresse");
    }
    seen
}

/// Enfant démarré de compte `quota`, sans fil ; rend (poignée, processus).
fn started_child(k: &mut Kernel<TestMachine>, root: &ProcessRef, quota: u64) -> (u64, ProcessRef) {
    let h = k.sys_process_create(root, quota, 1, 0, 0).unwrap();
    k.sys_process_start(root, 0, h).unwrap();
    let p = k.process_of(root, h).unwrap();
    (h, p)
}

/// Compte de `p` rempli page à page par des `Memory` (qu'il tient) jusqu'au
/// refus.
fn fill_account(k: &mut Kernel<TestMachine>, p: &ProcessRef) {
    while k.sys_memory_create(p, 1, 0, 0).is_ok() {}
    assert_eq!(k.sys_memory_create(p, 1, 0, 0), Err(Error::QuotaExceeded));
}

/// 0.34.0 : la page des seaux est prise à la création du deuxième fil d'un
/// processus, pas à son premier sommeil. Un processus à un seul fil ne la
/// paie pas ; à plusieurs, un sommeil n'est plus jamais refusé faute de
/// compte (relecture de 0.33.1 : le verrou du tas reculait alors en
/// attente active).
#[test]
fn the_futex_page_is_taken_with_the_second_thread() {
    let mut k = kernel(1024);
    let root = k.root();
    let (h, p) = started_child(&mut k, &root, 64);
    let mut threads = threads_of(&mut k, &root, h, 1);
    assert_eq!(k.r(p.0 + P_FUTEX), 0, "un seul fil : aucune page");
    threads.extend(threads_of(&mut k, &root, h, 1));
    assert_ne!(k.r(p.0 + P_FUTEX), 0, "deuxième fil : page prise");
    let page = k.r(p.0 + P_FUTEX);
    threads.extend(threads_of(&mut k, &root, h, 1));
    assert_eq!(k.r(p.0 + P_FUTEX), page, "une seule page");
    // Compte plein : le sommeil ne prend plus rien, il n'est pas refusé.
    fill_account(&mut k, &p);
    let used = k.account(&p).used;
    let t = threads.pop().unwrap();
    futex_block(&mut k, &p, t, VA, NO_DEADLINE);
    assert_eq!(k.account(&p).used, used);
    assert_eq!(futex_wake(&mut k, &p, VA, 1), 1);
    // Tué : la page revient à son compte avec le reste.
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    assert_eq!(k.r(p.0 + P_FUTEX), 0);
    let _ = threads;
}

/// Compte plein au deuxième fil : `thread_create` est refusé
/// (`QuotaExceeded`) et ne laisse rien, ni fil, ni page, ni débit.
#[test]
fn a_second_thread_without_room_for_the_futex_page_is_refused_whole() {
    let mut k = kernel(1024);
    let root = k.root();
    let (h, p) = started_child(&mut k, &root, 64);
    let _first = threads_of(&mut k, &root, h, 1);
    fill_account(&mut k, &p);
    let (used, threads) = (k.account(&p).used, k.r(p.0 + P_THREADS));
    let next = k.r(root.0 + P_NEXT_INDEX);
    assert_eq!(
        k.sys_thread_create(&root, h, &spec(VA, VA + 16 * PAGE), 64)
            .map(|_| ()),
        Err(Error::QuotaExceeded)
    );
    assert_eq!(k.account(&p).used, used);
    assert_eq!(k.r(p.0 + P_THREADS), threads);
    assert_eq!(k.r(p.0 + P_FUTEX), 0);
    assert_eq!(k.r(root.0 + P_NEXT_INDEX), next, "aucune poignée");
}

/// Relecture de 0.34.0 (m4) : la page des futex ne change pas l'ordre des
/// erreurs de `thread_create`. Compte plein et tampon de messages désigné
/// par une poignée qui n'existe pas : l'erreur de la spécification
/// (`InvalidHandle`) passe avant celle du compte, comme en 0.33.
#[test]
fn a_bad_message_handle_is_reported_before_the_futex_page_quota() {
    let mut k = kernel(1024);
    let root = k.root();
    let (h, p) = started_child(&mut k, &root, 64);
    let _first = threads_of(&mut k, &root, h, 1);
    fill_account(&mut k, &p);
    let bad = basalte_abi::ThreadSpec {
        handles: 0xFFFF,
        ..spec(VA, VA + 16 * PAGE)
    };
    assert_eq!(
        k.sys_thread_create(&root, h, &bad, 64).map(|_| ()),
        Err(Error::InvalidHandle)
    );
    assert_eq!(k.r(p.0 + P_FUTEX), 0);
}

/// Relecture de f7c47dc (m-b) : une page du tampon de messages hors de sa
/// mémoire est dite (`InvalidArgument`, comme en 0.33) avant le refus de
/// la page des futex faute de compte, et rien n'est pris.
#[test]
fn a_message_page_outside_its_memory_is_reported_before_the_futex_page_quota() {
    let mut k = kernel(1024);
    let root = k.root();
    let (h, p) = started_child(&mut k, &root, 64);
    let _first = threads_of(&mut k, &root, h, 1);
    let messages = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    fill_account(&mut k, &p);
    let bad = basalte_abi::ThreadSpec {
        handles: messages,
        message_page: 1,
        ..spec(VA, VA + 16 * PAGE)
    };
    assert_eq!(
        k.sys_thread_create(&root, h, &bad, 64).map(|_| ()),
        Err(Error::InvalidArgument)
    );
    assert_eq!(k.r(p.0 + P_FUTEX), 0);
}

/// Relecture de 54f2558 (m4) : compte plein, stock de trames vide, page du
/// tampon de messages pas encore soutenue : `OutOfMemory` (la page du
/// tampon, prise d'abord, comme en 0.33), pas `QuotaExceeded` (la page des
/// futex), et rien n'est pris.
#[test]
fn a_message_page_the_stock_cannot_back_is_reported_before_the_futex_page_quota() {
    let mut k = kernel(1024);
    let root = k.root();
    let (h, p) = started_child(&mut k, &root, 64);
    let _first = threads_of(&mut k, &root, h, 1);
    let messages = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    fill_account(&mut k, &p);
    while k.machine.sim.alloc_frame().is_some() {}
    let wanted = basalte_abi::ThreadSpec {
        handles: messages,
        ..spec(VA, VA + 16 * PAGE)
    };
    assert_eq!(
        k.sys_thread_create(&root, h, &wanted, 64).map(|_| ()),
        Err(Error::OutOfMemory)
    );
    assert_eq!(k.r(p.0 + P_FUTEX), 0);
}

/// Adresses de l'espace utilisateur qui tombent dans le seau de `VA`.
fn colliding(n: usize) -> Vec<u64> {
    let want = futex::bucket_index(VA);
    (0..)
        .map(|i| VA + 4 * i)
        .filter(|&a| futex::bucket_index(a) == want)
        .take(n)
        .collect()
}

#[test]
fn futex_wait_checks_address_and_value_before_any_wait() {
    let mut k = kernel(256);
    let root = k.root();
    let read = core::cell::Cell::new(false);
    let wait = |k: &mut Kernel<TestMachine>, addr: u64, value: u64, deadline: u64, v: u32| {
        read.set(false);
        let r = k.sys_futex_wait(&root, addr, value, deadline, word(v, &read));
        (r, read.get())
    };
    // Refus avant toute lecture : alignement, plage, valeur sur 32 bits.
    assert_eq!(
        wait(&mut k, VA + 2, 0, NO_DEADLINE, 0),
        (Err(Error::InvalidArgument), false)
    );
    let (min, top) = (basalte_uspace::USER_MIN, basalte_uspace::USER_TOP);
    for addr in [0, min - 4, top - 2, top, 1 << 63, u64::MAX - 3] {
        let (r, read) = wait(&mut k, addr, 0, NO_DEADLINE, 0);
        assert!(!read, "{addr:#x} lu");
        let want = if addr.is_multiple_of(4) {
            Error::BadAddress
        } else {
            Error::InvalidArgument
        };
        assert_eq!(r, Err(want), "{addr:#x}");
    }
    let (r, read) = wait(&mut k, top - 4, 0, 0, 0);
    assert_eq!(
        (r, read),
        (Err(Error::WouldBlock), true),
        "dernier mot permis"
    );
    assert_eq!(
        wait(&mut k, VA, 1 << 32, NO_DEADLINE, 0),
        (Err(Error::InvalidArgument), false)
    );
    // Une faute de la lecture rend son erreur.
    let fault = k.sys_futex_wait(&root, VA, 0, NO_DEADLINE, |_| Err(Error::BadAddress));
    assert_eq!(fault, Err(Error::BadAddress));
    // Mot différent, ou échéance 0 : rien n'attend, aucune page prise.
    let used = k.account(&root).used;
    assert_eq!(
        wait(&mut k, VA, 7, NO_DEADLINE, 8),
        (Err(Error::WouldBlock), true)
    );
    assert_eq!(wait(&mut k, VA, 7, 0, 7), (Err(Error::WouldBlock), true));
    assert_eq!(k.account(&root).used, used);
    assert_eq!(k.r(root.0 + P_FUTEX), 0);
    // Mot égal : l'attente, et la page des seaux débitée à l'appelant.
    assert!(matches!(
        wait(&mut k, VA, 7, NO_DEADLINE, 7),
        (Ok(Waited::Block(_)), true)
    ));
    assert_eq!(k.account(&root).used, used + 1);
    assert_ne!(k.r(root.0 + P_FUTEX), 0);
    // `futex_wake` : même adresse validée, sans lecture ; personne : 0.
    assert_eq!(
        k.sys_futex_wake(&root, 0, VA + 1, 1),
        Err(Error::InvalidArgument)
    );
    assert_eq!(k.sys_futex_wake(&root, 0, 0, 1), Err(Error::BadAddress));
    assert_eq!(
        k.sys_futex_wake(&root, 0, VA, 1),
        Ok(FutexWake {
            woken: 0,
            partial: false
        })
    );
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn futex_wake_serves_one_exact_key_in_order_of_arrival() {
    let mut k = kernel(512);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let other = colliding(2)[1];
    let mut ts = threads_of(&mut k, &root, me, 4);
    let ids: Vec<u64> = ts.iter().map(|t| t.0).collect();
    // 0 et 1 sur VA, 2 sur une autre adresse du même seau, 3 sur VA.
    for (t, addr) in ts.drain(..).zip([VA, VA, other, VA]) {
        futex_block(&mut k, &root, t, addr, NO_DEADLINE);
    }
    assert_eq!(check_futex(&k, root.0), 4);
    assert_eq!(futex_wake(&mut k, &root, VA, 1), 1);
    assert_eq!(futex_wake(&mut k, &root, VA + 4, 9), 0, "clé exacte");
    assert_eq!(futex_wake(&mut k, &root, VA, 0), 0);
    assert_eq!(check_futex(&k, root.0), 3);
    assert_eq!(futex_wake(&mut k, &root, VA, 9), 2);
    let order: Vec<ThreadRef> = core::iter::from_fn(|| k.thread_pick(0)).collect();
    assert_eq!(
        order.iter().map(|t| t.0).collect::<Vec<_>>(),
        [ids[0], ids[1], ids[3]]
    );
    for t in &order {
        assert_eq!(k.thread_take_result(t), Some((SUCCESS_CODE, 0)));
    }
    // L'autre clé du seau est restée.
    assert_eq!(check_futex(&k, root.0), 1);
    assert_eq!(futex_wake(&mut k, &root, other, 1), 1);
    let last = k.thread_pick(0).unwrap();
    assert_eq!(last.0, ids[2]);
    assert_eq!(check_futex(&k, root.0), 0);
    for t in order.into_iter().chain([last]) {
        k.thread_finished(t);
    }
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn futex_wake_takes_at_most_64_threads_per_call() {
    let mut k = kernel(2048);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let n = FUTEX_STEP + 6;
    for t in threads_of(&mut k, &root, me, n as usize) {
        futex_block(&mut k, &root, t, VA, NO_DEADLINE);
    }
    assert_eq!(futex_wake(&mut k, &root, VA, u64::MAX), FUTEX_STEP);
    assert_eq!(check_futex(&k, root.0), 6);
    assert_eq!(futex_wake(&mut k, &root, VA, u64::MAX), 6);
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_bucket_is_walked_at_most_64_keys_per_call_and_resumes() {
    let mut k = kernel(2048);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let n = FUTEX_STEP as usize + 6;
    let addrs = colliding(n + 1);
    for (t, &addr) in threads_of(&mut k, &root, me, n).into_iter().zip(&addrs) {
        futex_block(&mut k, &root, t, addr, NO_DEADLINE);
    }
    assert_eq!(check_futex(&k, root.0), n as u64);
    // Pas de clé de l'anneau depuis la tête du seau jusqu'à la clé `addr`.
    let bucket = k.r(root.0 + P_FUTEX) + 8 * futex::bucket_index(VA);
    let steps_to = |k: &Kernel<TestMachine>, addr: u64| {
        let mut key = k.r(bucket);
        let mut steps = 0;
        while k.r(key + T_FUTEX) != addr {
            key = k.r(key + T_KEY_NEXT);
            steps += 1;
        }
        steps
    };
    // La clé 64 pas après la tête : un premier appel partiel, le suivant la
    // trouve.
    let mut key = k.r(bucket);
    for _ in 0..FUTEX_STEP {
        key = k.r(key + T_KEY_NEXT);
    }
    let last = k.r(key + T_FUTEX);
    assert_eq!(steps_to(&k, last), FUTEX_STEP);
    assert_eq!(
        k.sys_futex_wake(&root, 0, last, 1),
        Ok(FutexWake {
            woken: 0,
            partial: true
        })
    );
    assert_eq!(
        k.sys_futex_wake(&root, 0, last, 1),
        Ok(FutexWake {
            woken: 1,
            partial: false
        })
    );
    // Une clé neuve, après la plus grande : un appel partiel par tranche de
    // 64 pas jusqu'à elle, puis l'attente.
    let read = core::cell::Cell::new(false);
    let fresh = addrs[n];
    let biggest = *addrs[..n].iter().filter(|&&a| a != last).max().unwrap();
    // La tête est n'importe où dans l'anneau : ici, la plus petite clé.
    while k.r(k.r(bucket) + T_FUTEX) != addrs[0] {
        let next = k.r(k.r(bucket) + T_KEY_NEXT);
        k.w(bucket, next);
    }
    let expected = steps_to(&k, biggest) / FUTEX_STEP;
    assert!(expected >= 1, "le test doit traverser une rotation");
    let mut again = 0;
    let b = loop {
        match k.sys_futex_wait(&root, fresh, 0, NO_DEADLINE, word(0, &read)) {
            Ok(Waited::Bits(FUTEX_AGAIN)) => again += 1,
            Ok(Waited::Block(b)) => break b,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(again, expected, "au plus 64 clés par appel");
    let t = threads_of(&mut k, &root, me, 1).pop().unwrap();
    k.thread_block(0, t, b);
    assert_eq!(check_futex(&k, root.0), n as u64);
    // Une adresse absente d'un seau parcouru en deux appels : 0.
    assert_eq!(futex_wake(&mut k, &root, colliding(n + 2)[n + 1], 1), 0);
    for &addr in addrs.iter() {
        futex_wake(&mut k, &root, addr, 1);
    }
    assert_eq!(check_futex(&k, root.0), 0);
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn a_futex_deadline_takes_the_thread_out_of_its_key() {
    let mut k = kernel(512);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let tick = basalte_sched::TICK_NS;
    let mut ts = threads_of(&mut k, &root, me, 3);
    let ids: Vec<u64> = ts.iter().map(|t| t.0).collect();
    // Le fil de tête échoit, puis celui du milieu d'une autre clé.
    for (t, (addr, deadline)) in
        ts.drain(..)
            .zip([(VA, 3 * tick), (VA, NO_DEADLINE), (VA + 4, 5 * tick)])
    {
        futex_block(&mut k, &root, t, addr, deadline);
    }
    k.thread_tick(0, 3);
    let a = k.thread_pick(0).unwrap();
    assert_eq!(a.0, ids[0]);
    assert_eq!(k.thread_take_result(&a), Some((Error::TimedOut.code(), 0)));
    assert_eq!(check_futex(&k, root.0), 2);
    k.thread_tick(0, 5);
    let c = k.thread_pick(0).unwrap();
    assert_eq!(c.0, ids[2]);
    assert_eq!(check_futex(&k, root.0), 1);
    // Réveillé avant son échéance : hors de la roue.
    assert_eq!(futex_wake(&mut k, &root, VA, 5), 1);
    let b = k.thread_pick(0).unwrap();
    assert_eq!(b.0, ids[1]);
    k.thread_tick(0, 100);
    assert_eq!(k.thread_pick(0), None);
    for t in [a, b, c] {
        k.thread_finished(t);
    }
    check(&k, &[&root]);
    k.put(root);
}

#[test]
fn futex_keys_belong_to_one_process_and_die_with_it() {
    let mut k = kernel(1024);
    let root = k.root();
    let start = (k.account(&root), k.machine.free_frames());
    let me = u64::from(basalte_abi::INIT_SELF);
    let h = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    k.sys_process_start(&root, 0, h).unwrap();
    let p = k.process_of(&root, h).unwrap();
    let mine = threads_of(&mut k, &root, me, 1).pop().unwrap();
    futex_block(&mut k, &root, mine, VA, NO_DEADLINE);
    let theirs = threads_of(&mut k, &root, h, 3);
    let child_used = k.account(&p).used;
    for t in theirs {
        futex_block(&mut k, &p, t, VA, NO_DEADLINE);
    }
    // 0.34.0 : la page des seaux est prise avec le deuxième fil, le
    // sommeil ne prend plus rien.
    assert_ne!(k.r(p.0 + P_FUTEX), 0, "page des seaux de l'enfant");
    assert_eq!(k.account(&p).used, child_used, "rien pris au sommeil");
    // Même adresse, autre espace : le réveil de l'enfant ne touche pas la
    // racine.
    assert_eq!(futex_wake(&mut k, &p, VA, 1), 1);
    let woken = k.thread_pick(0).unwrap();
    assert_eq!(k.r(woken.0 + T_PROCESS), p.0);
    k.thread_ready(0, woken);
    assert_eq!(check_futex(&k, p.0), 2);
    assert_eq!(check_futex(&k, root.0), 1);
    // Tué : ses fils sortent de leur clé, sa page revient.
    k.sys_process_kill(&root, h).unwrap();
    settle(&mut k);
    assert_eq!(k.r(p.0 + P_FUTEX), 0);
    assert_eq!(k.thread_pick(0), None);
    assert_eq!(check_futex(&k, root.0), 1);
    k.put(p);
    k.sys_handle_close(&root, h).unwrap();
    for idx in LAST_BOOT_INDEX + 1..k.r(root.0 + P_NEXT_INDEX) {
        let obj = k.slot_of(root.0, idx).map_or(0, |s| k.r(s + S_OBJECT));
        if obj != 0 && k.otype(obj) == ObjectType::Thread as u64 && k.r(obj + T_PROCESS) != root.0 {
            let raw = handle_to(&k, root.0, obj).unwrap();
            k.sys_handle_close(&root, raw).unwrap();
        }
    }
    settle(&mut k);
    assert_eq!(futex_wake(&mut k, &root, VA, 1), 1);
    let t = k.thread_pick(0).unwrap();
    k.thread_finished(t);
    check(&k, &[&root]);
    assert_eq!(k.r(root.0 + P_CHILD), 0);
    let _ = start;
    k.put(root);
}

/// Fils prêts élus dans l'ordre, chacun avec le résultat `code`, rendus à
/// `idle` ; rend leurs adresses.
fn take_ready(k: &mut Kernel<TestMachine>, idle: &mut Vec<ThreadRef>, code: u64) -> Vec<u64> {
    let mut ids = Vec::new();
    while let Some(t) = k.thread_pick(0) {
        assert_eq!(k.thread_take_result(&t), Some((code, 0)));
        ids.push(t.0);
        idle.push(t);
    }
    ids
}

#[test]
fn interleaved_bucket_walks_keep_one_sorted_key_per_address_and_arrival_order() {
    use std::collections::VecDeque;
    let miri = cfg!(miri);
    let (rounds, threads, keys, frames) = if miri {
        (200, 90, 80, 2048)
    } else {
        (4000, 160, 120, 4096)
    };
    let mut k = kernel(frames);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    let tick = basalte_sched::TICK_NS;
    let addrs = colliding(keys);
    let mut rng = Rng(0xF07E);
    let mut idle: Vec<ThreadRef> = threads_of(&mut k, &root, me, threads);
    // Fils qui ont reçu `FUTEX_AGAIN` : leur `futex_wait` reprendra plus
    // tard, entrelacé avec les autres (fil préempté dans l'enveloppe).
    let mut resuming: Vec<(ThreadRef, u64, u64)> = Vec::new();
    // Modèle : fils en attente de chaque adresse, dans l'ordre d'arrivée,
    // et leur échéance (battement, 0 : aucune).
    // Plus de 64 clés dans le seau dès le départ : 66 fils en attente sur
    // des adresses distinctes, et 8 autres dont l'attente reprendra.
    let mut model: BTreeMap<u64, VecDeque<(u64, u64)>> = BTreeMap::new();
    for (i, &addr) in addrs[..74].iter().enumerate() {
        let t = idle.pop().unwrap();
        if i % 9 == 8 {
            resuming.push((t, addr, 0));
        } else {
            model.entry(addr).or_default().push_back((t.0, 0));
            futex_block(&mut k, &root, t, addr, NO_DEADLINE);
        }
    }
    let mut now = 1;
    let mut again = 0;
    k.thread_tick(0, now);
    for _ in 0..rounds {
        match rng.next() % 10 {
            0..=2 if !idle.is_empty() => {
                let t = idle.swap_remove(rng.next() as usize % idle.len());
                let addr = addrs[rng.next() as usize % addrs.len()];
                let when = if rng.next().is_multiple_of(3) {
                    now + 1 + rng.next() % 20
                } else {
                    0
                };
                resuming.push((t, addr, when));
            }
            3..=6 if !resuming.is_empty() => {
                let (t, addr, when) = resuming.swap_remove(rng.next() as usize % resuming.len());
                let deadline = if when == 0 { NO_DEADLINE } else { when * tick };
                let read = core::cell::Cell::new(false);
                match k.sys_futex_wait(&root, addr, 0, deadline, word(0, &read)) {
                    Ok(Waited::Bits(FUTEX_AGAIN)) => {
                        again += 1;
                        resuming.push((t, addr, when));
                    }
                    Ok(Waited::Block(b)) => {
                        model.entry(addr).or_default().push_back((t.0, when));
                        k.thread_block(0, t, b);
                    }
                    other => panic!("{other:?}"),
                }
            }
            7 => {
                let addr = addrs[rng.next() as usize % addrs.len()];
                let n = [1, 2, 3, 200][rng.next() as usize % 4];
                let woken = futex_wake(&mut k, &root, addr, n);
                let q = model.entry(addr).or_default();
                let want: Vec<u64> = (0..woken).map(|_| q.pop_front().unwrap().0).collect();
                assert!(
                    q.is_empty() || woken == n.min(FUTEX_STEP),
                    "réveils manquants"
                );
                let got = take_ready(&mut k, &mut idle, SUCCESS_CODE);
                assert_eq!(got, want, "ordre d'arrivée");
            }
            8 => {
                now += 1 + rng.next() % 4;
                k.thread_tick(0, now);
                let mut expired = BTreeSet::new();
                for q in model.values_mut() {
                    q.retain(|&(t, when)| {
                        let gone = when != 0 && when <= now;
                        if gone {
                            expired.insert(t);
                        }
                        !gone
                    });
                }
                let got: BTreeSet<u64> = take_ready(&mut k, &mut idle, Error::TimedOut.code())
                    .into_iter()
                    .collect();
                assert_eq!(got, expired, "échéances");
            }
            _ => {}
        }
        let waiting: u64 = model.values().map(|q| q.len() as u64).sum();
        if !miri || rng.next().is_multiple_of(10) {
            assert_eq!(check_futex(&k, root.0), waiting);
        }
    }
    assert!(again > 0, "des parcours partiels entrelacés");
    for addr in addrs {
        while futex_wake(&mut k, &root, addr, u64::MAX) != 0 {}
    }
    assert_eq!(check_futex(&k, root.0), 0);
    while let Some(t) = k.thread_pick(0) {
        k.thread_finished(t);
    }
    for t in idle
        .into_iter()
        .chain(resuming.into_iter().map(|(t, _, _)| t))
    {
        k.thread_finished(t);
    }
    check(&k, &[&root]);
    k.put(root);
}

// ---- Entrelacements aléatoires des notifications ----

/// Processus du test d'entrelacement : sa référence, sa poignée dans la
/// table de la racine (0 : la racine elle-même) et ses poignées des deux
/// notifications.
struct Actor {
    p: ProcessRef,
    h: u64,
    notifs: [u64; 2],
}

/// Fils de la roue et de l'étage fin, case par case : chaque fil y attend,
/// liens cohérents, échéance encore à venir.
fn wheel_threads(k: &Kernel<TestMachine>) -> Vec<u64> {
    let (wheel, fine) = (&k.wheel, &k.fine);
    let mut found = Vec::new();
    let heads = wheel.heads().map(|h| (h, false));
    for (head, is_fine) in heads.chain(fine.heads().map(|h| (h, true))) {
        let (mut t, mut prev) = (head, 0);
        while t != 0 {
            assert_eq!(k.r(t + T_STATE), TS_WAITING, "fil de la roue en attente");
            let (tick, due) = (k.r(t + T_DEADLINE), k.r(t + T_DUE));
            if is_fine {
                assert_eq!(tick, 0, "fil de l'étage fin dans la roue");
                assert!(due > fine.now(), "échéance servie encore inscrite");
            } else {
                assert!(tick > wheel.now(), "échéance servie encore inscrite");
                assert_ne!(due, 0, "fil de la roue sans échéance");
            }
            assert_eq!(k.r(t + T_WHEEL_PREV), prev, "lien précédent de la roue");
            found.push(t);
            prev = t;
            t = k.r(t + T_WHEEL_NEXT);
        }
    }
    found
}

/// Invariants des notifications après chaque pas : aucun fil dans deux
/// listes (files, attentes), chaque liste conforme à l'état de ses fils ;
/// la roue porte exactement les attentes à échéance ; aucun bit en
/// attente tant qu'un fil d'un processus vivant attend, sauf si le fil en
/// tête est d'un mourant (borne [`SIGNAL_SKIP`] atteinte : les bits sont
/// gardés et repassés à chaque sortie d'attente, jusqu'au premier vivant) ;
/// aucun fil d'un processus déjà mourant au pas précédent n'a reçu de bits
/// depuis. Rend les fils en file réveillés avec des bits, pour le pas
/// suivant, et vrai si des bits sont gardés devant un fil vivant.
fn interleave_invariants(
    k: &Kernel<TestMachine>,
    notifs: &[u64],
    woken_before: &[u64],
    dying_before: &[u64],
) -> (Vec<u64>, bool) {
    let mut held = false;
    let mut seen: Vec<u64> = Vec::new();
    let mut woken = Vec::new();
    let (heads, _) = k.queues[0].parts();
    for head in heads {
        let (mut t, mut prev) = (head, 0);
        while t != 0 {
            assert!(!seen.contains(&t), "fil {t:#x} dans deux listes");
            seen.push(t);
            assert_eq!(k.r(t + T_STATE), TS_QUEUED, "fil en file");
            assert_eq!(k.r(t + T_WAIT_PREV), prev, "lien précédent de la file");
            if k.r(t + T_RESULT) == SUCCESS_CODE + 1 && k.r(t + T_VALUE) != 0 {
                woken.push(t);
                assert!(
                    woken_before.contains(&t) || !dying_before.contains(&k.r(t + T_PROCESS)),
                    "fil {t:#x} d'un processus mourant réveillé avec des bits"
                );
            }
            prev = t;
            t = k.r(t + T_NEXT);
        }
    }
    let mut timed = Vec::new();
    for &n in notifs {
        let (mut t, mut prev) = (k.r(n + N_HEAD), 0);
        let mut live_waiter = false;
        while t != 0 {
            assert!(!seen.contains(&t), "fil {t:#x} dans deux listes");
            seen.push(t);
            assert_eq!(k.r(t + T_STATE), TS_WAITING, "fil en attente");
            assert_eq!(k.r(t + T_WAIT_ON), n, "notification attendue");
            assert_eq!(k.r(t + T_WAIT_PREV), prev, "lien précédent de l'attente");
            live_waiter |= k.state(k.r(t + T_PROCESS)) < PROCESS_DYING;
            if k.r(t + T_DUE) != 0 {
                timed.push(t);
            }
            prev = t;
            t = k.r(t + T_NEXT);
        }
        assert_eq!(k.r(n + N_TAIL), prev, "queue de l'attente");
        let head = k.r(n + N_HEAD);
        let dying_head = head != 0 && k.state(k.r(head + T_PROCESS)) >= PROCESS_DYING;
        assert!(
            k.r(n + N_BITS) == 0 || !live_waiter || dying_head,
            "bits {:#x} en attente alors qu'un fil vivant attend",
            k.r(n + N_BITS)
        );
        held |= k.r(n + N_BITS) != 0 && live_waiter;
    }
    let mut wheel = wheel_threads(k);
    wheel.sort_unstable();
    timed.sort_unstable();
    assert_eq!(wheel, timed, "roue et attentes à échéance");
    (woken, held)
}

/// Ce qu'une séquence a exercé : attentes bloquées (dont à échéance),
/// réveils par des bits, réveils par l'échéance, processus tués ou finis
/// avec des fils en attente, pas avec des fils en attente.
#[derive(Default)]
struct Exercised {
    blocked: u64,
    timed: u64,
    woken: u64,
    timed_out: u64,
    ended_waiting: u64,
    waiting_steps: u64,
    /// Pas finis avec des bits gardés devant un fil vivant (foule).
    held_steps: u64,
    /// Signaux qui ont atteint leur borne devant un fil vivant (foule).
    held_signals: u64,
}

impl Exercised {
    fn add(&mut self, other: &Self) {
        self.blocked += other.blocked;
        self.timed += other.timed;
        self.woken += other.woken;
        self.timed_out += other.timed_out;
        self.ended_waiting += other.ended_waiting;
        self.waiting_steps += other.waiting_steps;
        self.held_steps += other.held_steps;
        self.held_signals += other.held_signals;
    }
}

/// Fils au plus d'un enfant « foule » : assez pour que plus de
/// [`SIGNAL_SKIP`] fils d'un mourant attendent devant un fil vivant.
const CROWD: u64 = SIGNAL_SKIP + 16;

/// Enfant du test d'entrelacement : processus démarré (limite `quota`),
/// deux notifications de la racine accordées (`SEND`, `RECEIVE`) ; rien si
/// la racine n'a plus de quoi le payer (un enfant mort pas encore démonté
/// tient sa limite).
fn interleave_child(
    k: &mut Kernel<TestMachine>,
    root: &ProcessRef,
    notifs: [u64; 2],
    band: u64,
    quota: u64,
) -> Option<Actor> {
    let h = k.sys_process_create(root, quota, band, 0, 0).ok()?;
    let granted = notifs.map(|n| k.sys_process_grant(root, h, n, SEND | RECEIVE).unwrap());
    k.sys_process_start(root, 0, h).unwrap();
    let p = k.process_of(root, h).unwrap();
    Some(Actor {
        p,
        h,
        notifs: granted,
    })
}

/// Un fil de plus pour `target` (poignée de la racine), prêt ; rien si le
/// processus meurt ou en a déjà trois (bien moins que `SIGNAL_SKIP`).
fn interleave_thread(k: &mut Kernel<TestMachine>, root: &ProcessRef, p: u64, target: u64) {
    if k.state(p) >= PROCESS_DYING || k.r(p + P_THREADS) >= 3 {
        return;
    }
    if let Ok((th, t)) = k.sys_thread_create(root, target, &spec(VA, VA + 16 * PAGE), 64) {
        k.sys_handle_close(root, th).unwrap();
        k.thread_ready(0, t);
    }
}

/// Échéance des fils de la foule ajoutés au battement `tick`.
fn crowd_deadline(tick: u64, pick: usize) -> u64 {
    (tick + 3 + (pick >> 40) as u64 % 4) * basalte_sched::TICK_NS
}

/// La foule `a` est tuée si elle vit et a plus de [`SIGNAL_SKIP`] fils,
/// un fil vivant de la racine attendant `n` derrière elle ; puis,
/// selon `pick`, un signal de la racine sur `n` (sa poignée) avant le
/// démontage, qui atteint sa borne s'il reste plus de `SIGNAL_SKIP` fils
/// de la foule en tête, et le démontage servi au même battement (sans
/// échéance servie, comme le répartiteur qui reprend sans se reposer),
/// jusqu'à sa fin (au plus 64 fois) : sans notification entre-temps, seuls les fils qui
/// sortent de l'attente repassent les bits gardés. Rend `None` si elle
/// n'est pas tuée, sinon vrai si le signal a gardé ses bits (`obj` :
/// l'objet de `n`) devant un fil vivant.
fn kill_crowd(
    k: &mut Kernel<TestMachine>,
    root: &ProcessRef,
    a: &Actor,
    (n, obj): (u64, u64),
    tick: u64,
    pick: usize,
) -> Option<bool> {
    if k.r(a.p.0 + P_THREADS) <= SIGNAL_SKIP || k.state(a.p.0) >= PROCESS_DYING {
        return None;
    }
    // Un fil vivant de la racine attend derrière la foule, à l'échéance
    // des derniers fils de la foule (même battement) ou sans échéance.
    let me = u64::from(basalte_abi::INIT_SELF);
    if let Ok((th, t)) = k.sys_thread_create(root, me, &spec(VA, VA + 16 * PAGE), 64) {
        k.sys_handle_close(root, th).unwrap();
        let deadline = if (pick >> 5) & 1 == 0 {
            NO_DEADLINE
        } else {
            crowd_deadline(tick, pick)
        };
        match k.sys_wait(root, n, deadline) {
            Ok(Waited::Block(b)) => k.thread_block(0, t, b),
            _ => k.thread_ready(0, t),
        }
    }
    k.sys_process_kill(root, a.h).unwrap();
    let mut held = false;
    if pick & 8 == 0 {
        k.sys_notify(root, 0, n, 1 << (pick % 8)).unwrap();
        let mut t = k.r(obj + N_HEAD);
        while t != 0 && k.r(obj + N_BITS) != 0 {
            held |= k.state(k.r(t + T_PROCESS)) < PROCESS_DYING;
            t = k.r(t + T_NEXT);
        }
        if pick & 16 == 0 {
            for _ in 0..64 {
                if !k.served_at_tick(0, tick) {
                    break;
                }
            }
        }
    }
    Some(held)
}

/// Une séquence aléatoire (graine `seed`, `steps` pas) sur la racine et
/// trois enfants, autour de deux notifications de la racine accordées à
/// chacun : élections, `wait` sans attendre, sans ou avec échéance,
/// `notify`, battements (échéances et démontage), cession, fin de fil, fin
/// de processus, `process_kill`, fermeture de poignées, nouveaux fils, et
/// un enfant mort remplacé par un nouveau ; invariants après chaque pas,
/// puis tout est défait. Avec `crowd`, le premier enfant est une « foule »
/// : des lots de fils qui attendent aussitôt créés (comme élus puis
/// bloqués), jusqu'à [`CROWD`] fils, pour qu'à sa mort plus de
/// [`SIGNAL_SKIP`] fils de mourant précèdent un fil vivant (borne du
/// signal atteinte, bits gardés puis repassés par les sorties d'attente).
fn interleave(seed: u64, steps: usize, crowd: bool) -> Exercised {
    let mut k = kernel(if crowd { 4096 } else { 512 });
    let quota_of = |slot: usize| if crowd && slot == 0 { 1024 } else { 32 };
    let root = k.root();
    let mut rng = Rng(seed);
    let mut seen = Exercised::default();
    let notifs = [
        k.sys_notification_create(&root).unwrap(),
        k.sys_notification_create(&root).unwrap(),
    ];
    let objs = notifs.map(|h| k.lookup(&root, h).unwrap().object);
    let crowd_notif = (notifs[0], objs[0]);
    let me = u64::from(basalte_abi::INIT_SELF);
    // Les acteurs remplacés restent (leurs fils peuvent encore être élus
    // ou attendre) ; `children` désigne les trois enfants du moment.
    let mut actors = Vec::from([Actor {
        p: k.root(),
        h: 0,
        notifs,
    }]);
    let mut children = [1, 2, 3];
    for band in 1..=3 {
        let child =
            interleave_child(&mut k, &root, notifs, band, quota_of(band as usize - 1)).unwrap();
        actors.push(child);
    }
    let first: Vec<(u64, u64)> = actors
        .iter()
        .enumerate()
        .map(|(i, a)| (a.p.0, if i == 0 { me } else { a.h }))
        .collect();
    for (p, target) in first {
        for _ in 0..2 {
            interleave_thread(&mut k, &root, p, target);
        }
    }
    let actor_of = |k: &Kernel<TestMachine>, actors: &[Actor], t: &ThreadRef| {
        let p = k.r(t.0 + T_PROCESS);
        actors.iter().position(|a| a.p.0 == p).unwrap()
    };
    let mut current: Option<ThreadRef> = None;
    let mut tick = 0;
    let (mut woken, mut dying) = (Vec::new(), Vec::new());
    for _ in 0..steps {
        let r = rng.next();
        let pick = (r >> 8) as usize;
        let waiting_before: u64 = objs.iter().map(|&n| u64::from(k.r(n + N_HEAD) != 0)).sum();
        match r % 32 {
            0..=5 => {
                if current.is_none() {
                    current = k.thread_pick(0);
                    if let Some(t) = &current {
                        let p = k.r(t.0 + T_PROCESS);
                        assert!(k.state(p) < PROCESS_DYING, "fil d'un mourant élu");
                        match k.thread_take_result(t) {
                            Some((SUCCESS_CODE, _)) => seen.woken += 1,
                            Some(_) => seen.timed_out += 1,
                            None => {}
                        }
                    }
                }
            }
            6..=13 => {
                if let Some(t) = current.take() {
                    let a = &actors[actor_of(&k, &actors, &t)];
                    let deadline = match pick % 3 {
                        0 => 0,
                        1 => NO_DEADLINE,
                        _ => (tick + 1 + (pick >> 2) as u64 % 4) * basalte_sched::TICK_NS,
                    };
                    match k.sys_wait(&a.p, a.notifs[(pick >> 4) & 1], deadline) {
                        Ok(Waited::Block(b)) => {
                            seen.blocked += 1;
                            seen.timed += u64::from(deadline != NO_DEADLINE);
                            k.thread_block(0, t, b);
                        }
                        _ => current = Some(t),
                    }
                }
            }
            14..=18 => {
                // Par le fil courant, ou par la racine sans fil élu.
                let a = match &current {
                    Some(t) => actor_of(&k, &actors, t),
                    None => 0,
                };
                let a = &actors[a];
                let _ = k.sys_notify(&a.p, 0, a.notifs[pick & 1], 1 << ((pick >> 1) % 8));
            }
            19..=21 => {
                tick += 1 + (pick % 3) as u64;
                k.served_at_tick(0, tick);
            }
            22 => {
                if let Some(t) = current.take() {
                    k.thread_ready(0, t);
                }
            }
            23 | 24 => {
                if let Some(t) = current.take() {
                    if pick.is_multiple_of(2) || actor_of(&k, &actors, &t) == 0 {
                        k.thread_finished(t);
                    } else {
                        seen.ended_waiting += waiting_before;
                        k.thread_process_ends(&t, End::Exited(0));
                        k.thread_finished(t);
                    }
                }
            }
            25 | 26 if crowd => {
                // Toujours sur la première notification : une seule file
                // assez longue.
                let a = &actors[children[0]];
                for i in 0..16 {
                    if k.state(a.p.0) >= PROCESS_DYING || k.r(a.p.0 + P_THREADS) >= CROWD {
                        break;
                    }
                    let Ok((th, t)) =
                        k.sys_thread_create(&root, a.h, &spec(VA, VA + 16 * PAGE), 64)
                    else {
                        break;
                    };
                    k.sys_handle_close(&root, th).unwrap();
                    let deadline = if (pick >> (2 * i)) & 1 != 0 {
                        NO_DEADLINE
                    } else {
                        crowd_deadline(tick, pick)
                    };
                    match k.sys_wait(&a.p, a.notifs[0], deadline) {
                        Ok(Waited::Block(b)) => {
                            seen.blocked += 1;
                            seen.timed += u64::from(deadline != NO_DEADLINE);
                            k.thread_block(0, t, b);
                        }
                        _ => k.thread_ready(0, t),
                    }
                }
                // Foule assez nombreuse : tuée aussitôt (une fois sur deux),
                // ses dernières échéances encore à venir.
                if (pick >> 48) & 1 == 0
                    && let Some(held) =
                        kill_crowd(&mut k, &root, &actors[children[0]], crowd_notif, tick, pick)
                {
                    seen.ended_waiting += waiting_before;
                    seen.held_signals += u64::from(held);
                }
            }
            25..=27 => {
                let i = if pick.is_multiple_of(4) {
                    0
                } else {
                    children[pick % 3]
                };
                let target = if i == 0 { me } else { actors[i].h };
                interleave_thread(&mut k, &root, actors[i].p.0, target);
            }
            28 => {
                // La foule n'est tuée qu'assez nombreuse pour dépasser la
                // borne du signal.
                let i = children[pick % 3];
                if crowd && i == children[0] {
                    if let Some(held) =
                        kill_crowd(&mut k, &root, &actors[i], crowd_notif, tick, pick)
                    {
                        seen.ended_waiting += waiting_before;
                        seen.held_signals += u64::from(held);
                    }
                } else if k.sys_process_kill(&root, actors[i].h).is_ok() {
                    seen.ended_waiting += waiting_before;
                }
            }
            29 => {
                let a = &actors[children[pick % 3]];
                let _ = k.sys_handle_close(&a.p, a.notifs[(pick >> 2) & 1]);
            }
            _ => {
                // Un enfant mort est remplacé : sa poignée fermée, son
                // processus encore démonté peut-être, ses fils encore listés.
                let slot = pick % 3;
                let old = children[slot];
                if k.state(actors[old].p.0) >= PROCESS_DYING && actors[old].h != 0 {
                    k.sys_handle_close(&root, actors[old].h).unwrap();
                    actors[old].h = 0;
                }
                if actors[old].h == 0
                    && let Some(child) =
                        interleave_child(&mut k, &root, notifs, 1 + slot as u64, quota_of(slot))
                {
                    actors.push(child);
                    children[slot] = actors.len() - 1;
                    let i = children[slot];
                    for _ in 0..2 {
                        interleave_thread(&mut k, &root, actors[i].p.0, actors[i].h);
                    }
                }
            }
        }
        // Retour d'appel : un fil dont le processus meurt ne reprend pas.
        if current.as_ref().is_some_and(|t| k.thread_must_end(t)) {
            k.thread_finished(current.take().unwrap());
        }
        let held;
        (woken, held) = interleave_invariants(&k, &objs, &woken, &dying);
        seen.held_steps += u64::from(held);
        dying = actors
            .iter()
            .filter(|a| k.state(a.p.0) >= PROCESS_DYING)
            .map(|a| a.p.0)
            .collect();
        seen.waiting_steps += u64::from(waiting_before != 0);
        assert_eq!(k.finish_refusals(), 0, "fil fini deux fois");
    }
    // Défait : enfants tués, fils de la racine réveillés et finis.
    if let Some(t) = current.take() {
        k.thread_finished(t);
    }
    for &i in &children {
        let _ = k.sys_process_kill(&root, actors[i].h);
    }
    for _ in 0..64 {
        tick += 1;
        k.served_at_tick(0, tick);
        for &n in &notifs {
            k.sys_notify(&root, 0, n, 1).unwrap();
        }
        while let Some(t) = k.thread_pick(0) {
            k.thread_finished(t);
        }
    }
    for a in actors.drain(1..) {
        if a.h != 0 {
            k.sys_handle_close(&root, a.h).unwrap();
        }
        k.put(a.p);
    }
    let first = actors.pop().unwrap();
    k.put(first.p);
    for n in notifs {
        k.sys_handle_close(&root, n).unwrap();
    }
    settle(&mut k);
    check(&k, &[&root]);
    k.put(root);
    seen
}

/// Entrelacements aléatoires des notifications (constat de la clôture du
/// jalon 1.5 : la correction de N1 ne reposait que sur des tests ciblés).
/// Sur l'hôte, 64 graines de 2 000 pas ; sous Miri, deux séquences de 300
/// pas dont les graines ont été choisies (sur l'hôte) pour exercer chaque
/// issue d'une attente au moins six fois. Plus de `SIGNAL_SKIP` fils de
/// mourants devant un fil vivant : test suivant (foule).
#[test]
fn random_interleavings_keep_notifications_waits_and_the_wheel_consistent() {
    let (seeds, steps): (Vec<u64>, usize) = if cfg!(miri) {
        (Vec::from([106, 396]), 300)
    } else {
        ((1..=64).collect(), 2000)
    };
    let all = interleave_seeds(&seeds, steps, false);
    assert_eq!(
        all.held_steps + all.held_signals,
        0,
        "borne du signal atteinte sans foule"
    );
}

/// Entrelacements aléatoires avec une foule : plus de `SIGNAL_SKIP` fils
/// d'un mourant devant un fil vivant, bits gardés par la borne du signal
/// puis repassés à chaque sortie d'attente (démontage, échéance), échus
/// réveillés entre-temps par ces bits. Sur l'hôte, 32 graines de 2 000
/// pas ; sous Miri, une séquence choisie sur l'hôte.
#[test]
fn random_interleavings_with_a_crowd_keep_held_bits_moving_to_live_waiters() {
    let (seeds, steps): (Vec<u64>, usize) = if cfg!(miri) {
        (Vec::from([CROWD_MIRI_SEED]), 400)
    } else {
        ((1..=32).collect(), 2000)
    };
    let all = interleave_seeds(&seeds, steps, true);
    let least = if cfg!(miri) { 1 } else { 6 };
    assert!(
        all.held_steps >= least && all.held_signals >= least,
        "bits gardés : {} pas, {} signaux",
        all.held_steps,
        all.held_signals
    );
}

/// Graine de la séquence avec foule exécutée sous Miri : choisie sur
/// l'hôte parmi 400 (400 pas : un signal borné, chaque issue d'une attente
/// au moins six fois).
const CROWD_MIRI_SEED: u64 = 320;

/// Séquences `seeds` de `steps` pas (`interleave`), et contrôle qu'elles
/// exercent bien ce qu'elles prétendent : au moins un pas sur dix avec un
/// fil en attente, et chaque issue d'une attente (au moins une fois pour
/// mille pas ; six fois sous Miri).
fn interleave_seeds(seeds: &[u64], steps: usize, crowd: bool) -> Exercised {
    let mut all = Exercised::default();
    for &seed in seeds {
        all.add(&interleave(
            seed.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            steps,
            crowd,
        ));
    }
    let n = seeds.len() as u64 * steps as u64;
    std::eprintln!(
        "entrelacements : {} attentes ({} à échéance), {} réveils, {} échéances, {} fins avec attente, {} pas sur {n} avec attente, {} avec bits gardés, {} signaux bornés",
        all.blocked,
        all.timed,
        all.woken,
        all.timed_out,
        all.ended_waiting,
        all.waiting_steps,
        all.held_steps,
        all.held_signals
    );
    assert!(all.waiting_steps * 10 >= n, "trop peu d'attentes");
    for (what, count) in [
        ("attentes", all.blocked),
        ("échéances posées", all.timed),
        ("réveils", all.woken),
        ("échéances servies", all.timed_out),
        ("fins avec attente", all.ended_waiting),
    ] {
        assert!(
            count * 1000 >= n && count >= 6,
            "{what} : {count} sur {n} pas"
        );
    }
    all
}

mod attach;
mod audit;
mod clock;
mod deadlines;
mod dma;
mod fastpath;
mod interrupts;
mod ioports;
mod launch;
mod lend;
mod log;
mod messages;
mod orphan;
mod pin;
mod power;
mod review17;
mod revocable;
mod revoke;
mod smp;
mod stats;
mod window;

#[test]
fn the_acpi_copy_is_sealed_read_only_memory_at_index_7() {
    // N10 (jalon 1.7) : le noyau remplit une `Memory` anonyme de la racine
    // puis la donne à `init` à l'indice 7, `READ`, `MAP` et `DUPLICATE`
    // (pour la donner aux services), scellée : aucune projection
    // inscriptible, dans aucun processus, jamais.
    let mut k = kernel(256);
    let root = k.root();
    let mem = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    k.back_page(&root, mem, 0).unwrap();
    let obj = k.lookup(&root, mem).unwrap().object;
    k.install_acpi_tables(mem).unwrap();
    assert_eq!(
        k.lookup(&root, mem),
        Err(Error::InvalidHandle),
        "poignée du noyau fermée"
    );
    let seven = u64::from(basalte_abi::INIT_ACPI_TABLES);
    let cap = k.lookup(&root, seven).unwrap();
    assert_eq!(cap.object, obj);
    assert_eq!(cap.otype, ObjectType::Memory);
    assert_eq!(cap.rights, Rights::READ | Rights::MAP | Rights::DUPLICATE);
    assert_ne!(k.flags(obj) & FLAG_SEALED, 0, "scellée");
    let me = u64::from(basalte_abi::INIT_SELF);
    assert_eq!(
        k.sys_memory_map(&root, me, seven, VA, 0, 2, R | W),
        Err(Error::AccessDenied)
    );
    k.sys_memory_map(&root, me, seven, VA, 0, 2, R).unwrap();
    assert_eq!(
        k.sys_memory_protect(&root, me, VA, 2, R | W),
        Err(Error::AccessDenied)
    );
    // Donnée à un enfant, elle reste en lecture seule ; une dérivée aussi.
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let granted = k
        .sys_process_grant(
            &root,
            child,
            seven,
            u64::from((Rights::READ | Rights::MAP).bits()),
        )
        .unwrap();
    let cp = k.process_of(&root, child).unwrap();
    assert_eq!(
        k.sys_memory_map(&cp, me, granted, VA, 0, 1, R | W),
        Err(Error::AccessDenied)
    );
    // `init` peut la fermer (V2) : l'objet meurt avec sa dernière poignée.
    k.sys_memory_unmap(&root, me, VA, 2).unwrap();
    k.sys_handle_close(&root, seven).unwrap();
    k.put(cp);
    k.sys_object_destroy(&root, child).unwrap();
    k.put(root);
}

#[test]
fn the_smbios_copy_is_sealed_read_only_memory_at_index_12() {
    // 0.9.0 : comme la copie des tables ACPI, à son propre indice. Elle
    // porte des numéros de série : lecture seule, et rien ne la pose
    // ailleurs.
    let mut k = kernel(256);
    let root = k.root();
    let mem = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    k.back_page(&root, mem, 0).unwrap();
    let obj = k.lookup(&root, mem).unwrap().object;
    let twelve = u64::from(basalte_abi::INIT_SMBIOS_TABLES);
    assert_eq!(twelve, 12);
    // Un objet créé avant ne s'est pas posé à l'indice réservé.
    assert_eq!(k.lookup(&root, twelve), Err(Error::InvalidHandle));
    assert!(mem > twelve);
    k.install_smbios_tables(mem).unwrap();
    assert_eq!(k.lookup(&root, mem), Err(Error::InvalidHandle));
    let cap = k.lookup(&root, twelve).unwrap();
    assert_eq!(cap.object, obj);
    assert_eq!(cap.otype, ObjectType::Memory);
    assert_eq!(cap.rights, Rights::READ | Rights::MAP | Rights::DUPLICATE);
    assert_ne!(k.flags(obj) & FLAG_SEALED, 0, "scellée");
    // L'indice des tables ACPI n'est pas servi par elle.
    let seven = u64::from(basalte_abi::INIT_ACPI_TABLES);
    assert_eq!(k.lookup(&root, seven), Err(Error::InvalidHandle));
    let me = u64::from(basalte_abi::INIT_SELF);
    assert_eq!(
        k.sys_memory_map(&root, me, twelve, VA, 0, 2, R | W),
        Err(Error::AccessDenied)
    );
    k.sys_memory_map(&root, me, twelve, VA, 0, 2, R).unwrap();
    assert_eq!(
        k.sys_memory_protect(&root, me, VA, 2, R | W),
        Err(Error::AccessDenied)
    );
    // Une seconde copie ne remplace pas la première.
    let again = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    assert_eq!(k.install_smbios_tables(again), Err(Error::Busy));
    assert!(k.lookup(&root, again).is_ok());
    // Les mêmes refus que pour la copie ACPI.
    let n = k.sys_notification_create(&root).unwrap();
    assert_eq!(k.install_smbios_tables(n), Err(Error::InvalidArgument));
    assert_eq!(k.install_smbios_tables(0x7FFF), Err(Error::InvalidHandle));
    k.sys_memory_unmap(&root, me, VA, 2).unwrap();
    k.put(root);
}

#[test]
fn only_a_fresh_anonymous_memory_of_the_root_becomes_the_acpi_copy() {
    let mut k = kernel(256);
    let root = k.root();
    let me = u64::from(basalte_abi::INIT_SELF);
    // Projetée inscriptible : refusée, rien ne change.
    let mapped = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    k.sys_memory_map(&root, me, mapped, VA, 0, 1, R | W)
        .unwrap();
    assert_eq!(k.install_acpi_tables(mapped), Err(Error::InvalidArgument));
    assert!(k.lookup(&root, mapped).is_ok());
    // Une `ReadOnlyRam` ou l'image : refusées ; un autre type aussi.
    k.install_boot_image(0x40_0000, 1).unwrap();
    let six = u64::from(basalte_abi::INIT_BOOT_IMAGE);
    assert_eq!(k.install_acpi_tables(six), Err(Error::InvalidArgument));
    let n = k.sys_notification_create(&root).unwrap();
    assert_eq!(k.install_acpi_tables(n), Err(Error::InvalidArgument));
    assert_eq!(k.install_acpi_tables(0x7FFF), Err(Error::InvalidHandle));
    let seven = u64::from(basalte_abi::INIT_ACPI_TABLES);
    assert_eq!(k.lookup(&root, seven), Err(Error::InvalidHandle));
    // Une seule fois.
    let fresh = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    k.install_acpi_tables(fresh).unwrap();
    let again = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    assert_eq!(k.install_acpi_tables(again), Err(Error::Busy));
    let obj = k.lookup(&root, again).unwrap().object;
    assert_eq!(
        k.flags(obj) & FLAG_SEALED,
        0,
        "refusée, elle n'est pas scellée"
    );
    k.put(root);
}

// ---- Tampon GOP d'`init` (E4, jalon 1.7) ----

const FB_PAGE: u64 = 0x8000_0000 / 4096;

/// Tampon dérivé de la racine des périphériques comme le fait le noyau :
/// lecture, écriture, projection, duplication, écriture combinée.
fn derived_framebuffer(k: &mut Kernel<TestMachine>, root: &ProcessRef, pages: u64) -> u64 {
    let rights = Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE;
    k.sys_memory_derive(
        root,
        DEVICE_ROOT,
        FB_PAGE,
        pages,
        u64::from(rights.bits()),
        basalte_abi::CACHE_WRITE_COMBINING,
    )
    .unwrap()
}

/// Mode de cache lu par `handle_info` (0.37.0).
fn cache_of(k: &mut Kernel<TestMachine>, who: &ProcessRef, h: u64) -> u64 {
    let (word, _, _) = k.sys_handle_info(who, h, 0).unwrap();
    word >> basalte_abi::INFO_CACHE_SHIFT & basalte_abi::INFO_CACHE_MASK
}

/// OB-5 (0.37.0) : le mode de cache d'une plage de périphérique se choisit
/// en la dérivant de la racine. Une dérivée en hérite, sans pouvoir le
/// changer : deux projections de la même page n'ont plus deux modes par le
/// fait d'un détenteur. Il se lit par `handle_info`.
#[test]
fn the_cache_mode_is_chosen_at_the_device_root_and_inherited() {
    use basalte_abi::{
        CACHE_DEFAULT, CACHE_WRITE_COMBINING, INFO_CACHE_UNCACHED, INFO_CACHE_WRITE_BACK,
        INFO_CACHE_WRITE_COMBINING,
    };
    let mut k = kernel_with_devices(256);
    let root = k.root();
    let rights = u64::from((Rights::READ | Rights::MAP | Rights::DUPLICATE).bits());
    let combined = derived_framebuffer(&mut k, &root, 4);
    assert_eq!(
        cache_of(&mut k, &root, combined),
        INFO_CACHE_WRITE_COMBINING
    );
    // Sans rien choisir, puis en redemandant le mode hérité.
    for asked in [CACHE_DEFAULT, CACHE_WRITE_COMBINING] {
        let d = k
            .sys_memory_derive(&root, combined, 1, 2, rights, asked)
            .unwrap();
        assert_eq!(
            cache_of(&mut k, &root, d),
            INFO_CACHE_WRITE_COMBINING,
            "{asked}"
        );
        // Et la dérivée d'une dérivée.
        let e = k
            .sys_memory_derive(&root, d, 1, 1, rights, CACHE_DEFAULT)
            .unwrap();
        assert_eq!(
            cache_of(&mut k, &root, e),
            INFO_CACHE_WRITE_COMBINING,
            "{asked}"
        );
    }
    let plain = k
        .sys_memory_derive(&root, DEVICE_ROOT, FB_PAGE + 8, 4, rights, CACHE_DEFAULT)
        .unwrap();
    assert_eq!(cache_of(&mut k, &root, plain), INFO_CACHE_UNCACHED);
    let d = k
        .sys_memory_derive(&root, plain, 0, 1, rights, CACHE_DEFAULT)
        .unwrap();
    assert_eq!(cache_of(&mut k, &root, d), INFO_CACHE_UNCACHED);
    assert_eq!(
        k.sys_memory_derive(&root, plain, 0, 1, rights, CACHE_WRITE_COMBINING),
        Err(Error::AccessDenied)
    );
    assert_eq!(
        k.sys_memory_derive(&root, plain, 0, 1, rights, 2),
        Err(Error::InvalidArgument)
    );
    // Mémoire vive : `WB`.
    let ram = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    assert_eq!(cache_of(&mut k, &root, ram), INFO_CACHE_WRITE_BACK);
}

/// 0.7.13 : le noyau cesse de dessiner quand le tampon d'écran est
/// projeté. Il le reconnaît à la plage physique de la mémoire projetée,
/// que seule une mémoire de périphérique annonce.
#[test]
fn a_device_memory_tells_its_physical_span_and_no_other_does() {
    let mut k = kernel_with_devices(256);
    let root = k.root();
    let fb = derived_framebuffer(&mut k, &root, 3);
    assert_eq!(k.device_span(&root, fb), Some((FB_PAGE * 4096, 3)));
    k.install_framebuffer(fb).unwrap();
    let four = u64::from(basalte_abi::INIT_FRAMEBUFFER);
    assert_eq!(k.device_span(&root, four), Some((FB_PAGE * 4096, 3)));
    // Une poignée donnée à un enfant désigne la même plage.
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let bits = u64::from((Rights::READ | Rights::WRITE | Rights::MAP).bits());
    let granted = k.sys_process_grant(&root, child, four, bits).unwrap();
    let child_ref = k.process_of(&root, child).unwrap();
    assert_eq!(
        k.device_span(&child_ref, granted),
        Some((FB_PAGE * 4096, 3))
    );
    k.put(child_ref);
    // Mémoire vive, autre objet, poignée absente : rien.
    let ram = k.sys_memory_create(&root, 2, 0, 0).unwrap();
    assert_eq!(k.device_span(&root, ram), None);
    assert_eq!(k.device_span(&root, child), None);
    assert_eq!(k.device_span(&root, 0x7FFF), None);
}

#[test]
fn the_framebuffer_is_device_memory_at_index_4() {
    // E4 : le noyau pose à l'indice 4 d'`init` le tampon GOP, dérivé de la
    // racine des périphériques (jamais de la mémoire vive), et ferme sa
    // poignée ; `init` peut l'écrire, le projeter et le donner.
    let mut k = kernel_with_devices(256);
    let root = k.root();
    let fb = derived_framebuffer(&mut k, &root, 3);
    let obj = k.lookup(&root, fb).unwrap().object;
    k.install_framebuffer(fb).unwrap();
    assert_eq!(
        k.lookup(&root, fb),
        Err(Error::InvalidHandle),
        "poignée du noyau fermée"
    );
    let four = u64::from(basalte_abi::INIT_FRAMEBUFFER);
    let cap = k.lookup(&root, four).unwrap();
    assert_eq!(cap.object, obj);
    assert_eq!(cap.otype, ObjectType::Memory);
    // `TRANSFER` depuis 0.7.15 (QB-15) : un pilote d'écran le passe au
    // compositeur dans un message.
    assert_eq!(
        cap.rights,
        Rights::READ | Rights::WRITE | Rights::MAP | Rights::DUPLICATE | Rights::TRANSFER
    );
    let me = u64::from(basalte_abi::INIT_SELF);
    k.sys_memory_map(&root, me, four, VA, 0, 3, R | W).unwrap();
    // Donné à un enfant sans `DUPLICATE` : il l'écrit, ne le redonne pas.
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let granted = k
        .sys_process_grant(
            &root,
            child,
            four,
            u64::from((Rights::READ | Rights::WRITE | Rights::MAP).bits()),
        )
        .unwrap();
    let cp = k.process_of(&root, child).unwrap();
    k.sys_memory_map(&cp, me, granted, VA, 0, 3, R | W).unwrap();
    k.sys_memory_unmap(&cp, me, VA, 3).unwrap();
    k.sys_memory_unmap(&root, me, VA, 3).unwrap();
    k.sys_handle_close(&root, four).unwrap();
    k.put(cp);
    k.sys_object_destroy(&root, child).unwrap();
    k.put(root);
}

#[test]
fn only_device_memory_becomes_the_framebuffer_once() {
    let mut k = kernel_with_devices(256);
    let root = k.root();
    let four = u64::from(basalte_abi::INIT_FRAMEBUFFER);
    // Mémoire vive anonyme, image de démarrage, autre type : refusés.
    let ram = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    assert_eq!(k.install_framebuffer(ram), Err(Error::InvalidArgument));
    assert!(k.lookup(&root, ram).is_ok(), "rien ne change");
    k.install_boot_image(0x40_0000, 1).unwrap();
    let six = u64::from(basalte_abi::INIT_BOOT_IMAGE);
    assert_eq!(k.install_framebuffer(six), Err(Error::InvalidArgument));
    let n = k.sys_notification_create(&root).unwrap();
    assert_eq!(k.install_framebuffer(n), Err(Error::InvalidArgument));
    assert_eq!(k.install_framebuffer(0x7FFF), Err(Error::InvalidHandle));
    // Un objet d'un autre type dont l'octet de genre vaudrait `Device` :
    // le type est vérifié, pas seulement le genre.
    let disguised = k.lookup(&root, n).unwrap().object;
    let meta = k.r(disguised + META);
    k.w(
        disguised + META,
        meta & !(0xFF << 40) | (Kind::Device as u64) << 40,
    );
    assert_eq!(k.install_framebuffer(n), Err(Error::InvalidArgument));
    k.w(disguised + META, meta);
    // La racine des périphériques elle-même n'est pas un tampon.
    assert_eq!(
        k.install_framebuffer(DEVICE_ROOT),
        Err(Error::InvalidArgument)
    );
    assert_eq!(k.lookup(&root, four), Err(Error::InvalidHandle));
    // Une seule fois : le second reste à l'appelant.
    let first = derived_framebuffer(&mut k, &root, 1);
    k.install_framebuffer(first).unwrap();
    let second = derived_framebuffer(&mut k, &root, 1);
    assert_eq!(k.install_framebuffer(second), Err(Error::Busy));
    assert!(k.lookup(&root, second).is_ok());
    k.put(root);
}

/// Audit 0.28.0, constat A1 : une projection à la fois inscriptible et
/// exécutable est refusée, par `memory_map` comme par `memory_protect`,
/// avant tout effet (aucun sceau posé, aucune projection) ; aucune entrée
/// de page n'est jamais inscriptible sans NX.
#[test]
fn audit_a1_write_and_execute_together_are_refused() {
    let mut k = kernel(256);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let m = k.sys_memory_create(&root, 1, 0, 0).unwrap();
    let src = k.lookup(&root, m).unwrap().object;
    assert_eq!(
        k.sys_memory_map(&root, child, m, VA, 0, 1, R | W | X),
        Err(Error::InvalidArgument)
    );
    assert_eq!(k.map_count(cp.0), 0);
    assert!(k.writable(src), "un refus ne scelle rien");
    k.sys_memory_map(&root, child, m, VA, 0, 1, R).unwrap();
    assert_eq!(
        k.sys_memory_protect(&root, child, VA, 1, R | W | X),
        Err(Error::InvalidArgument)
    );
    assert!(k.writable(src), "un refus ne scelle rien");
    touch(&mut k, &cp, VA, 1, R);
    let pte = k.translate(&cp, VA).unwrap();
    assert!(
        pte & 2 == 0 || pte >> 63 == 1,
        "entrée W sans NX : {pte:#x}"
    );
}

/// Constat de Pyrite (0.35.0, b) : un processus créé, jamais démarré, dont
/// un `process_grant` est refusé puis dont la poignée est fermée, rend son
/// quota au créateur une fois démonté ; quarante fois de suite, le compte
/// du créateur revient à son état d'avant.
#[test]
fn a_created_process_closed_unstarted_gives_its_quota_back_once_reaped() {
    let mut k = kernel(4096);
    let root = k.root();
    let before = k.account(&root);
    // Sous Miri, un tour prend environ sept secondes.
    for _ in 0..if cfg!(miri) { 3 } else { 40 } {
        let child = k.sys_process_create(&root, 256, 1, 0, 0).unwrap();
        assert_eq!(
            k.sys_process_grant(&root, child, 0xDEAD, 0),
            Err(Error::InvalidHandle)
        );
        k.sys_handle_close(&root, child).unwrap();
        settle(&mut k);
    }
    assert_eq!(k.account(&root), before);
}

/// 0.35.0 (b) : sans attendre le démontage, la part du quota que l'enfant
/// ne tient pas revient au créateur dès la fermeture de sa poignée ; un
/// chargeur qui relance aussitôt trouve son quota (le démontage, servi
/// par la liste de travail, peut attendre un battement).
#[test]
fn a_created_process_closed_unstarted_gives_its_unused_quota_back_at_once() {
    let mut k = kernel(4096);
    let root = k.root();
    let before = k.account(&root);
    let child = k.sys_process_create(&root, 256, 1, 0, 0).unwrap();
    k.sys_handle_close(&root, child).unwrap();
    let a = k.account(&root);
    // Seul ce que l'enfant a débité (sa table, sa racine) reste réservé.
    assert!(a.reserved - before.reserved <= MIN_PROCESS_QUOTA, "{a:?}");
}

/// 0.35.0 (a) : les tables d'une projection paresseuse sont prises à la
/// projection. Compte plein ensuite, chaque page de la projection se prend
/// encore à la faute (avant : `QuotaExceeded` à la faute d'une tranche de
/// 2 Mio pas encore touchée, et le processus mourait).
#[test]
fn a_lazy_mapping_takes_its_tables_up_front_and_its_faults_take_none() {
    let mut k = kernel(4096);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    // Trois tranches de 2 Mio, la première commencée à sa fin.
    let start = 0x40_0000 - 2 * PAGE;
    let pages = 2 + 512 + 512;
    let m = k.sys_memory_create(&root, pages, 0, 0).unwrap();
    let used = k.account(&cp).used;
    k.sys_memory_map(&root, child, m, start, 0, pages, R | W)
        .unwrap();
    // Projection, table des projections, niveaux 3 et 2, trois tables de
    // niveau 1.
    assert_eq!(k.account(&cp).used, used + 1 + 1 + 2 + 3);
    fill_account(&mut k, &cp);
    for page in [
        start,
        start + PAGE,
        start + 2 * PAGE,
        start + (pages - 1) * PAGE,
    ] {
        k.user_fault(&cp, page, R | W).unwrap();
    }
    check(&k, &[&root, &cp]);
}

/// 0.35.0 (a) : retirer une partie d'une projection paresseuse rend les
/// tables qu'elle seule tenait et garde celles du reste, même vides.
#[test]
fn unmapping_part_of_a_lazy_mapping_keeps_the_tables_of_the_rest() {
    let mut k = kernel(4096);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let start = 0x40_0000;
    let pages = 3 * 512;
    let m = k.sys_memory_create(&root, pages, 0, 0).unwrap();
    k.sys_memory_map(&root, child, m, start, 0, pages, R | W)
        .unwrap();
    let mapped = k.account(&cp).used;
    // La première tranche et une page de la deuxième : une table de
    // niveau 1 rendue, celle de la deuxième gardée.
    assert_eq!(k.sys_memory_unmap(&root, child, start, 513).unwrap(), 513);
    assert_eq!(k.account(&cp).used, mapped - 1);
    fill_account(&mut k, &cp);
    k.user_fault(&cp, start + 513 * PAGE, R | W).unwrap();
    k.user_fault(&cp, start + (pages - 1) * PAGE, R | W)
        .unwrap();
    assert_eq!(
        k.user_fault(&cp, start + 512 * PAGE, R | W),
        Err(Error::BadAddress)
    );
    check(&k, &[&root, &cp]);
}

/// 0.35.0 (a) : tout retiré, toutes les tables prises reviennent (le
/// parcours en plusieurs appels : `a_long_sparse_range_walks_at_most_512_tables_per_call`).
#[test]
fn unmapping_a_whole_lazy_mapping_gives_every_table_back() {
    let mut k = kernel(2048);
    let root = k.root();
    let child = k.sys_process_create(&root, 1024, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let before = k.account(&cp).used;
    // Sans arbre de trames (rien n'y fautera) : la longueur seule compte.
    let start = 0x4000_0000 - 0x20_0000;
    let pages = basalte_abi::MAX_LAZY_MAP_PAGES;
    let m = hand_memory(&mut k, Kind::Anonymous, 0, pages);
    k.sys_memory_map(&root, child, m, start, 0, pages, R)
        .unwrap();
    // 512 tables de niveau 1, 2 de niveau 2, une de niveau 3, la
    // projection et la table des projections.
    assert_eq!(k.account(&cp).used, before + 512 + 2 + 1 + 1 + 1);
    let mut done = 0;
    while done < pages {
        done += k
            .sys_memory_unmap(&root, child, start + done * PAGE, pages - done)
            .unwrap();
    }
    assert_eq!(
        k.account(&cp).used,
        before,
        "tables, projection et table des projections rendues"
    );
}

/// 0.35.0 (a) : un compte à qui il manque une seule table refuse la
/// projection avant d'en prendre aucune (constat m2 de la relecture : elle
/// en prenait jusqu'à 516, rendues une à une, verrou tenu). Le nombre
/// compté est le nombre pris, quelles que soient les tables déjà là.
#[test]
fn a_lazy_mapping_short_of_one_table_takes_none() {
    // (première page, pages, tables d'une projection voisine déjà là)
    const SLICE: u64 = 512 * PAGE;
    // Sur une frontière de 512 Gio : deux tables de chaque niveau.
    let edge = 1 << 39;
    for (start, pages, neighbour) in [
        (0x40_0000, 8 * 512, None),
        (0x4000_0000 - 2 * SLICE, 6 * 512, None),
        (edge - SLICE - PAGE, 3 * 512, None),
        (0x40_0000 + PAGE, 5 * 512, Some(0x40_0000 + 2 * SLICE)),
        (edge - SLICE, 2 * 512, Some(edge - 4 * SLICE)),
    ] {
        let mut k = kernel(4096);
        let root = k.root();
        let child = k.sys_process_create(&root, 128, 1, 0, 0).unwrap();
        let cp = k.process_of(&root, child).unwrap();
        let m = hand_memory(&mut k, Kind::Anonymous, 0, pages);
        // Déjà là : la page du slab et la table des projections, par une
        // projection lointaine ; et, s'il y en a une, les tables voisines.
        let small = hand_memory(&mut k, Kind::Anonymous, 0, 1);
        for at in [Some(1 << 45), neighbour.map(|va| va + 511 * PAGE)] {
            let Some(at) = at else { continue };
            if at < start || at >= start + pages * PAGE {
                k.sys_memory_map(&root, child, small, at, 0, 1, R).unwrap();
            }
        }
        // Ce que coûte la projection, compte large.
        let used = k.account(&cp).used;
        k.sys_memory_map(&root, child, m, start, 0, pages, R)
            .unwrap();
        let cost = k.account(&cp).used - used;
        assert_eq!(
            k.sys_memory_unmap(&root, child, start, pages).unwrap(),
            pages
        );
        assert_eq!(k.account(&cp).used, used);
        // Une page de moins : refusée, sans une trame prise ni rendue.
        let leave = |k: &mut Kernel<TestMachine>, left: u64| {
            let mut a = k.account(&cp);
            let taken = a.free() - left;
            a.charge(taken).unwrap();
            k.set_account(cp.0, a);
            taken
        };
        let taken = leave(&mut k, cost - 1);
        let free = k.machine.free_frames();
        k.machine.events.clear();
        assert_eq!(
            k.sys_memory_map(&root, child, m, start, 0, pages, R),
            Err(Error::QuotaExceeded)
        );
        assert_eq!(k.machine.events, [], "tables prises puis rendues");
        assert_eq!(k.machine.free_frames(), free);
        // Le compte exact : acceptée.
        k.refund(cp.0, 1);
        k.sys_memory_map(&root, child, m, start, 0, pages, R)
            .unwrap();
        assert_eq!(k.account(&cp).free(), 0);
        k.refund(cp.0, taken - 1);
        check(&k, &[&root, &cp]);
    }
}

/// 0.35.0 (a) : au-delà de `MAX_LAZY_MAP_PAGES` pages, une projection
/// paresseuse est refusée avant toute prise.
#[test]
fn a_lazy_mapping_longer_than_its_bound_is_refused() {
    let mut k = kernel(1024);
    let root = k.root();
    let child = k.sys_process_create(&root, 64, 1, 0, 0).unwrap();
    let cp = k.process_of(&root, child).unwrap();
    let pages = basalte_abi::MAX_LAZY_MAP_PAGES + 1;
    let m = hand_memory(&mut k, Kind::Anonymous, 0, pages);
    let used = k.account(&cp).used;
    assert_eq!(
        k.sys_memory_map(&root, child, m, 0x40_0000, 0, pages, R),
        Err(Error::InvalidArgument)
    );
    assert_eq!(k.account(&cp).used, used);
}
