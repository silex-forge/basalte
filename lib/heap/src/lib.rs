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

/// La mémoire du tas, fournie par le noyau (ou par un double de test).
pub trait HeapMemory {
    /// Projette une page neuve, inscriptible, à l'adresse `addr` (alignée
    /// sur une page) ; faux si aucune trame n'est disponible (rien n'est
    /// alors projeté).
    fn map_page(&mut self, addr: u64) -> bool;
    /// Retire la page `addr`, projetée par `map_page`, et rend sa trame.
    fn unmap_page(&mut self, addr: u64);
    /// Lit le lien de 8 octets à `addr` (bloc libre d'une page projetée).
    fn read_link(&mut self, addr: u64) -> u64;
    /// Écrit le lien de 8 octets `value` à `addr` (bloc libre d'une page
    /// projetée).
    fn write_link(&mut self, addr: u64, value: u64);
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
            Size::Class(class) => {
                if self.heads[class] == END {
                    self.refill(mem, class)?;
                }
                let block = self.heads[class];
                self.heads[class] = mem.read_link(block);
                Some(block)
            }
            Size::Pages(count) => self.take_pages(mem, count),
        }
    }

    /// Rend le bloc `addr`, alloué par `allocate` avec les mêmes `size` et
    /// `align`. Un bloc de classe rejoint la liste de sa classe ; des pages
    /// entières sont retirées et leurs trames rendues.
    pub fn deallocate(&mut self, mem: &mut impl HeapMemory, addr: u64, size: usize, align: usize) {
        match size_class(size, align) {
            Some(Size::Class(class)) => {
                mem.write_link(addr, self.heads[class]);
                self.heads[class] = addr;
            }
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

/// La mémoire d'un tas obtenue par tranches : celle d'un processus, qui ne
/// reçoit pas ses pages une à une mais par objets `Memory` entiers, payés
/// à leur création.
pub trait ChunkMemory {
    /// Obtient `pages` pages neuves et les projette, inscriptibles, à
    /// `addr` ; faux si c'est refusé (compte épuisé), rien n'étant alors
    /// projeté.
    fn map_chunk(&mut self, addr: u64, pages: usize) -> bool;
    /// Lit le lien de 8 octets à `addr` (bloc libre d'une tranche projetée).
    fn read_link(&mut self, addr: u64) -> u64;
    /// Écrit le lien de 8 octets `value` à `addr` (bloc libre d'une tranche
    /// projetée).
    fn write_link(&mut self, addr: u64, value: u64);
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
