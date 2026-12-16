//! Bloc de lancement (0.12.0, « bloc de démarrage » de Pyrite) : ce qu'un
//! lanceur dit à un programme au-delà du bloc de départ — arguments,
//! environnement, dossier courant et poignées nommées.
//!
//! Le bloc de départ (`start`, version 2, une page) ne change pas : les
//! programmes qui le lisent déjà le lisent toujours. Le lanceur pose, dans
//! la même page et au-delà de ce que `StartBlock::read` regarde, une
//! **marque** à [`LAUNCH_MARK_AT`] : `BSLTLNCH`, version `u32`, 4 octets
//! nuls, longueur du bloc (`u64`). Le bloc lui-même est projeté en lecture
//! seule à [`launch_block_address`], deux pages au-dessus du bloc de
//! départ (une page de garde entre les deux). Sans marque (16 octets
//! nuls), il n'y a pas de bloc : arguments et environnement vides.
//!
//! Format du bloc (version [`LAUNCH_VERSION`], petit-boutiste) : en-tête de
//! [`HEADER_BYTES`] octets — `BSLTARGS`, version `u32`, longueur totale
//! `u32`, nombre d'arguments, de variables, de poignées nommées, longueur
//! du dossier courant (quatre `u32`) — puis, dans cet ordre : chaque
//! argument (longueur `u32`, octets UTF-8) ; chaque variable (longueur de
//! la clé `u32`, clé, longueur de la valeur `u32`, valeur) ; le dossier
//! courant (octets UTF-8) ; chaque poignée nommée (longueur du nom `u8`,
//! nom ASCII, poignée `u32`). Rien après.
//!
//! Bornes : [`MAX_ARGS`] arguments et [`MAX_ARGS_BYTES`] octets en tout ;
//! [`MAX_VARS`] variables et [`MAX_ENV_BYTES`] octets de clés et valeurs ;
//! [`MAX_CWD_BYTES`] octets de dossier courant ; [`MAX_NAMED`] poignées
//! nommées, nom de 1 à [`NAME_MAX`] octets ASCII visibles, poignée d'au
//! moins 2 (0 est nulle, 1 désigne le processus lui-même), toutes
//! distinctes, noms distincts. Une clé de variable n'est pas vide, sans
//! `=` ni octet nul. Tout bloc qui s'en écarte est refusé
//! ([`LaunchError`]) sans jamais paniquer : le lanceur n'est pas cru.
//!
//! Une variable d'environnement ne porte aucune autorité : seules les
//! poignées nommées en portent, et le lanceur ne peut donner que les
//! siennes (`process_grant`).
//!
//! **Espace de noms (version 2, 0.13.0, demande A4 de Pyrite).** Un bloc
//! de version [`LAUNCH_VERSION_NAMESPACE`] porte en plus, après les
//! poignées nommées : un mot de drapeaux `u32` ([`NAMESPACE_INHERIT`],
//! tout autre bit refusé), le nombre d'entrées `u32`, puis chaque entrée
//! (longueur du préfixe `u16`, préfixe UTF-8, poignée `u32`). Un préfixe
//! est un chemin absolu normalisé : `/` seul, ou `/a/b` sans `/` final,
//! sans composant vide, `.` ni `..`, sans octet nul, au plus
//! [`MAX_PREFIX_BYTES`] octets ; au plus [`MAX_NAMESPACE`] entrées,
//! préfixes et poignées distincts, poignées d'au moins 2. Le lanceur
//! n'écrit la version 2 que s'il donne un espace de noms : un bloc sans
//! espace de noms reste en version 1, que les lecteurs de 0.12.0 lisent.
//!
//! Basalte ne donne au bloc que sa forme : ce qu'une poignée d'entrée
//! ouvre (un `SEND` vers le service de fichiers, borné au sous-arbre) est
//! l'affaire de ce service (Ardoise), la résolution d'un chemin (préfixe
//! le plus long) et la règle d'héritage appliquée par `Command` celle de
//! la bibliothèque d'exécution (Pyrite). [`NAMESPACE_INHERIT`] dit à
//! l'enfant qu'il peut, par défaut, transmettre tout son espace de noms à
//! ses propres enfants ; c'est une convention : seule la capacité décide
//! (sans `DUPLICATE` sur ses poignées, l'enfant ne peut rien redonner).

use crate::start::start_block_address;

/// Signature de la marque, dans la page du bloc de départ.
pub const LAUNCH_MAGIC: [u8; 8] = *b"BSLTLNCH";
/// Signature du bloc.
pub const ARGS_MAGIC: [u8; 8] = *b"BSLTARGS";
/// Version de la marque, et du bloc sans espace de noms.
pub const LAUNCH_VERSION: u32 = 1;
/// Version d'un bloc qui porte un espace de noms (0.13.0).
pub const LAUNCH_VERSION_NAMESPACE: u32 = 2;
/// Drapeau de l'espace de noms : héritable par les enfants de l'enfant.
pub const NAMESPACE_INHERIT: u32 = 1;
/// Entrées d'espace de noms au plus.
pub const MAX_NAMESPACE: usize = 32;
/// Longueur d'un préfixe au plus.
pub const MAX_PREFIX_BYTES: usize = 1024;
/// Position de la marque dans la page du bloc de départ (au-delà de
/// `START_BYTES`).
pub const LAUNCH_MARK_AT: usize = 2048;
/// Taille de la marque.
pub const MARK_BYTES: usize = 24;
/// Taille de l'en-tête du bloc.
pub const HEADER_BYTES: usize = 32;
pub const MAX_ARGS: usize = 256;
pub const MAX_ARGS_BYTES: usize = 64 * 1024;
pub const MAX_VARS: usize = 1024;
pub const MAX_ENV_BYTES: usize = 64 * 1024;
pub const MAX_CWD_BYTES: usize = 4096;
pub const MAX_NAMED: usize = 32;
pub const NAME_MAX: usize = 31;
/// Taille maximale d'un bloc valide (bornes comprises), arrondie à la
/// page : ce que le lanceur projette au plus.
pub const MAX_LAUNCH_BYTES: usize = (HEADER_BYTES
    + MAX_ARGS * 4
    + MAX_ARGS_BYTES
    + MAX_VARS * 8
    + MAX_ENV_BYTES
    + MAX_CWD_BYTES
    + MAX_NAMED * (1 + NAME_MAX + 4)
    + 8
    + MAX_NAMESPACE * (2 + MAX_PREFIX_BYTES + 4))
    .next_multiple_of(4096);

const PAGE: u64 = 4096;
/// Première poignée qu'un programme peut recevoir.
const FIRST_HANDLE: u32 = 2;

/// Adresse du bloc de lancement d'un programme dont le tampon de messages
/// est à `messages` : deux pages au-dessus du bloc de départ.
pub const fn launch_block_address(messages: u64) -> u64 {
    start_block_address(messages) + 2 * PAGE
}

/// Pourquoi une marque ou un bloc est refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchError {
    Truncated,
    BadMagic,
    BadVersion,
    BadLength,
    TooManyArgs,
    BadArg,
    TooManyVars,
    BadVar,
    BadCwd,
    BadNamed,
    /// Espace de noms invalide (drapeau inconnu, préfixe, poignée,
    /// doublon, nombre).
    BadNamespace,
    /// Octets après la dernière entrée.
    Trailing,
}

/// Ce que le lanceur veut transmettre (côté écriture).
#[derive(Debug, Clone, Copy, Default)]
pub struct LaunchSpec<'a> {
    pub args: &'a [&'a str],
    pub env: &'a [(&'a str, &'a str)],
    pub cwd: &'a str,
    /// Nom et poignée chez l'enfant.
    pub named: &'a [(&'a str, u32)],
}

/// Espace de noms donné à l'enfant (côté écriture) : (préfixe, poignée
/// chez l'enfant), et s'il est héritable.
#[derive(Debug, Clone, Copy, Default)]
pub struct Namespace<'a> {
    pub inherit: bool,
    pub entries: &'a [(&'a str, u32)],
}

impl Namespace<'_> {
    /// Aucun espace de noms : bloc de version 1.
    pub const NONE: Namespace<'static> = Namespace {
        inherit: false,
        entries: &[],
    };

    fn is_none(&self) -> bool {
        !self.inherit && self.entries.is_empty()
    }

    fn check(&self) -> Result<(), LaunchError> {
        let e = self.entries;
        let ok = e.len() <= MAX_NAMESPACE
            && e.iter()
                .all(|(p, h)| prefix_ok(p.as_bytes()) && *h >= FIRST_HANDLE)
            && e.iter()
                .enumerate()
                .all(|(i, (p, h))| e[i + 1..].iter().all(|(q, g)| q != p && g != h));
        ok.then_some(()).ok_or(LaunchError::BadNamespace)
    }

    fn size(&self) -> usize {
        if self.is_none() {
            return 0;
        }
        8 + self
            .entries
            .iter()
            .map(|(p, _)| 2 + p.len() + 4)
            .sum::<usize>()
    }
}

impl LaunchSpec<'_> {
    /// Taille du bloc ; `Err` si une borne ou une règle est violée.
    pub fn size(&self) -> Result<usize, LaunchError> {
        self.size_in(&Namespace::NONE)
    }

    /// Taille du bloc avec l'espace de noms `ns` (version 2 s'il n'est pas
    /// vide).
    pub fn size_in(&self, ns: &Namespace<'_>) -> Result<usize, LaunchError> {
        self.check()?;
        ns.check()?;
        Ok(ns.size()
            + HEADER_BYTES
            + self.args.iter().map(|a| 4 + a.len()).sum::<usize>()
            + self
                .env
                .iter()
                .map(|(k, v)| 8 + k.len() + v.len())
                .sum::<usize>()
            + self.cwd.len()
            + self
                .named
                .iter()
                .map(|(n, _)| 1 + n.len() + 4)
                .sum::<usize>())
    }

    fn check(&self) -> Result<(), LaunchError> {
        if self.args.len() > MAX_ARGS {
            return Err(LaunchError::TooManyArgs);
        }
        if self.args.iter().map(|a| a.len()).sum::<usize>() > MAX_ARGS_BYTES {
            return Err(LaunchError::BadArg);
        }
        if self.env.len() > MAX_VARS {
            return Err(LaunchError::TooManyVars);
        }
        let env_bytes: usize = self.env.iter().map(|(k, v)| k.len() + v.len()).sum();
        if env_bytes > MAX_ENV_BYTES || !self.env.iter().all(|(k, _)| key_ok(k.as_bytes())) {
            return Err(LaunchError::BadVar);
        }
        if self.cwd.len() > MAX_CWD_BYTES {
            return Err(LaunchError::BadCwd);
        }
        let named = self.named;
        let names_ok = named.len() <= MAX_NAMED
            && named
                .iter()
                .all(|(n, h)| name_ok(n.as_bytes()) && *h >= FIRST_HANDLE)
            && named
                .iter()
                .enumerate()
                .all(|(i, (n, h))| named[i + 1..].iter().all(|(m, g)| m != n && g != h));
        if !names_ok {
            return Err(LaunchError::BadNamed);
        }
        Ok(())
    }

    /// Écrit le bloc au début de `out` ; rend sa taille. Rien n'est écrit
    /// si une règle est violée ou si `out` est trop court.
    pub fn write(&self, out: &mut [u8]) -> Result<usize, LaunchError> {
        self.write_in(&Namespace::NONE, out)
    }

    /// Comme [`LaunchSpec::write`], avec l'espace de noms `ns`.
    pub fn write_in(&self, ns: &Namespace<'_>, out: &mut [u8]) -> Result<usize, LaunchError> {
        let size = self.size_in(ns)?;
        let out = out.get_mut(..size).ok_or(LaunchError::Truncated)?;
        let mut w = Writer { out, at: 0 };
        w.bytes(&ARGS_MAGIC);
        w.u32(if ns.is_none() {
            LAUNCH_VERSION
        } else {
            LAUNCH_VERSION_NAMESPACE
        });
        for n in [
            size,
            self.args.len(),
            self.env.len(),
            self.named.len(),
            self.cwd.len(),
        ] {
            w.u32(n as u32);
        }
        for a in self.args {
            w.u32(a.len() as u32);
            w.bytes(a.as_bytes());
        }
        for (k, v) in self.env {
            w.u32(k.len() as u32);
            w.bytes(k.as_bytes());
            w.u32(v.len() as u32);
            w.bytes(v.as_bytes());
        }
        w.bytes(self.cwd.as_bytes());
        for (n, h) in self.named {
            w.bytes(&[n.len() as u8]);
            w.bytes(n.as_bytes());
            w.u32(*h);
        }
        if !ns.is_none() {
            w.u32(u32::from(ns.inherit) * NAMESPACE_INHERIT);
            w.u32(ns.entries.len() as u32);
            for (p, h) in ns.entries {
                w.bytes(&(p.len() as u16).to_le_bytes());
                w.bytes(p.as_bytes());
                w.u32(*h);
            }
        }
        Ok(size)
    }
}

struct Writer<'o> {
    out: &'o mut [u8],
    at: usize,
}

impl Writer<'_> {
    fn bytes(&mut self, b: &[u8]) {
        self.out[self.at..self.at + b.len()].copy_from_slice(b);
        self.at += b.len();
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
}

fn key_ok(k: &[u8]) -> bool {
    !k.is_empty() && !k.contains(&b'=') && !k.contains(&0)
}

fn name_ok(n: &[u8]) -> bool {
    (1..=NAME_MAX).contains(&n.len()) && n.iter().all(u8::is_ascii_graphic)
}

/// Chemin absolu normalisé : `/`, ou `/a/b` sans composant vide, `.` ni
/// `..`, sans `/` final ni octet nul.
fn prefix_ok(p: &[u8]) -> bool {
    if p == b"/" {
        return true;
    }
    p.len() <= MAX_PREFIX_BYTES
        && p.first() == Some(&b'/')
        && !p.contains(&0)
        && p[1..]
            .split(|b| *b == b'/')
            .all(|c| !c.is_empty() && c != b"." && c != b"..")
}

/// Écrit la marque dans `page` (la page du bloc de départ) pour un bloc de
/// `length` octets ; `None` si la page est trop courte.
pub fn write_mark(page: &mut [u8], length: usize) -> Option<()> {
    let m = page.get_mut(LAUNCH_MARK_AT..LAUNCH_MARK_AT + MARK_BYTES)?;
    m[..8].copy_from_slice(&LAUNCH_MAGIC);
    m[8..12].copy_from_slice(&LAUNCH_VERSION.to_le_bytes());
    m[12..16].fill(0);
    m[16..24].copy_from_slice(&(length as u64).to_le_bytes());
    Some(())
}

/// Lit la marque dans `page` : `Ok(None)` sans marque (octets nuls),
/// `Ok(Some(longueur))` sinon, bornée par [`MAX_LAUNCH_BYTES`].
pub fn read_mark(page: &[u8]) -> Result<Option<usize>, LaunchError> {
    let m = page
        .get(LAUNCH_MARK_AT..LAUNCH_MARK_AT + MARK_BYTES)
        .ok_or(LaunchError::Truncated)?;
    if m.iter().all(|b| *b == 0) {
        return Ok(None);
    }
    if m[..8] != LAUNCH_MAGIC {
        return Err(LaunchError::BadMagic);
    }
    if u32::from_le_bytes([m[8], m[9], m[10], m[11]]) != LAUNCH_VERSION || m[12..16] != [0; 4] {
        return Err(LaunchError::BadVersion);
    }
    let len = u64::from_le_bytes(m[16..24].try_into().map_err(|_| LaunchError::Truncated)?);
    if !(HEADER_BYTES as u64..=MAX_LAUNCH_BYTES as u64).contains(&len) {
        return Err(LaunchError::BadLength);
    }
    Ok(Some(len as usize))
}

/// Lecteur sur des octets non validés : toute lecture hors bornes est une
/// erreur.
#[derive(Clone)]
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], LaunchError> {
        let end = self.at.checked_add(n).ok_or(LaunchError::Truncated)?;
        let s = self.b.get(self.at..end).ok_or(LaunchError::Truncated)?;
        self.at = end;
        Ok(s)
    }
    fn u32(&mut self) -> Result<usize, LaunchError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
    }
    fn text(&mut self, n: usize, bad: LaunchError) -> Result<&'a str, LaunchError> {
        core::str::from_utf8(self.take(n).map_err(|_| bad)?).map_err(|_| bad)
    }
}

/// Bloc de lancement validé : lu une fois par [`Launch::read`], parcouru
/// ensuite sans copie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Launch<'a> {
    bytes: &'a [u8],
    argc: usize,
    envc: usize,
    namedc: usize,
    cwd: &'a str,
    /// Début des variables, des poignées nommées.
    env_at: usize,
    named_at: usize,
    /// Espace de noms (version 2) : début des entrées, nombre, héritable.
    ns_at: usize,
    nsc: usize,
    inherit: bool,
}

impl<'a> Launch<'a> {
    /// Bloc vide : ce que voit un programme lancé sans bloc.
    pub const EMPTY: Launch<'static> = Launch {
        bytes: &[],
        argc: 0,
        envc: 0,
        namedc: 0,
        cwd: "",
        env_at: 0,
        named_at: 0,
        ns_at: 0,
        nsc: 0,
        inherit: false,
    };

    /// Lit et valide le bloc au début de `bytes`.
    pub fn read(bytes: &'a [u8]) -> Result<Self, LaunchError> {
        let mut r = Reader { b: bytes, at: 0 };
        if r.take(8)? != ARGS_MAGIC {
            return Err(LaunchError::BadMagic);
        }
        let version = r.u32()?;
        if version != LAUNCH_VERSION as usize && version != LAUNCH_VERSION_NAMESPACE as usize {
            return Err(LaunchError::BadVersion);
        }
        let size = r.u32()?;
        if !(HEADER_BYTES..=MAX_LAUNCH_BYTES).contains(&size) || size > bytes.len() {
            return Err(LaunchError::BadLength);
        }
        let (argc, envc, namedc, cwd_len) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        let mut r = Reader {
            b: &bytes[..size],
            at: HEADER_BYTES,
        };
        if argc > MAX_ARGS {
            return Err(LaunchError::TooManyArgs);
        }
        let mut total = 0usize;
        for _ in 0..argc {
            let n = r.u32().map_err(|_| LaunchError::BadArg)?;
            total = total.saturating_add(n);
            if total > MAX_ARGS_BYTES {
                return Err(LaunchError::BadArg);
            }
            r.text(n, LaunchError::BadArg)?;
        }
        if envc > MAX_VARS {
            return Err(LaunchError::TooManyVars);
        }
        let env_at = r.at;
        let mut total = 0usize;
        for _ in 0..envc {
            let kn = r.u32().map_err(|_| LaunchError::BadVar)?;
            total = total.saturating_add(kn);
            if total > MAX_ENV_BYTES {
                return Err(LaunchError::BadVar);
            }
            let key = r.text(kn, LaunchError::BadVar)?;
            if !key_ok(key.as_bytes()) {
                return Err(LaunchError::BadVar);
            }
            let vn = r.u32().map_err(|_| LaunchError::BadVar)?;
            total = total.saturating_add(vn);
            if total > MAX_ENV_BYTES {
                return Err(LaunchError::BadVar);
            }
            r.text(vn, LaunchError::BadVar)?;
        }
        if cwd_len > MAX_CWD_BYTES {
            return Err(LaunchError::BadCwd);
        }
        let cwd = r.text(cwd_len, LaunchError::BadCwd)?;
        if namedc > MAX_NAMED {
            return Err(LaunchError::BadNamed);
        }
        let named_at = r.at;
        let mut launch = Self {
            bytes: &bytes[..size],
            argc,
            envc,
            namedc,
            cwd,
            env_at,
            named_at,
            ns_at: 0,
            nsc: 0,
            inherit: false,
        };
        let mut handles = [0u32; MAX_NAMED];
        for i in 0..namedc {
            let n = r.take(1).map_err(|_| LaunchError::BadNamed)?[0] as usize;
            let name = r.take(n).map_err(|_| LaunchError::BadNamed)?;
            let h = r.u32().map_err(|_| LaunchError::BadNamed)? as u32;
            if !name_ok(name) || h < FIRST_HANDLE || handles[..i].contains(&h) {
                return Err(LaunchError::BadNamed);
            }
            if launch.named().take(i).any(|(m, _)| m.as_bytes() == name) {
                return Err(LaunchError::BadNamed);
            }
            handles[i] = h;
        }
        if version == LAUNCH_VERSION_NAMESPACE as usize {
            let bad = |_| LaunchError::BadNamespace;
            let flags = r.u32().map_err(bad)?;
            let nsc = r.u32().map_err(bad)?;
            if flags & !(NAMESPACE_INHERIT as usize) != 0 || nsc > MAX_NAMESPACE {
                return Err(LaunchError::BadNamespace);
            }
            launch.inherit = flags != 0;
            launch.ns_at = r.at;
            launch.nsc = nsc;
            let mut handles = [0u32; MAX_NAMESPACE];
            for i in 0..nsc {
                let n = r.take(2).map_err(bad)?;
                let n = usize::from(u16::from_le_bytes([n[0], n[1]]));
                let prefix = r.text(n, LaunchError::BadNamespace)?;
                let h = r.u32().map_err(bad)? as u32;
                if !prefix_ok(prefix.as_bytes()) || h < FIRST_HANDLE || handles[..i].contains(&h) {
                    return Err(LaunchError::BadNamespace);
                }
                if launch.namespace().take(i).any(|(p, _)| p == prefix) {
                    return Err(LaunchError::BadNamespace);
                }
                handles[i] = h;
            }
        }
        if r.at != size {
            return Err(LaunchError::Trailing);
        }
        Ok(launch)
    }

    /// Arguments, dans l'ordre.
    pub fn args(&self) -> impl Iterator<Item = &'a str> + 'a {
        let mut r = Reader {
            b: self.bytes,
            at: HEADER_BYTES,
        };
        (0..self.argc).map_while(move |_| {
            let n = r.u32().ok()?;
            r.text(n, LaunchError::BadArg).ok()
        })
    }

    /// Variables d'environnement (clé, valeur), dans l'ordre.
    pub fn env(&self) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        let mut r = Reader {
            b: self.bytes,
            at: self.env_at,
        };
        (0..self.envc).map_while(move |_| {
            let kn = r.u32().ok()?;
            let k = r.text(kn, LaunchError::BadVar).ok()?;
            let vn = r.u32().ok()?;
            Some((k, r.text(vn, LaunchError::BadVar).ok()?))
        })
    }

    /// Valeur de la variable `key` (la première).
    pub fn var(&self, key: &str) -> Option<&'a str> {
        self.env().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    /// Dossier courant (vide : non donné).
    pub fn cwd(&self) -> &'a str {
        self.cwd
    }

    /// Poignées nommées (nom, poignée), dans l'ordre.
    pub fn named(&self) -> impl Iterator<Item = (&'a str, u32)> + 'a {
        let mut r = Reader {
            b: self.bytes,
            at: self.named_at,
        };
        (0..self.namedc).map_while(move |_| {
            let n = r.take(1).ok()?[0] as usize;
            let name = core::str::from_utf8(r.take(n).ok()?).ok()?;
            Some((name, r.u32().ok()? as u32))
        })
    }

    /// Poignée nommée `name`.
    pub fn handle(&self, name: &str) -> Option<u32> {
        self.named().find(|(n, _)| *n == name).map(|(_, h)| h)
    }

    /// Espace de noms (préfixe, poignée), dans l'ordre ; vide en version 1.
    pub fn namespace(&self) -> impl Iterator<Item = (&'a str, u32)> + 'a {
        let mut r = Reader {
            b: self.bytes,
            at: self.ns_at,
        };
        (0..self.nsc).map_while(move |_| {
            let n = r.take(2).ok()?;
            let n = usize::from(u16::from_le_bytes([n[0], n[1]]));
            let prefix = r.text(n, LaunchError::BadNamespace).ok()?;
            Some((prefix, r.u32().ok()? as u32))
        })
    }

    /// Vrai si le lanceur a rendu l'espace de noms héritable
    /// ([`NAMESPACE_INHERIT`]).
    pub fn inherits(&self) -> bool {
        self.inherit
    }

    /// Nombre d'arguments, de variables, de poignées nommées.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.argc, self.envc, self.namedc)
    }
}

#[cfg(test)]
mod tests;
