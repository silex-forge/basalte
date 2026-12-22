//! Journal du noyau préservé d'un démarrage à l'autre (« dmesg », à la
//! manière de `ramoops`) : format de la région `MemoryKind::PreservedLog`.
//!
//! Le chargeur réserve [`PRESERVED_LOG_PAGES`] pages de mémoire vive à une
//! adresse stable d'un démarrage à l'autre et les transmet dans la carte
//! des régions. Le noyau y tient une copie de son journal : un en-tête de
//! [`HEADER_BYTES`] octets, puis une zone de texte circulaire. Il n'en lit
//! jamais rien : tout ce qu'il y écrit vient de son propre tampon. Au
//! démarrage suivant le chargeur relit la région avec [`parse`], qui la
//! traite comme hostile (bornes et sommes vérifiées avant toute tranche),
//! et écrit le texte dans [`DMESG_PATH`].
//!
//! « Au mieux » : la mémoire vive ne survit ni à une coupure
//! d'alimentation ni à tous les redémarrages (le micrologiciel peut la
//! réécrire) ; les sommes de contrôle disent si le journal retrouvé est
//! intègre, rien ne garantit qu'il soit retrouvé.
//!
//! En-tête (petit-boutiste) :
//!
//! | octets | champ |
//! |---|---|
//! | 0 à 7 | signature [`MAGIC`] (« SILEXLOG ») |
//! | 8 à 11 | [`VERSION`] |
//! | 12 à 15 | CRC-32 des octets 16 à 63 de l'en-tête |
//! | 16 à 19 | capacité de la zone de texte (longueur de la région moins 64) |
//! | 20 à 23 | début : indice du plus ancien octet dans la zone |
//! | 24 à 27 | longueur : octets valides, à partir du début, modulo la capacité |
//! | 28 à 31 | CRC-32 de ces octets, dans l'ordre du journal |
//! | 32 à 39 | octets écrits depuis le démarrage (moins la longueur : octets perdus) |
//! | 40 à 43 | drapeaux ([`FLAG_PANIC`], [`FLAG_REST`]) |
//! | 44 à 63 | zéro |
//!
//! Le noyau écrit le texte d'abord, l'en-tête ensuite : une réinitialisation
//! entre les deux laisse un en-tête qui ne couvre pas le dernier ajout,
//! encore juste tant que la zone n'a pas bouclé.

/// Pages de la région du journal préservé : 64 Kio.
pub const PRESERVED_LOG_PAGES: u64 = 16;
/// Octets de la région du journal préservé.
pub const PRESERVED_LOG_BYTES: usize = (PRESERVED_LOG_PAGES * basalte_arch::PAGE_SIZE) as usize;
/// Fichier où le chargeur écrit le journal retrouvé, sur le volume de
/// démarrage.
pub const DMESG_PATH: &str = "\\silex\\dmesg.log";

/// Signature de l'en-tête.
pub const MAGIC: [u8; 8] = *b"SILEXLOG";
/// Version du format.
pub const VERSION: u32 = 1;
/// Octets de l'en-tête ; la zone de texte suit.
pub const HEADER_BYTES: usize = 64;
/// Capacité de la zone de texte d'une région de [`PRESERVED_LOG_BYTES`].
pub const TEXT_BYTES: usize = PRESERVED_LOG_BYTES - HEADER_BYTES;
/// Drapeau : une panique du noyau est inscrite dans le journal.
pub const FLAG_PANIC: u32 = 1 << 0;
/// Drapeau : le noyau a atteint le repos (tous les fils en attente sans
/// échéance) : le démarrage est allé au bout.
pub const FLAG_REST: u32 = 1 << 1;
/// Drapeaux définis ; les autres bits sont à zéro.
pub const FLAGS: u32 = FLAG_PANIC | FLAG_REST;

/// Table du CRC-32 (IEEE 802.3, polynôme réfléchi `0xEDB88320`).
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// État de départ d'un CRC-32 ([`crc32_update`], [`crc32_finish`]).
pub const CRC_START: u32 = 0xFFFF_FFFF;

/// Poursuit le CRC-32 d'état `state` avec `bytes`.
pub fn crc32_update(mut state: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        state = CRC_TABLE[((state ^ u32::from(b)) & 0xFF) as usize] ^ (state >> 8);
    }
    state
}

/// CRC-32 achevé d'un état.
pub const fn crc32_finish(state: u32) -> u32 {
    !state
}

/// CRC-32 de `bytes`.
pub fn crc32(bytes: &[u8]) -> u32 {
    crc32_finish(crc32_update(CRC_START, bytes))
}

/// Champs de l'en-tête, hors signature, version et somme de l'en-tête.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Header {
    /// Capacité de la zone de texte.
    pub capacity: u32,
    /// Indice du plus ancien octet.
    pub start: u32,
    /// Octets valides.
    pub len: u32,
    /// CRC-32 des octets valides, dans l'ordre du journal.
    pub text_crc: u32,
    /// Octets écrits depuis le démarrage.
    pub written: u64,
    /// [`FLAG_PANIC`], [`FLAG_REST`].
    pub flags: u32,
}

impl Header {
    /// L'en-tête, prêt à être écrit au début de la région.
    pub fn encode(&self) -> [u8; HEADER_BYTES] {
        let mut h = [0u8; HEADER_BYTES];
        h[..8].copy_from_slice(&MAGIC);
        h[8..12].copy_from_slice(&VERSION.to_le_bytes());
        h[16..20].copy_from_slice(&self.capacity.to_le_bytes());
        h[20..24].copy_from_slice(&self.start.to_le_bytes());
        h[24..28].copy_from_slice(&self.len.to_le_bytes());
        h[28..32].copy_from_slice(&self.text_crc.to_le_bytes());
        h[32..40].copy_from_slice(&self.written.to_le_bytes());
        h[40..44].copy_from_slice(&self.flags.to_le_bytes());
        let crc = crc32(&h[16..]);
        h[12..16].copy_from_slice(&crc.to_le_bytes());
        h
    }
}

/// Refus d'une région par [`parse`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogError {
    /// Région plus courte qu'un en-tête et un octet de texte.
    TooShort,
    /// Signature absente : aucun journal (mémoire neuve, ou réécrite).
    NoMagic,
    /// Version inconnue.
    Version,
    /// Somme de l'en-tête fausse.
    HeaderChecksum,
    /// Champs hors bornes (capacité, début, longueur, compte, drapeaux,
    /// octets réservés).
    Bounds,
    /// Somme du texte fausse.
    TextChecksum,
}

/// Journal retrouvé dans une région vérifiée : `first` puis `second`
/// (vide si la zone n'a pas bouclé) sont le texte dans l'ordre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Log<'a> {
    pub first: &'a [u8],
    pub second: &'a [u8],
    /// Octets plus anciens perdus (la zone a bouclé).
    pub lost: u64,
    /// [`FLAG_PANIC`], [`FLAG_REST`].
    pub flags: u32,
}

impl Log<'_> {
    /// Longueur du texte.
    pub fn len(&self) -> usize {
        self.first.len() + self.second.len()
    }

    /// Vrai si le journal est vide.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Vrai si une panique y est inscrite.
    pub fn panicked(&self) -> bool {
        self.flags & FLAG_PANIC != 0
    }

    /// Vrai si le noyau avait atteint le repos.
    pub fn rested(&self) -> bool {
        self.flags & FLAG_REST != 0
    }
}

fn word(region: &[u8], at: usize) -> u32 {
    let mut b = [0u8; 4];
    b.copy_from_slice(&region[at..at + 4]);
    u32::from_le_bytes(b)
}

/// Lit la région `region` (toute la région `PreservedLog`, en-tête compris)
/// comme des octets hostiles : rien n'est cru avant d'être vérifié, aucune
/// tranche n'est prise hors de `region`, jamais de panique.
pub fn parse(region: &[u8]) -> Result<Log<'_>, LogError> {
    if region.len() <= HEADER_BYTES {
        return Err(LogError::TooShort);
    }
    if region[..8] != MAGIC {
        return Err(LogError::NoMagic);
    }
    if word(region, 8) != VERSION {
        return Err(LogError::Version);
    }
    if word(region, 12) != crc32(&region[16..HEADER_BYTES]) {
        return Err(LogError::HeaderChecksum);
    }
    let text = &region[HEADER_BYTES..];
    let (capacity, start, len) = (
        word(region, 16) as usize,
        word(region, 20) as usize,
        word(region, 24) as usize,
    );
    let mut written = [0u8; 8];
    written.copy_from_slice(&region[32..40]);
    let written = u64::from_le_bytes(written);
    let flags = word(region, 40);
    if capacity != text.len()
        || len > capacity
        || start >= capacity
        // Zone pas encore pleine : elle n'a pas bouclé, le début est 0.
        || (len < capacity && start != 0)
        || written < len as u64
        || (len < capacity && written != len as u64)
        || flags & !FLAGS != 0
        || region[44..HEADER_BYTES].iter().any(|&b| b != 0)
    {
        return Err(LogError::Bounds);
    }
    let first_len = len.min(capacity - start);
    let first = &text[start..start + first_len];
    let second = &text[..len - first_len];
    if word(region, 28) != crc32_finish(crc32_update(crc32_update(CRC_START, first), second)) {
        return Err(LogError::TextChecksum);
    }
    Ok(Log {
        first,
        second,
        lost: written - len as u64,
        flags,
    })
}

/// Ce qu'une lecture par curseur a rendu ([`Journal::read_from`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Read {
    /// Octets copiés.
    pub len: usize,
    /// Curseur de la lecture suivante.
    pub next: u64,
    /// Octets recouverts avant d'être lus, sautés.
    pub lost: u64,
}

/// Journal du noyau : `N` octets de texte circulaire tenus dans la mémoire
/// de qui le possède, et, s'il en reçoit une, une région préservée qu'il
/// tient à jour comme un **miroir en écriture seule**. Tout ce qui part
/// dans le miroir — octets de texte, en-tête, sommes — vient de ce tampon :
/// le miroir n'est jamais lu, quoi qu'il contienne. Sans allocation ;
/// chaque appel est borné par `N` et par la longueur de l'ajout.
pub struct Journal<const N: usize> {
    text: [u8; N],
    start: usize,
    len: usize,
    /// État du CRC-32 du texte, inversé : nul pour un journal vide, pour
    /// qu'un journal statique neuf ne soit que des zéros (section `.bss`,
    /// aucun octet dans l'image du noyau).
    crc_inverted: u32,
    written: u64,
    flags: u32,
}

impl<const N: usize> Default for Journal<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Journal<N> {
    /// Journal vide.
    pub const fn new() -> Self {
        Self {
            text: [0; N],
            start: 0,
            len: 0,
            crc_inverted: 0,
            written: 0,
            flags: 0,
        }
    }

    /// Le texte dans l'ordre : `first` puis `second` (vide tant que le
    /// tampon n'a pas bouclé).
    pub fn text(&self) -> (&[u8], &[u8]) {
        let first = self.len.min(N - self.start);
        (
            &self.text[self.start..self.start + first],
            &self.text[..self.len - first],
        )
    }

    /// Octets écrits depuis la création.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Lecture par curseur (0.31.0, `log_read`) : copie dans `out` le
    /// texte à partir de l'octet `cursor` (compté depuis la création, comme
    /// [`Journal::written`]) ; si ces octets ont déjà été recouverts, à
    /// partir du plus ancien gardé, et dit combien sont perdus. `None` pour
    /// un curseur au-delà de ce qui a été écrit. Ne change rien au journal :
    /// chaque lecteur tient son curseur.
    pub fn read_from(&self, cursor: u64, out: &mut [u8]) -> Option<Read> {
        if cursor > self.written {
            return None;
        }
        let oldest = self.written - self.len as u64;
        let from = cursor.max(oldest);
        let skip = (from - oldest) as usize;
        let (first, second) = self.text();
        let mut len = 0;
        for &b in first.iter().chain(second).skip(skip).take(out.len()) {
            out[len] = b;
            len += 1;
        }
        Some(Read {
            len,
            next: from + len as u64,
            lost: from - cursor,
        })
    }

    /// En-tête courant.
    pub fn header(&self) -> Header {
        Header {
            capacity: N as u32,
            start: self.start as u32,
            len: self.len as u32,
            text_crc: self.crc_inverted,
            written: self.written,
            flags: self.flags,
        }
    }

    /// Vrai si `mirror` a la taille d'un miroir de ce journal.
    fn fits(mirror: &[u8]) -> bool {
        N > 0 && N <= u32::MAX as usize && mirror.len() == HEADER_BYTES + N
    }

    /// Pose `flags` ([`FLAG_PANIC`], [`FLAG_REST`]) et récrit l'en-tête du
    /// miroir.
    pub fn set(&mut self, flags: u32, mirror: Option<&mut [u8]>) {
        self.set_to(flags, [mirror]);
    }

    /// Comme [`Journal::set`], vers plusieurs miroirs.
    pub fn set_to<const M: usize>(&mut self, flags: u32, mirrors: [Option<&mut [u8]>; M]) {
        self.flags |= flags & FLAGS;
        let header = self.header().encode();
        for mirror in mirrors.into_iter().flatten() {
            if Self::fits(mirror) {
                mirror[..HEADER_BYTES].copy_from_slice(&header);
            }
        }
    }

    /// Copie tout le journal dans `mirror` (texte puis en-tête) : à faire
    /// une fois, quand la région préservée est connue, pour ce qui a été
    /// écrit avant. Un miroir d'une autre taille est laissé intact.
    pub fn mirror_all(&self, mirror: &mut [u8]) {
        if !Self::fits(mirror) {
            return;
        }
        mirror[HEADER_BYTES..].copy_from_slice(&self.text);
        mirror[..HEADER_BYTES].copy_from_slice(&self.header().encode());
    }

    /// Ajoute `bytes` : au tampon, puis au miroir (le texte d'abord,
    /// l'en-tête ensuite). `bytes` plus long que le tampon : seule sa fin
    /// est gardée. Un miroir d'une autre taille est laissé intact.
    pub fn append(&mut self, bytes: &[u8], mirror: Option<&mut [u8]>) {
        self.append_to(bytes, [mirror]);
    }

    /// Comme [`Journal::append`], vers plusieurs miroirs (la région
    /// préservée et la copie lisible par `init`) : chacun reçoit le texte
    /// puis l'en-tête ; un miroir absent ou d'une autre taille est passé.
    pub fn append_to<const M: usize>(&mut self, bytes: &[u8], mirrors: [Option<&mut [u8]>; M]) {
        if N == 0 {
            return;
        }
        self.written = self.written.saturating_add(bytes.len() as u64);
        let bytes = &bytes[bytes.len().saturating_sub(N)..];
        let mut mirrors = mirrors.map(|m| m.filter(|m| Self::fits(m)));
        let linear = self.start == 0 && self.len + bytes.len() <= N;
        let mut at = (self.start + self.len) % N;
        for &b in bytes {
            self.text[at] = b;
            for m in mirrors.iter_mut().flatten() {
                m[HEADER_BYTES + at] = b;
            }
            at = (at + 1) % N;
        }
        if linear {
            self.len += bytes.len();
            self.crc_inverted = !crc32_update(!self.crc_inverted, bytes);
        } else {
            // Le tampon boucle : les plus anciens octets sont recouverts,
            // la somme est refaite sur le tampon (jamais sur le miroir).
            let total = self.len + bytes.len();
            self.start = (self.start + total.saturating_sub(N)) % N;
            self.len = total.min(N);
            let (first, second) = self.text();
            self.crc_inverted = !crc32_update(crc32_update(CRC_START, first), second);
        }
        let header = self.header().encode();
        for m in mirrors.into_iter().flatten() {
            m[..HEADER_BYTES].copy_from_slice(&header);
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec;
    use std::vec::Vec;

    use super::*;

    fn text_of(log: &Log<'_>) -> Vec<u8> {
        [log.first, log.second].concat()
    }

    #[test]
    fn the_region_is_sixteen_pages_and_the_file_is_on_the_boot_volume() {
        assert_eq!(PRESERVED_LOG_BYTES, 65_536);
        assert_eq!(TEXT_BYTES, 65_472);
        assert_eq!(DMESG_PATH, "\\silex\\dmesg.log");
        assert_eq!(&MAGIC, b"SILEXLOG");
    }

    /// Vecteur officiel du CRC-32 (« 123456789 » : `0xCBF43926`), et la
    /// somme poursuivie par morceaux égale à la somme d'un seul tenant.
    #[test]
    fn crc32_matches_the_reference_vector_and_continues_across_pieces() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        let whole = crc32(b"silex: basalte");
        let pieces = crc32_finish(crc32_update(
            crc32_update(CRC_START, b"silex: "),
            b"basalte",
        ));
        assert_eq!(whole, pieces);
    }

    #[test]
    fn an_empty_journal_and_appended_lines_are_read_back() {
        let mut region = vec![0xAAu8; HEADER_BYTES + 192];
        let mut w = Journal::<192>::new();
        assert_eq!(parse(&region), Err(LogError::NoMagic));
        w.append(b"", Some(&mut region));
        let log = parse(&region).unwrap();
        assert!(log.is_empty() && log.lost == 0 && !log.panicked() && !log.rested());
        w.append(b"silex 0.6.15\n", Some(&mut region));
        w.append(b"heap: ok\n", Some(&mut region));
        let log = parse(&region).unwrap();
        assert_eq!(text_of(&log), b"silex 0.6.15\nheap: ok\n");
        assert_eq!((log.second.len(), log.lost), (0, 0));
        assert_eq!(w.text(), (&b"silex 0.6.15\nheap: ok\n"[..], &b""[..]));
        w.set(FLAG_PANIC, Some(&mut region));
        assert!(parse(&region).unwrap().panicked());
        w.set(FLAG_REST | 0x80, Some(&mut region));
        let log = parse(&region).unwrap();
        assert!(log.rested() && log.flags == FLAGS);
    }

    /// La zone boucle : les derniers octets restent, dans l'ordre, le
    /// compte des perdus est exact, à chaque ajout.
    #[test]
    fn a_wrapped_journal_keeps_the_newest_bytes_in_order() {
        let mut region = vec![0u8; HEADER_BYTES + 50];
        let mut w = Journal::<50>::new();
        let mut all = Vec::new();
        for i in 0..40u32 {
            let line = std::format!("line {i} of the kernel log\n");
            let piece = &line.as_bytes()[..(7 + i as usize % 19).min(line.len())];
            w.append(piece, Some(&mut region));
            all.extend_from_slice(piece);
            let log = parse(&region).unwrap();
            let kept = all.len().min(50);
            assert_eq!(text_of(&log), &all[all.len() - kept..], "ajout {i}");
            let (a, b) = w.text();
            assert_eq!([a, b].concat(), text_of(&log));
            assert_eq!(log.lost, (all.len() - kept) as u64);
        }
        // Un ajout plus long que la zone : sa fin seule.
        let long = [b'z'; 200];
        w.append(&long, Some(&mut region));
        let log = parse(&region).unwrap();
        assert_eq!(text_of(&log), &long[..50]);
        assert_eq!(log.lost, all.len() as u64 + 150);
    }

    /// Un miroir d'une autre taille que celle du journal est laissé
    /// intact ; le journal, lui, reçoit l'ajout.
    #[test]
    fn a_mirror_of_another_size_is_left_alone_and_a_short_region_is_refused() {
        for size in [0, HEADER_BYTES, HEADER_BYTES + 39, HEADER_BYTES + 41] {
            let mut region = vec![7u8; size];
            let mut w = Journal::<40>::new();
            w.append(b"x", Some(&mut region));
            w.set(FLAG_PANIC, Some(&mut region));
            w.mirror_all(&mut region);
            assert!(region.iter().all(|&b| b == 7), "{size}");
            assert_eq!(w.text().0, b"x");
        }
        assert_eq!(parse(&[7u8; HEADER_BYTES]), Err(LogError::TooShort));
        assert_eq!(parse(&[]), Err(LogError::TooShort));
    }

    /// 0.6.21 : deux miroirs (la région préservée et la copie lisible par
    /// `init`) reçoivent la même chose qu'un seul, boucle et drapeaux
    /// compris ; un miroir absent ou d'une autre taille ne gêne pas
    /// l'autre.
    #[test]
    fn two_mirrors_receive_what_one_does() {
        let mut one = vec![0u8; HEADER_BYTES + 40];
        let mut first = vec![0u8; HEADER_BYTES + 40];
        let mut second = vec![0u8; HEADER_BYTES + 40];
        let mut wrong = vec![7u8; HEADER_BYTES + 39];
        let (mut a, mut b, mut c) = (
            Journal::<40>::new(),
            Journal::<40>::new(),
            Journal::<40>::new(),
        );
        for i in 0..30u8 {
            let piece = [b'a' + i % 26; 7];
            a.append(&piece, Some(&mut one));
            b.append_to(&piece, [Some(&mut first), Some(&mut second)]);
            c.append_to(&piece, [Some(&mut wrong), None]);
            assert_eq!(first, one, "pas {i}");
            assert_eq!(second, one, "pas {i}");
            assert_eq!(c.header(), a.header());
        }
        a.set(FLAG_PANIC, Some(&mut one));
        b.set_to(FLAG_PANIC, [Some(&mut first), Some(&mut second)]);
        assert_eq!(first, one);
        assert_eq!(second, one);
        assert!(parse(&second).unwrap().panicked());
        assert!(
            wrong.iter().all(|b| *b == 7),
            "miroir d'une autre taille écrit"
        );
        // Le second seul, le premier absent.
        let mut alone = vec![0u8; HEADER_BYTES + 40];
        let mut d = Journal::<40>::new();
        d.append_to(b"second only", [None, Some(&mut alone)]);
        assert_eq!(text_of(&parse(&alone).unwrap()), b"second only");
    }

    /// Le miroir n'est jamais lu : rempli d'octets hostiles entre deux
    /// ajouts, il n'influence ni le journal ni ce qui y est écrit ensuite ;
    /// `mirror_all` le rend entier.
    #[test]
    fn the_mirror_is_write_only() {
        let mut clean = vec![0u8; HEADER_BYTES + 40];
        let mut dirty = vec![0u8; HEADER_BYTES + 40];
        let (mut a, mut b) = (Journal::<40>::new(), Journal::<40>::new());
        for i in 0..30u8 {
            let piece = [b'a' + i % 26; 7];
            a.append(&piece, Some(&mut clean));
            dirty.fill(0xFF ^ i);
            b.append(&piece, Some(&mut dirty));
            assert_eq!(a.text(), b.text());
            assert_eq!(a.header(), b.header());
        }
        // Ce qui a été écrit avant de connaître la région y arrive d'un
        // coup.
        b.mirror_all(&mut dirty);
        assert_eq!(dirty, clean);
        let mut late = vec![0x55u8; HEADER_BYTES + 40];
        a.mirror_all(&mut late);
        assert_eq!(late, clean);
        // Sans miroir, le journal vit quand même.
        let mut c = Journal::<40>::new();
        c.append(b"alone", None);
        assert_eq!(c.text().0, b"alone");
        assert_eq!(c.written(), 5);
    }

    fn sample() -> Vec<u8> {
        let mut region = vec![0u8; HEADER_BYTES + 40];
        let mut w = Journal::<40>::new();
        for _ in 0..5 {
            w.append(b"0123456789abc\n", Some(&mut region));
        }
        assert!(parse(&region).is_ok());
        region
    }

    /// Chaque bit de la région compte : un seul bit changé, où que ce
    /// soit, et la région est refusée (jamais de panique, jamais de
    /// journal faux accepté).
    #[test]
    fn any_flipped_bit_is_refused() {
        let good = sample();
        for at in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[at] ^= 1 << bit;
                assert!(parse(&bad).is_err(), "octet {at}, bit {bit}");
            }
        }
    }

    /// En-têtes forgés, somme d'en-tête refaite pour passer ce contrôle :
    /// chaque champ hors bornes est refusé par `Bounds`.
    #[test]
    fn forged_headers_with_a_valid_checksum_are_refused_by_their_bounds() {
        let good = sample();
        let forge = |edit: &dyn Fn(&mut [u8])| {
            let mut r = good.clone();
            edit(&mut r);
            let crc = crc32(&r[16..HEADER_BYTES]);
            r[12..16].copy_from_slice(&crc.to_le_bytes());
            parse(&r).map(|_| ())
        };
        let put = |r: &mut [u8], at: usize, v: u32| r[at..at + 4].copy_from_slice(&v.to_le_bytes());
        // Capacité autre que celle de la région.
        assert_eq!(forge(&|r| put(r, 16, 41)), Err(LogError::Bounds));
        assert_eq!(forge(&|r| put(r, 16, u32::MAX)), Err(LogError::Bounds));
        // Capacité forgée plus grande, le reste cohérent avec elle : sans
        // ce contrôle, une tranche sortirait de la région.
        assert_eq!(
            forge(&|r| {
                put(r, 16, 80);
                put(r, 24, 80);
                r[32..40].copy_from_slice(&80u64.to_le_bytes());
            }),
            Err(LogError::Bounds)
        );
        // Début hors de la zone, longueur au-delà de la capacité.
        assert_eq!(forge(&|r| put(r, 20, 40)), Err(LogError::Bounds));
        assert_eq!(forge(&|r| put(r, 20, u32::MAX)), Err(LogError::Bounds));
        assert_eq!(forge(&|r| put(r, 24, 41)), Err(LogError::Bounds));
        assert_eq!(forge(&|r| put(r, 24, u32::MAX)), Err(LogError::Bounds));
        // Zone non pleine avec un début non nul.
        assert_eq!(
            forge(&|r| {
                put(r, 24, 10);
                put(r, 20, 3);
                r[32..40].copy_from_slice(&10u64.to_le_bytes());
            }),
            Err(LogError::Bounds)
        );
        // Moins d'octets écrits que d'octets valides.
        assert_eq!(
            forge(&|r| r[32..40].copy_from_slice(&3u64.to_le_bytes())),
            Err(LogError::Bounds)
        );
        // Drapeau inconnu, octet réservé non nul.
        assert_eq!(forge(&|r| put(r, 40, 4)), Err(LogError::Bounds));
        assert_eq!(forge(&|r| r[63] = 1), Err(LogError::Bounds));
        // Version et signature.
        assert_eq!(forge(&|r| put(r, 8, 2)), Err(LogError::Version));
        assert_eq!(forge(&|r| r[0] = b's'), Err(LogError::NoMagic));
        // Bornes justes, texte changé : la somme du texte refuse.
        assert_eq!(
            forge(&|r| r[HEADER_BYTES] ^= 1),
            Err(LogError::TextChecksum)
        );
        // Et l'en-tête non refait : sa somme refuse.
        let mut r = good.clone();
        r[24] ^= 1;
        assert_eq!(parse(&r).map(|_| ()), Err(LogError::HeaderChecksum));
    }

    /// Octets quelconques : jamais de panique.
    #[test]
    fn arbitrary_bytes_never_panic() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let rounds = if cfg!(miri) { 40 } else { 4000 };
        for _ in 0..rounds {
            let len = (next() % 200) as usize;
            let mut r: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            if len > 12 && next() % 2 == 0 {
                r[..8].copy_from_slice(&MAGIC);
                r[8..12].copy_from_slice(&VERSION.to_le_bytes());
            }
            if len > HEADER_BYTES && next() % 2 == 0 {
                let crc = crc32(&r[16..HEADER_BYTES]);
                r[12..16].copy_from_slice(&crc.to_le_bytes());
            }
            let _ = parse(&r);
        }
    }

    /// Une région entière du format réel.
    #[test]
    fn a_full_sized_region_round_trips() {
        let mut region = vec![0u8; PRESERVED_LOG_BYTES];
        let mut w = std::boxed::Box::new(Journal::<TEXT_BYTES>::new());
        let lines = if cfg!(miri) { 20 } else { 3000 };
        let mut all = Vec::new();
        for i in 0..lines {
            let line = std::format!("line {i}: the kernel said something useful\n");
            w.append(line.as_bytes(), Some(&mut region));
            all.extend_from_slice(line.as_bytes());
        }
        let log = parse(&region).unwrap();
        let kept = all.len().min(TEXT_BYTES);
        assert_eq!(text_of(&log), &all[all.len() - kept..]);
    }

    /// Lecture par curseur (0.31.0, `log_read`) : le curseur compte les
    /// octets écrits depuis la création ; une lecture rend au plus la
    /// taille de `out`, le curseur suivant, et les octets perdus quand le
    /// curseur est plus vieux que le plus ancien octet gardé.
    #[test]
    fn a_reader_follows_the_journal_by_cursor() {
        let mut j = Journal::<8>::new();
        let mut out = [0u8; 4];
        assert_eq!(
            j.read_from(0, &mut out),
            Some(Read {
                len: 0,
                next: 0,
                lost: 0
            })
        );
        j.append(b"abcdef", None);
        assert_eq!(
            j.read_from(0, &mut out),
            Some(Read {
                len: 4,
                next: 4,
                lost: 0
            })
        );
        assert_eq!(&out, b"abcd");
        assert_eq!(
            j.read_from(4, &mut out),
            Some(Read {
                len: 2,
                next: 6,
                lost: 0
            })
        );
        assert_eq!(&out[..2], b"ef");
        assert_eq!(
            j.read_from(6, &mut out),
            Some(Read {
                len: 0,
                next: 6,
                lost: 0
            })
        );
        // Le tampon boucle : « abcdefghijkl », seuls les 8 derniers restent.
        j.append(b"ghijkl", None);
        assert_eq!(
            j.read_from(0, &mut out),
            Some(Read {
                len: 4,
                next: 8,
                lost: 4
            })
        );
        assert_eq!(&out, b"efgh");
        assert_eq!(
            j.read_from(8, &mut out),
            Some(Read {
                len: 4,
                next: 12,
                lost: 0
            })
        );
        assert_eq!(&out, b"ijkl");
        // Deux lecteurs, deux curseurs : l'un n'avance pas l'autre.
        assert_eq!(
            j.read_from(10, &mut out),
            Some(Read {
                len: 2,
                next: 12,
                lost: 0
            })
        );
        assert_eq!(&out[..2], b"kl");
        // Un curseur au-delà de ce qui est écrit est faux.
        assert_eq!(j.read_from(13, &mut out), None);
    }
}
