//! Bloc de départ d'un service (jalon 1.7, tâche 3) : ce qu'`init` dit à un
//! service au-delà de son mot de départ, sans registre de plus.
//!
//! Un fil créé par `thread_create` ne reçoit que `rdi` ([`crate::StartWord`]).
//! Le reste passe par une page qu'`init` écrit dans une `Memory` neuve, au
//! compte du service, et projette chez lui **en lecture seule** à
//! [`start_block_address`] ; `init` n'en garde aucune poignée. Le service la
//! relit avec [`StartBlock::read`], qui refuse tout bloc faux sans jamais
//! paniquer. C'est l'embryon du bloc de démarrage de l'étape 3 (capacités
//! nommées) : la version dit le format.
//!
//! Format (version [`START_VERSION`], petit-boutiste, [`START_BYTES`]
//! octets) : `BSLTSTRT`, version `u32`, longueur `u32`, puis la géométrie
//! du tampon d'écran (E4) : largeur, hauteur, pas (en pixels) et format
//! (0 : RGB, 1 : BGR), quatre `u32`, tous nuls pour un service qui ne
//! déclare pas `framebuffer` ou quand il n'y a pas de tampon. Depuis la
//! version 2 : le nombre de capacités (`u32`), 4 octets nuls, puis
//! 8 entrées de [`GRANT_BYTES`] octets, nulles au-delà du nombre
//! ([`START_BYTES_V2`] octets en tout). Version 3 (0.27.0) : la même, avec
//! [`MAX_CAPS`] (32) entrées ([`START_BYTES`] octets) ; `init` n'écrit la
//! version 3 que pour un service qui reçoit plus de 8 capacités, et les
//! services construits avant lisent donc toujours la leur. Chaque entrée : la capacité comme dans le manifeste (genre, cible, 2 octets
//! nuls, argument `u32`), sa poignée chez le service (`u32`, 0 : déclarée
//! mais absente de cette machine) et 4 octets : nuls, sauf pour
//! `boot-entry:` (0.29.0), où ils disent la longueur exacte de l'entrée en
//! octets ([`Grant::bytes`]) ; la fenêtre donnée en couvre les pages. Le service y cherche
//! ses poignées ([`StartBlock::handle`]) au lieu de supposer leur ordre.

use crate::{Cap, MAX_CAPS};

/// Signature du bloc de départ.
pub const START_MAGIC: [u8; 8] = *b"BSLTSTRT";
/// Version du format, celle d'un bloc de plus de 8 capacités (0.27.0).
pub const START_VERSION: u32 = 3;
/// Version d'un bloc de 8 capacités au plus, inchangée depuis 0.11.0.
pub const START_VERSION_V2: u32 = 2;
/// Taille d'une capacité dans le bloc.
pub const GRANT_BYTES: usize = 16;
/// Capacités d'un bloc de version 2.
const CAPS_V2: usize = 8;
/// Taille d'un bloc de version 2.
pub const START_BYTES_V2: usize = GRANTS_AT + CAPS_V2 * GRANT_BYTES;
/// Taille d'un bloc de version 3, la plus grande : ce qu'un lecteur doit
/// pouvoir lire.
pub const START_BYTES: usize = GRANTS_AT + MAX_CAPS * GRANT_BYTES;

/// Position du nombre de capacités, puis de la première.
const COUNT_AT: usize = 32;
const GRANTS_AT: usize = 40;
/// Première poignée qu'un service peut recevoir : 0 est nulle, 1 le
/// désigne lui-même.
const FIRST_HANDLE: u32 = 2;

const PAGE: u64 = 4096;
/// Pages de la pile d'un service (`basalte_uspace::INIT_STACK_PAGES`).
const STACK_PAGES: u64 = 64;
/// Plus grand format de pixel connu (0 : RGB, 1 : BGR).
const MAX_FORMAT: u32 = 1;

/// Adresse du bloc de départ d'un service dont le tampon de messages est
/// à `messages` (`basalte_uspace::InitLayout`) : au-dessus de la pile, une
/// page de garde entre les deux.
pub const fn start_block_address(messages: u64) -> u64 {
    messages + (2 + STACK_PAGES + 1) * PAGE
}

/// Géométrie d'un tampon d'écran de 32 bits par pixel (E4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
    /// Pixels par ligne en mémoire, au moins `width`.
    pub stride: u32,
    /// 0 : RGB, 1 : BGR.
    pub format: u32,
}

impl Geometry {
    /// Lue dans les registres de départ d'`init` : `size` = largeur |
    /// hauteur << 32 (`rdx`), `layout` = pas | format << 32 (`r8`).
    pub const fn from_registers(size: u64, layout: u64) -> Self {
        Self {
            width: size as u32,
            height: (size >> 32) as u32,
            stride: layout as u32,
            format: (layout >> 32) as u32,
        }
    }

    /// Les deux registres de [`Self::from_registers`].
    pub const fn registers(&self) -> (u64, u64) {
        (
            self.width as u64 | (self.height as u64) << 32,
            self.stride as u64 | (self.format as u64) << 32,
        )
    }

    /// Octets qu'elle occupe (`pas × hauteur × 4`) ; `None` si elle est
    /// incohérente (dimension nulle, pas sous la largeur, format inconnu)
    /// ou trop grande pour se calculer.
    pub fn bytes(&self) -> Option<u64> {
        if self.width == 0
            || self.height == 0
            || self.stride < self.width
            || self.format > MAX_FORMAT
        {
            return None;
        }
        (u64::from(self.stride) * u64::from(self.height)).checked_mul(4)
    }

    /// Cohérente, et tout entière dans un tampon de `buffer` octets.
    pub fn valid(&self, buffer: u64) -> bool {
        self.bytes().is_some_and(|need| need <= buffer)
    }
}

/// Pourquoi un bloc de départ est refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {
    Truncated,
    BadMagic,
    BadVersion,
    BadLength,
    BadGeometry,
    /// Liste des capacités : nombre, genre, poignée ou bourrage faux.
    BadCapabilities,
}

/// Capacité reçue par un service, et où.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grant {
    /// Ce que le manifeste déclare (genre et argument).
    pub cap: Cap,
    /// Poignée chez le service ; `None` : déclarée, mais cette machine ne
    /// l'a pas (pas de tampon d'écran, pas d'arène DMA).
    pub handle: Option<u32>,
    /// Longueur exacte en octets d'une entrée de l'image donnée par
    /// `boot-entry:` (0.29.0) ; 0 pour toute autre capacité.
    pub bytes: u32,
}

impl Grant {
    /// `cap`, donnée à la poignée `handle`.
    pub const fn at(cap: Cap, handle: u32) -> Self {
        Self {
            cap,
            handle: Some(handle),
            bytes: 0,
        }
    }

    /// L'entrée de l'image `cap` (`boot-entry:`), de `bytes` octets,
    /// donnée à la poignée `handle`.
    pub const fn entry(cap: Cap, handle: u32, bytes: u32) -> Self {
        Self {
            cap,
            handle: Some(handle),
            bytes,
        }
    }

    /// `cap`, déclarée mais absente.
    pub const fn absent(cap: Cap) -> Self {
        Self {
            cap,
            handle: None,
            bytes: 0,
        }
    }

    /// Entrée inutilisée de la table d'un bloc.
    const UNUSED: Self = Self::absent(Cap::Receive);
}

/// Bloc de départ d'un service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartBlock {
    /// Géométrie du tampon d'écran que le service reçoit, s'il en reçoit
    /// un.
    pub framebuffer: Option<Geometry>,
    /// Capacités reçues ; [`Grant::UNUSED`] au-delà de `count`.
    grants: [Grant; MAX_CAPS],
    count: usize,
}

impl StartBlock {
    /// Bloc d'un service sans capacité.
    pub const fn new(framebuffer: Option<Geometry>) -> Self {
        Self {
            framebuffer,
            grants: [Grant::UNUSED; MAX_CAPS],
            count: 0,
        }
    }

    /// Bloc d'un service qui reçoit `grants`, dans cet ordre. `None` pour
    /// une liste impossible : plus de [`MAX_CAPS`] capacités, une poignée
    /// sous 2, la même poignée deux fois, ou une longueur sur une autre
    /// capacité qu'une entrée de l'image.
    pub fn with_grants(
        framebuffer: Option<Geometry>,
        grants: impl IntoIterator<Item = Grant>,
    ) -> Option<Self> {
        let mut block = Self::new(framebuffer);
        for grant in grants {
            *block.grants.get_mut(block.count)? = grant;
            block.count += 1;
        }
        block.sound().then_some(block)
    }

    /// Aucune poignée sous 2, aucune en double, aucune longueur hors
    /// d'une entrée de l'image.
    fn sound(&self) -> bool {
        let handles = || self.grants().iter().filter_map(|g| g.handle);
        let lengths = self
            .grants()
            .iter()
            .all(|g| g.bytes == 0 || matches!(g.cap, Cap::BootEntry(_)));
        lengths
            && handles().all(|h| h >= FIRST_HANDLE)
            && handles()
                .enumerate()
                .all(|(i, h)| handles().skip(i + 1).all(|other| other != h))
    }

    /// Capacités reçues, dans l'ordre des poignées données par `init`.
    pub fn grants(&self) -> &[Grant] {
        &self.grants[..self.count]
    }

    /// Poignée de la capacité `cap`, genre et argument exacts ; `None` si
    /// le manifeste ne la déclare pas ou si la machine ne l'a pas.
    pub fn handle(&self, cap: Cap) -> Option<u32> {
        self.find(|c| *c == cap)?.handle
    }

    /// Première capacité que `wanted` reconnaît : pour un genre dont le
    /// service ne connaît pas l'argument (`endpoint:nom`, dont l'argument
    /// est l'indice du serveur).
    pub fn find(&self, wanted: impl Fn(&Cap) -> bool) -> Option<Grant> {
        self.grants().iter().copied().find(|g| wanted(&g.cap))
    }

    /// L'entrée de l'image `name` déclarée `boot-entry:<name>` : sa
    /// poignée et sa longueur exacte ; `None` si le manifeste ne la donne
    /// pas.
    pub fn entry(&self, name: &str) -> Option<Grant> {
        self.find(|c| *c == Cap::BootEntry(crate::entry_tag(name)))
    }

    /// Indice du service `name`, déclaré `peer:<name>` (0.37.0) : l'étiquette
    /// de ses appels, et de ceux des programmes à qui il a redonné sa poignée
    /// ([`Cap::Peer`]). `None` si le manifeste ne le déclare pas.
    pub fn peer(&self, name: &str) -> Option<u8> {
        let wanted = crate::entry_tag(name);
        self.grants().iter().find_map(|g| match g.cap {
            Cap::Peer(index, tag) if tag == wanted => Some(index),
            _ => None,
        })
    }

    /// Écrit le bloc au début de `out` ; rend sa taille. `None` si `out`
    /// est trop court ou la géométrie incohérente (rien n'est alors
    /// écrit).
    pub fn write(&self, out: &mut [u8]) -> Option<usize> {
        let g = match self.framebuffer {
            Some(g) => {
                g.bytes()?;
                [g.width, g.height, g.stride, g.format]
            }
            None => [0; 4],
        };
        let (version, size) = if self.count <= CAPS_V2 {
            (START_VERSION_V2, START_BYTES_V2)
        } else {
            (START_VERSION, START_BYTES)
        };
        let out = out.get_mut(..size)?;
        out.fill(0);
        out[..8].copy_from_slice(&START_MAGIC);
        out[8..12].copy_from_slice(&version.to_le_bytes());
        out[12..16].copy_from_slice(&(size as u32).to_le_bytes());
        for (i, v) in g.iter().enumerate() {
            out[16 + 4 * i..20 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        out[COUNT_AT..COUNT_AT + 4].copy_from_slice(&(self.count as u32).to_le_bytes());
        for (i, grant) in self.grants().iter().enumerate() {
            let at = GRANTS_AT + i * GRANT_BYTES;
            out[at..at + 8].copy_from_slice(&grant.cap.encode());
            out[at + 8..at + 12].copy_from_slice(&grant.handle.unwrap_or(0).to_le_bytes());
            out[at + 12..at + 16].copy_from_slice(&grant.bytes.to_le_bytes());
        }
        Some(size)
    }

    /// Lit et valide le bloc au début de `bytes` (version 2 ou 3).
    pub fn read(bytes: &[u8]) -> Result<Self, StartError> {
        let head = bytes.get(..START_BYTES_V2).ok_or(StartError::Truncated)?;
        if head[..8] != START_MAGIC {
            return Err(StartError::BadMagic);
        }
        let (size, most) = match u32::from_le_bytes([head[8], head[9], head[10], head[11]]) {
            START_VERSION_V2 => (START_BYTES_V2, CAPS_V2),
            START_VERSION => (START_BYTES, MAX_CAPS),
            _ => return Err(StartError::BadVersion),
        };
        let b = bytes.get(..size).ok_or(StartError::Truncated)?;
        let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        if word(12) != size as u32 {
            return Err(StartError::BadLength);
        }
        let g = Geometry {
            width: word(16),
            height: word(20),
            stride: word(24),
            format: word(28),
        };
        let framebuffer = if b[16..32].iter().all(|v| *v == 0) {
            None
        } else if g.bytes().is_none() {
            return Err(StartError::BadGeometry);
        } else {
            Some(g)
        };
        let mut block = Self::new(framebuffer);
        block.count = word(COUNT_AT) as usize;
        let used = GRANTS_AT + block.count.min(most) * GRANT_BYTES;
        if block.count > most || word(COUNT_AT + 4) != 0 || b[used..].iter().any(|v| *v != 0) {
            return Err(StartError::BadCapabilities);
        }
        for (i, grant) in block.grants[..block.count].iter_mut().enumerate() {
            let at = GRANTS_AT + i * GRANT_BYTES;
            let cap = Cap::decode(&b[at..at + 8]).ok_or(StartError::BadCapabilities)?;
            let bytes = word(at + 12);
            if bytes != 0 && !matches!(cap, Cap::BootEntry(_)) {
                return Err(StartError::BadCapabilities);
            }
            let handle = word(at + 8);
            *grant = Grant {
                cap,
                handle: (handle != 0).then_some(handle),
                bytes,
            };
        }
        if !block.sound() {
            return Err(StartError::BadCapabilities);
        }
        Ok(block)
    }
}
