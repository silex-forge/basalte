//! Tas par classes de taille sur une région virtuelle bornée.
//!
//! La région commence à `base` et compte au plus `pages` pages de 4 Kio ;
//! une page n'est projetée qu'à la demande. Une demande d'au plus 2 Kio
//! (taille et alignement compris) va dans une classe — puissance de deux
//! de 16 octets à 2 Kio — dont les blocs libres sont chaînés par un lien
//! écrit dans le bloc lui-même ; une classe vide prend une page neuve et la
//! découpe. Au-delà, la demande reçoit des pages entières, contiguës,
//! trouvées au premier trou assez grand d'une table d'un bit par page,
//! et rendues (retirées) à la libération. Les pages des classes ne sont
//! jamais rendues.
//!
//! La crate ne touche aucune mémoire : projeter, retirer, lire et écrire un
//! lien passent par le trait `HeapMemory`, que le noyau implémente avec ses
//! tables et que les tests remplacent par un double.
#![no_std]
#![forbid(unsafe_code)]

/// Taille d'une page.
pub const PAGE: usize = basalte_arch::PAGE_SIZE as usize;
/// Plus petit bloc d'une classe : de quoi tenir un lien de 8 octets, et
/// l'alignement de tout type de base.
pub const MIN_BLOCK: usize = 16;
/// Plus grand bloc d'une classe ; au-delà, des pages entières.
pub const MAX_BLOCK: usize = 2048;
/// Nombre de classes : 16, 32, 64, 128, 256, 512, 1024, 2048 octets.
pub const CLASSES: usize = 8;
/// Nombre maximal de pages d'un tas (16 Mio) : taille de sa table de pages
/// occupées.
pub const MAX_PAGES: usize = 4096;

const _: () = assert!(MIN_BLOCK << (CLASSES - 1) == MAX_BLOCK);
const _: () = assert!(MAX_BLOCK < PAGE);

/// Fin d'une liste de blocs libres (jamais une adresse du tas, qui est dans
/// la moitié haute).
const END: u64 = 0;
/// Bits par mot de la table des pages occupées.
const WORD_BITS: usize = u64::BITS as usize;

/// Lire et écrire le lien d'un bloc libre : tout ce que demande le chemin
/// rapide d'un [`Cache`].
pub trait Links {
    /// Lit le lien de 8 octets à `addr` (bloc libre d'une page projetée).
    fn read_link(&mut self, addr: u64) -> u64;
    /// Écrit le lien de 8 octets `value` à `addr` (bloc libre d'une page
    /// projetée).
    fn write_link(&mut self, addr: u64, value: u64);
}

/// La mémoire du tas, fournie par le noyau (ou par un double de test).
pub trait HeapMemory: Links {
    /// Projette une page neuve, inscriptible, à l'adresse `addr` (alignée
    /// sur une page) ; faux si aucune trame n'est disponible (rien n'est
    /// alors projeté).
    fn map_page(&mut self, addr: u64) -> bool;
    /// Retire la page `addr`, projetée par `map_page`, et rend sa trame.
    fn unmap_page(&mut self, addr: u64);
}

/// Où va une demande.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// Bloc de la classe d'indice donné (`MIN_BLOCK << indice` octets).
    Class(usize),
    /// Ce nombre de pages entières, alignées sur une page.
    Pages(usize),
}

/// Classe d'une demande de `size` octets alignés sur `align` : la plus
/// petite classe d'au moins `max(size, align)` octets, ou des pages
/// entières au-delà de `MAX_BLOCK`. `None` si `align` n'est pas une
/// puissance de deux, dépasse une page, ou si la taille déborde.
pub fn size_class(size: usize, align: usize) -> Option<Size> {
    if !align.is_power_of_two() || align > PAGE {
        return None;
    }
    let need = size.max(align).max(MIN_BLOCK);
    if need <= MAX_BLOCK {
        let block = need.next_power_of_two();
        return Some(Size::Class(
            (block.trailing_zeros() - MIN_BLOCK.trailing_zeros()) as usize,
        ));
    }
    Some(Size::Pages(size.checked_add(PAGE - 1)? / PAGE))
}

/// Taille des blocs de la classe `class`.
const fn block_size(class: usize) -> usize {
    MIN_BLOCK << class
}

/// Le tas du noyau : au plus [`MAX_PAGES`] pages.
pub type Heap = SizedHeap<{ MAX_PAGES / WORD_BITS }>;

/// État d'un tas : pages occupées de la région, listes libres des classes.
/// `WORDS` dimensionne la table des pages occupées : `64 × WORDS` pages au
/// plus (256 Kio de région par mot), choisies par qui déclare le tas — le
/// noyau ([`Heap`], 16 Mio), ou un processus qui déclare la borne du sien.
pub struct SizedHeap<const WORDS: usize> {
    base: u64,
    pages: usize,
    /// Un bit par page de la région : projetée (pour une classe ou un bloc
    /// de pages) ou non.
    used: [u64; WORDS],
    /// Premier bloc libre de chaque classe (`END` : aucun).
    heads: [u64; CLASSES],
    /// Pages projetées.
    mapped: usize,
    /// Petits blocs rendus jusqu'ici ([`SizedHeap::returns`]).
    returns: u64,
}

impl<const WORDS: usize> SizedHeap<WORDS> {
    /// Tas vide sur la région de `pages` pages qui commence à `base`.
    /// Panique (à la compilation pour une constante) si `pages` dépasse
    /// ce que la table décrit (`64 × WORDS`, [`MAX_PAGES`] pour [`Heap`])
    /// ou si `base` n'est pas aligné sur une page.
    pub const fn new(base: u64, pages: usize) -> Self {
        assert!(pages <= WORDS * WORD_BITS, "heap larger than its page map");
        assert!(
            base.is_multiple_of(PAGE as u64),
            "heap base not page-aligned"
        );
        Self {
            base,
            pages,
            used: [0; WORDS],
            heads: [END; CLASSES],
            mapped: 0,
            returns: 0,
        }
    }

    /// Alloue `size` octets alignés sur `align` ; renvoie l'adresse, ou
    /// `None` si la demande est impossible (`size_class`), si la région n'a
    /// plus de place, ou si `mem` n'a plus de trame — sans rien laisser de
    /// projeté ni de réservé par la tentative.
    pub fn allocate(
        &mut self,
        mem: &mut impl HeapMemory,
        size: usize,
        align: usize,
    ) -> Option<u64> {
        match size_class(size, align)? {
            Size::Class(class) => self.allocate_class(mem, class),
            Size::Pages(count) => self.take_pages(mem, count),
        }
    }

    /// Un bloc de la classe `class` (`MIN_BLOCK << class` octets, aligné
    /// sur sa taille) ; `None` si une page neuve ne peut être prise.
    pub fn allocate_class(&mut self, mem: &mut impl HeapMemory, class: usize) -> Option<u64> {
        if self.heads[class] == END {
            self.refill(mem, class)?;
        }
        self.take_listed(mem, class)
    }

    /// Un bloc de la classe `class` déjà libre, sans découper de page
    /// neuve : `None` si la liste de la classe est vide. Le vidage des
    /// caches s'en sert entre deux caches (relecture de 54f2558, m3) : une
    /// page neuve n'est cherchée qu'une fois par passage, à sa fin.
    pub fn take_listed(&mut self, mem: &mut impl Links, class: usize) -> Option<u64> {
        let block = self.heads[class];
        if block == END {
            return None;
        }
        self.heads[class] = mem.read_link(block);
        Some(block)
    }

    /// Blocs libres de la liste de la classe `class` (parcourue) : pour les
    /// essais, qui jugent un refus.
    pub fn listed(&self, mem: &mut impl Links, class: usize) -> usize {
        let (mut n, mut block) = (0, self.heads[class]);
        while block != END {
            n += 1;
            block = mem.read_link(block);
        }
        n
    }

    /// Pages libres, jamais découpées ni données (pour les essais).
    pub fn free_pages(&self) -> usize {
        (0..self.pages).filter(|&p| !self.is_used(p)).count()
    }

    /// Rend le bloc `addr` de la classe `class`, venu d'`allocate_class`
    /// ou d'`allocate`.
    pub fn deallocate_class(&mut self, mem: &mut impl Links, class: usize, addr: u64) {
        mem.write_link(addr, self.heads[class]);
        self.heads[class] = addr;
        self.returns = self.returns.wrapping_add(1);
    }

    /// Petits blocs rendus jusqu'ici, toutes classes (modulo 2⁶⁴) : le
    /// vidage des caches compare deux relevés pour savoir si un bloc est
    /// passé par le tas central pendant son passage (relecture de 0.34.0,
    /// m-a).
    pub fn returns(&self) -> u64 {
        self.returns
    }

    /// Rend le bloc `addr`, alloué par `allocate` avec les mêmes `size` et
    /// `align`. Un bloc de classe rejoint la liste de sa classe ; des pages
    /// entières sont retirées et leurs trames rendues.
    pub fn deallocate(&mut self, mem: &mut impl HeapMemory, addr: u64, size: usize, align: usize) {
        match size_class(size, align) {
            Some(Size::Class(class)) => self.deallocate_class(mem, class, addr),
            Some(Size::Pages(count)) => {
                let first = ((addr - self.base) / PAGE as u64) as usize;
                for page in first..first + count {
                    mem.unmap_page(self.page_addr(page));
                    self.set_used(page, false);
                }
                self.mapped -= count;
            }
            // `allocate` n'a jamais rendu de bloc pour une telle demande.
            None => {}
        }
    }

    /// Pages de la région actuellement projetées.
    pub fn mapped_pages(&self) -> usize {
        self.mapped
    }

    /// Prend une page neuve pour la classe `class` et chaîne tous ses
    /// blocs, dans l'ordre des adresses.
    fn refill(&mut self, mem: &mut impl HeapMemory, class: usize) -> Option<()> {
        let page = self.take_pages(mem, 1)?;
        let size = block_size(class) as u64;
        let count = PAGE as u64 / size;
        for i in 0..count {
            let next = if i + 1 < count {
                page + (i + 1) * size
            } else {
                END
            };
            mem.write_link(page + i * size, next);
        }
        self.heads[class] = page;
        Some(())
    }

    /// Projette `count` pages contiguës, au premier trou assez grand ;
    /// renvoie l'adresse de la première. Si une projection échoue, les
    /// pages déjà projetées sont retirées et rien ne reste réservé.
    fn take_pages(&mut self, mem: &mut impl HeapMemory, count: usize) -> Option<u64> {
        if count == 0 || count > self.pages {
            return None;
        }
        let first = self.find_run(count)?;
        for page in first..first + count {
            if !mem.map_page(self.page_addr(page)) {
                for done in first..page {
                    mem.unmap_page(self.page_addr(done));
                }
                return None;
            }
        }
        for page in first..first + count {
            self.set_used(page, true);
        }
        self.mapped += count;
        Some(self.page_addr(first))
    }

    /// Indice de la première page d'un trou de `count` pages libres.
    fn find_run(&self, count: usize) -> Option<usize> {
        let mut run = 0;
        for page in 0..self.pages {
            if self.is_used(page) {
                run = 0;
            } else {
                run += 1;
                if run == count {
                    return Some(page + 1 - count);
                }
            }
        }
        None
    }

    fn page_addr(&self, page: usize) -> u64 {
        self.base + (page * PAGE) as u64
    }

    fn is_used(&self, page: usize) -> bool {
        self.used[page / WORD_BITS] & (1 << (page % WORD_BITS)) != 0
    }

    fn set_used(&mut self, page: usize, used: bool) {
        let bit = 1 << (page % WORD_BITS);
        if used {
            self.used[page / WORD_BITS] |= bit;
        } else {
            self.used[page / WORD_BITS] &= !bit;
        }
    }
}

/// Octets qu'un [`Cache`] garde au plus par classe (au moins
/// [`CACHE_MIN_BLOCKS`] blocs). Limite (relecture de 0.34.0, M2) : une
/// page découpée en petits blocs n'est jamais rendue au stock de pages,
/// et un cache en garde jusqu'à [`CACHE_HELD_BYTES`] (192 Kio) ; mesuré,
/// quatre fils découpaient 260 Kio de plus que sans caches. Des bornes
/// plus petites (une page, 4 ou 16 blocs) ramenaient ce surplus à 52 ou
/// 132 Kio mais rendaient le tas plus lent que celui de 0.29.0 sous KVM ;
/// le remède est de rendre les pages entières (note de conception).
pub const CACHE_BYTES: usize = 16 * 1024;
/// Blocs qu'un [`Cache`] peut toujours garder par classe : les grandes
/// classes (1 et 2 Kio) font la moitié des demandes d'une charge aux
/// tailles uniformes, un lot de 8 blocs les renverrait trop souvent au
/// tas central.
pub const CACHE_MIN_BLOCKS: u32 = 32;

/// Blocs de la classe `class` qu'un [`Cache`] garde au plus : lus dans une
/// table calculée à la compilation (une division à chaque rendu se voyait
/// sur un seul processeur).
pub const fn cache_limit(class: usize) -> u32 {
    CACHE_LIMITS[class]
}

/// Octets qu'un [`Cache`] garde au plus, toutes classes : la borne de ce
/// qu'il retient du tas central (0.34.0, relecture M2).
pub const CACHE_HELD_BYTES: usize = {
    let mut bytes = 0;
    let mut class = 0;
    while class < CLASSES {
        bytes += CACHE_LIMITS[class] as usize * block_size(class);
        class += 1;
    }
    bytes
};

const CACHE_LIMITS: [u32; CLASSES] = {
    let mut limits = [0; CLASSES];
    let mut class = 0;
    while class < CLASSES {
        let by_bytes = (CACHE_BYTES / block_size(class)) as u32;
        limits[class] = if by_bytes > CACHE_MIN_BLOCKS {
            by_bytes
        } else {
            CACHE_MIN_BLOCKS
        };
        class += 1;
    }
    limits
};

/// Blocs libres gardés devant un tas central, par classe (0.34.0) : une
/// liste chaînée dans les blocs, comme celles du tas, et un compte. Le
/// cache ne connaît pas son verrou : celui qui le tient l'emploie seul.
pub struct Cache {
    heads: [u64; CLASSES],
    counts: [u32; CLASSES],
}

impl Cache {
    /// Cache vide.
    pub const fn new() -> Self {
        Self {
            heads: [END; CLASSES],
            counts: [0; CLASSES],
        }
    }

    /// Un bloc de la classe, s'il en reste.
    pub fn pop(&mut self, links: &mut impl Links, class: usize) -> Option<u64> {
        let block = self.heads[class];
        if block == END {
            return None;
        }
        self.heads[class] = links.read_link(block);
        self.counts[class] -= 1;
        Some(block)
    }

    /// Garde le bloc `block` de la classe ; vrai si la classe dépasse alors
    /// sa borne ([`cache_limit`]) : à l'appelant de faire [`Cache::spill`].
    pub fn push(&mut self, links: &mut impl Links, class: usize, block: u64) -> bool {
        links.write_link(block, self.heads[class]);
        self.heads[class] = block;
        self.counts[class] += 1;
        self.counts[class] > cache_limit(class)
    }

    /// Prend au tas central un lot de la classe (la moitié de la borne,
    /// moins s'il n'a plus de quoi) ; faux s'il n'a rien pu donner.
    pub fn refill<const W: usize>(
        &mut self,
        mem: &mut impl HeapMemory,
        central: &mut SizedHeap<W>,
        class: usize,
    ) -> bool {
        let mut got = false;
        for _ in 0..cache_limit(class) / 2 {
            let Some(block) = central.allocate_class(mem, class) else {
                break;
            };
            self.push(mem, class, block);
            got = true;
        }
        got
    }

    /// Rend au tas central ce qui dépasse la moitié de la borne de la
    /// classe.
    pub fn spill<const W: usize>(
        &mut self,
        mem: &mut impl Links,
        central: &mut SizedHeap<W>,
        class: usize,
    ) {
        while self.counts[class] > cache_limit(class) / 2 {
            let Some(block) = self.pop(mem, class) else {
                break;
            };
            central.deallocate_class(mem, class, block);
        }
    }

    /// Rend tout au tas central.
    pub fn drain<const W: usize>(&mut self, mem: &mut impl Links, central: &mut SizedHeap<W>) {
        for class in 0..CLASSES {
            while let Some(block) = self.pop(mem, class) {
                central.deallocate_class(mem, class, block);
            }
        }
    }

    /// Blocs gardés de la classe `class`.
    pub fn count(&self, class: usize) -> u32 {
        self.counts[class]
    }

    /// Blocs gardés, toutes classes.
    pub fn blocks(&self) -> u32 {
        self.counts.iter().sum()
    }
}

impl Default for Cache {
    fn default() -> Self {
        Self::new()
    }
}

/// La mémoire d'un tas obtenue par tranches : celle d'un processus, qui ne
/// reçoit pas ses pages une à une mais par objets `Memory` entiers, payés
/// à leur création.
pub trait ChunkMemory: Links {
    /// Obtient `pages` pages neuves et les projette, inscriptibles, à
    /// `addr` ; faux si c'est refusé (compte épuisé), rien n'étant alors
    /// projeté.
    fn map_chunk(&mut self, addr: u64, pages: usize) -> bool;
}

/// [`HeapMemory`] par tranches de `chunk_pages` pages sur la région qui
/// commence à `base` : la première page demandée dans une tranche fait
/// projeter toutes les tranches jusqu'à elle, dans l'ordre des adresses
/// (les tranches projetées forment toujours le début de la région) ; une
/// page rendue reste projetée et ressert telle quelle, son contenu non
/// remis à zéro. La région d'un tas ainsi servi doit être un nombre
/// entier de tranches.
pub struct Chunked<M> {
    base: u64,
    chunk_pages: usize,
    chunks: usize,
    mem: M,
}

impl<M> Chunked<M> {
    /// Aucune tranche projetée. Panique (à la compilation pour une
    /// constante) si `chunk_pages` est nul.
    pub const fn new(base: u64, chunk_pages: usize, mem: M) -> Self {
        assert!(chunk_pages != 0, "empty heap chunk");
        Self {
            base,
            chunk_pages,
            chunks: 0,
            mem,
        }
    }

    /// Tranches projetées.
    pub const fn chunks(&self) -> usize {
        self.chunks
    }

    /// La mémoire sous-jacente.
    pub const fn memory(&self) -> &M {
        &self.mem
    }
}

impl<M: ChunkMemory> HeapMemory for Chunked<M> {
    fn map_page(&mut self, addr: u64) -> bool {
        let chunk_bytes = (self.chunk_pages * PAGE) as u64;
        let Some(offset) = addr.checked_sub(self.base) else {
            return false;
        };
        let needed = offset / chunk_bytes + 1;
        while (self.chunks as u64) < needed {
            let at = self.base + self.chunks as u64 * chunk_bytes;
            if !self.mem.map_chunk(at, self.chunk_pages) {
                return false;
            }
            self.chunks += 1;
        }
        true
    }

    fn unmap_page(&mut self, _addr: u64) {}
}

impl<M: Links> Links for Chunked<M> {
    fn read_link(&mut self, addr: u64) -> u64 {
        self.mem.read_link(addr)
    }

    fn write_link(&mut self, addr: u64, value: u64) {
        self.mem.write_link(addr, value);
    }
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;

pub mod shards;
