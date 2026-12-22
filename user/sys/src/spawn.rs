//! Lancer un programme depuis un processus (0.12.0, fonctionnalité
//! `spawn`) : le chargeur d'`init`, rendu commun, et ce dont
//! `std::process::Command` a besoin.
//!
//! Tout passe par des appels que le noyau offre à n'importe quel
//! processus : `process_create` prend le quota de l'enfant **sur celui du
//! lanceur** ; chaque segment, la pile, le tampon de messages, le bloc de
//! départ et le bloc de lancement sont des `Memory` débitées **au compte de
//! l'enfant** (`memory_create_for`), écrites à travers une fenêtre du
//! lanceur puis projetées chez l'enfant ; l'enfant ne reçoit que les
//! poignées que le lanceur possède et choisit de lui donner
//! (`process_grant`, droits réduits au besoin), nommées dans son bloc de
//! lancement. Rien n'est hérité implicitement.
//!
//! Disposition de l'enfant (celle d'un service d'`init`) : image à une
//! base tirée au hasard (`basalte_uspace::init_layout`), bloc des
//! variables locales du fil initial une page après elle (`PT_TLS`) ; pile,
//! tampon de messages, bloc de départ ([`start_block_address`]) et bloc de
//! lancement ([`launch_block_address`]) autour du sommet de pile tiré au
//! hasard. Le fil initial reçoit le mot de départ dans `rdi`.
//!
//! Image partagée (0.17.0, demande A1 de Pyrite) : avec
//! [`Loader::spawn_from`], le fichier de l'exécutable est aussi une
//! `Memory` déjà en mémoire ([`Shared`] : l'image de démarrage, ou la
//! fenêtre d'un fichier donnée par un service). Chaque segment qui peut
//! l'être (`basalte_elf::pie::Pie::projectable` : ni inscriptible, ni
//! relogé, au début d'une page du fichier, sans zéros à ajouter) est
//! projeté chez l'enfant depuis cette `Memory`, en lecture seule (et
//! exécutable pour le texte), sans copie ni débit : un exemplaire par
//! machine, partagé par tous les enfants. Les segments inscriptibles sont
//! copiés comme avant. Le noyau garantit qu'aucune de ces pages ne devient
//! inscriptible : la `Memory` partagée n'a jamais `WRITE` (une
//! `ReadOnlyRam` jamais, une source scellée par la première projection
//! exécutable), et `memory_protect` ne dépasse pas les droits de la
//! projection.

use basalte_elf::Segment;
use basalte_elf::pie::Pie;
use basalte_manifest::StartWord;
use basalte_manifest::launch::{
    LaunchSpec, MAX_LAUNCH_BYTES, MAX_NAMED, MAX_NAMESPACE, Namespace, launch_block_address,
    write_mark,
};
use basalte_manifest::start::{StartBlock, start_block_address};
use basalte_uspace::{INIT_STACK_PAGES, InitLayout, init_layout};

use crate::{
    ACCESS_EXECUTE, ACCESS_READ, ACCESS_WRITE, Error, INIT_SELF, MAX_MAP_PAGES, Rights,
    THREAD_SPEC_VERSION, ThreadSpec, handle_close, handle_duplicate, memory_create_for, memory_map,
    memory_protect, memory_unmap, process_create, process_grant, process_start, thread_create,
};

/// Raison d'un échec, en octets (écrite telle quelle par `init`).
pub type Why = &'static [u8];

/// La fenêtre du lanceur n'a pas pu être retirée : elle reste occupée,
/// plus aucun lancement ne doit passer par ce chargeur.
pub const SCRATCH_STUCK: Why = b"scratch unmap";

const PAGE: u64 = 4096;
const RW: u64 = ACCESS_READ | ACCESS_WRITE;
const ME: u64 = INIT_SELF as u64;

/// Image chargée chez un enfant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loaded {
    pub layout: InitLayout,
    /// Valeur de `FS` du fil initial (0 sans `PT_TLS`).
    pub fs_base: u64,
}

/// Fichier d'un exécutable déjà en mémoire (0.17.0, A1) : la `Memory`
/// `memory` du lanceur (`READ`, `MAP`, et `EXECUTE` pour projeter le texte ;
/// jamais `WRITE`), dont la page `first_page` porte l'octet 0 du fichier.
/// Par exemple l'image de démarrage (capacité `boot-image`) et la page de
/// l'entrée (`Entry::offset / 4096`), ou la fenêtre d'un fichier qu'un
/// service a dérivée et donnée (`first_page` 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shared {
    pub memory: u64,
    pub first_page: u64,
}

/// Chargeur : écrit les `Memory` d'un enfant à travers une fenêtre de son
/// propre espace.
#[derive(Debug)]
pub struct Loader {
    scratch: u64,
}

impl Loader {
    /// Chargeur qui écrit à travers la fenêtre `scratch` (alignée sur une
    /// page).
    ///
    /// # Safety
    /// La plage `[scratch, scratch + 1 Gio)` de l'espace de l'appelant
    /// n'est projetée par rien d'autre et ne l'est jamais pendant la vie du
    /// chargeur ; un seul chargeur s'en sert (les méthodes prennent
    /// `&mut self` : un fil à la fois).
    pub const unsafe fn new(scratch: u64) -> Self {
        Self { scratch }
    }

    /// `Memory` neuve de `pages` pages au compte de `child`, écrite par
    /// `fill` à travers la fenêtre, retirée aussitôt. `None` de `fill` :
    /// rien n'est gardé.
    pub fn written(
        &mut self,
        child: u64,
        pages: u64,
        fill: impl FnOnce(&mut [u8]) -> Option<()>,
    ) -> Result<u64, Why> {
        let mem = memory_create_for(pages, child).map_err(|_| b"memory".as_slice())?;
        if memory_map(ME, mem, self.scratch, 0, pages, RW).is_ok() {
            let filled = {
                // SAFETY: `pages` pages neuves (à zéro) projetées en lecture
                // et écriture à la fenêtre à l'instant, au seul chargeur
                // (contrat de `new`, `&mut self`), et l'enfant ne les a pas
                // encore ; retirées juste après.
                let bytes = unsafe {
                    core::slice::from_raw_parts_mut(
                        self.scratch as *mut u8,
                        (pages * PAGE) as usize,
                    )
                };
                fill(bytes)
            };
            // Même en cas d'erreur, la fenêtre doit être libre pour le
            // lancement suivant.
            if !unmap_all(self.scratch, pages) {
                let _ = handle_close(mem);
                return Err(SCRATCH_STUCK);
            }
            if filled.is_some() {
                return Ok(mem);
            }
        }
        let _ = handle_close(mem);
        Err(b"memory fill")
    }

    /// `pages` pages au compte de `child`, écrites par `fill`, projetées
    /// chez lui à `va` par une poignée **sans `WRITE`** : il les lit et ne
    /// peut pas les rendre inscriptibles. Le lanceur n'en garde rien.
    pub fn give_read_only(
        &mut self,
        child: u64,
        va: u64,
        pages: u64,
        fill: impl FnOnce(&mut [u8]) -> Option<()>,
    ) -> Result<(), Why> {
        let mem = self.written(child, pages, fill)?;
        let rights = u64::from((Rights::READ | Rights::MAP).bits());
        let reader = handle_duplicate(mem, rights, 0, 0);
        let _ = handle_close(mem);
        let reader = reader.map_err(|_| b"start block".as_slice())?;
        let mapped = memory_map(child, reader, va, 0, pages, ACCESS_READ);
        let _ = handle_close(reader);
        mapped.map_err(|_| b"start block map".as_slice())
    }

    /// Copie le segment `seg` dans une `Memory` neuve au compte de
    /// `child`, relocations appliquées, puis la projette chez lui à son
    /// adresse plus `base`, avec ses droits ; une projection exécutable la
    /// scelle.
    pub fn load_segment(
        &mut self,
        child: u64,
        pie: &Pie<'_>,
        seg: &Segment<'_>,
        base: u64,
    ) -> Result<(), Why> {
        let pages = seg.mem_size.div_ceil(PAGE);
        let (start, end) = (seg.virt_addr, seg.virt_addr + seg.mem_size);
        let mem = self
            .written(child, pages, |bytes| {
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
            .map_err(|why| {
                if why == SCRATCH_STUCK {
                    why
                } else {
                    b"segment"
                }
            })?;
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

    /// Projette chez `child`, depuis le fichier `shared` dont il commence à
    /// la page `file_page`, le segment `seg` (non inscriptible :
    /// [`Pie::projectable`]) à son adresse plus `base`, en lecture (et en
    /// exécution pour le texte). Rien n'est copié ni débité que les tables
    /// de l'enfant.
    pub fn project_segment(
        child: u64,
        shared: Shared,
        file_page: u64,
        seg: &Segment<'_>,
        base: u64,
    ) -> Result<(), Why> {
        let pages = seg.mem_size.div_ceil(PAGE);
        let access = if seg.flags.execute {
            ACCESS_READ | ACCESS_EXECUTE
        } else {
            ACCESS_READ
        };
        let offset = shared
            .first_page
            .checked_add(file_page)
            .ok_or(b"shared segment".as_slice())?;
        if map_pieces(
            child,
            shared.memory,
            base + seg.virt_addr,
            offset,
            pages,
            access,
        ) {
            Ok(())
        } else {
            Err(b"shared segment map")
        }
    }

    /// Bloc des variables locales du fil initial de `child` (`pages`
    /// pages, voir [`Pie::write_tls_block`]) dans une `Memory` neuve à son
    /// compte, projetée en lecture et écriture une page après son image
    /// chargée à `base` ; rend la valeur de `FS`.
    pub fn load_tls(
        &mut self,
        child: u64,
        pie: &Pie<'_>,
        pages: u64,
        base: u64,
    ) -> Result<u64, Why> {
        let va = base + pie.span() + PAGE;
        let mut fs = 0;
        let mem = self
            .written(child, pages, |bytes| {
                fs = pie.write_tls_block(bytes, va, base)?;
                Some(())
            })
            .map_err(|why| if why == SCRATCH_STUCK { why } else { b"tls" })?;
        let mapped = memory_map(child, mem, va, 0, pages, RW);
        let _ = handle_close(mem);
        mapped.map(|()| fs).map_err(|_| b"tls map".as_slice())
    }

    /// Image `pie` chargée chez `child` (processus `Created`) : placement
    /// tiré de `random`, segments, bloc des variables locales, `PT_GNU_RELRO`
    /// remis en lecture seule, pile. Le tampon de messages et les blocs de
    /// départ restent à donner.
    pub fn load(&mut self, child: u64, pie: &Pie<'_>, random: [u64; 2]) -> Result<Loaded, Why> {
        self.load_from(child, pie, random, None)
    }

    /// Comme [`Loader::load`] ; avec `shared`, le fichier de `pie` en
    /// mémoire, chaque segment projetable est projeté depuis lui au lieu
    /// d'être copié ([`Loader::project_segment`]).
    pub fn load_from(
        &mut self,
        child: u64,
        pie: &Pie<'_>,
        random: [u64; 2],
        shared: Option<Shared>,
    ) -> Result<Loaded, Why> {
        // Une page de garde après l'image, puis le bloc des variables
        // locales.
        let tls_pages = pie.tls().map_or(0, |t| t.block_size().div_ceil(PAGE));
        let tls_room = if tls_pages > 0 {
            (1 + tls_pages) * PAGE
        } else {
            0
        };
        let layout =
            init_layout(random[0], random[1], pie.span() + tls_room).ok_or(b"span".as_slice())?;
        for seg in pie.segments() {
            match shared.zip(pie.projectable(&seg)) {
                Some((shared, page)) => {
                    Self::project_segment(child, shared, page, &seg, layout.base)?;
                }
                None => self.load_segment(child, pie, &seg, layout.base)?,
            }
        }
        let fs_base = if tls_pages > 0 {
            self.load_tls(child, pie, tls_pages, layout.base)?
        } else {
            0
        };
        if let Some((start, end)) = pie.relro() {
            // Règle de glibc (`_dl_protect_relro`) : début et fin arrondis à
            // la page inférieure.
            let (from, to) = (start & !(PAGE - 1), end & !(PAGE - 1));
            if to > from && !protect_read(child, layout.base + from, (to - from) / PAGE) {
                return Err(b"relro");
            }
        }
        let bottom = layout.stack_top - INIT_STACK_PAGES * PAGE;
        let stack = give(child, INIT_STACK_PAGES, bottom)?;
        let _ = handle_close(stack);
        Ok(Loaded { layout, fs_base })
    }

    /// Lance `cmd` : processus neuf, image chargée, poignées données, blocs
    /// écrits, fil initial créé, processus démarré. Un échec ferme la
    /// poignée de l'enfant, ce qui le détruit avec tout ce qui lui a été
    /// débité ; le quota revient au lanceur.
    pub fn spawn(&mut self, cmd: &Command<'_>) -> Result<Child, Why> {
        self.spawn_in(cmd, &Mounts::NONE)
    }

    /// Comme [`Loader::spawn`], avec un espace de noms (0.13.0, A4) : chaque
    /// entrée est une poignée du lanceur donnée à l'enfant et écrite sous
    /// son préfixe dans le bloc de lancement (version 2). Les droits sont
    /// ceux que le lanceur choisit : pour que l'enfant puisse transmettre
    /// son espace de noms (`inherit`), il lui faut `DUPLICATE`.
    pub fn spawn_in(&mut self, cmd: &Command<'_>, mounts: &Mounts<'_>) -> Result<Child, Why> {
        self.spawn_with(cmd, mounts, None)
    }

    /// Comme [`Loader::spawn_in`], l'exécutable projeté sans copie depuis
    /// le fichier `shared` (0.17.0, A1) : texte et données constantes
    /// partagés avec tout autre lancement du même fichier, seuls les
    /// segments inscriptibles copiés. `cmd.image` doit être les octets de
    /// ce fichier (en général, `shared` projetée en lecture chez le
    /// lanceur) : le chargeur lit les en-têtes et les relocations dans
    /// `cmd.image`, l'enfant exécute les pages de `shared`.
    pub fn spawn_from(
        &mut self,
        cmd: &Command<'_>,
        mounts: &Mounts<'_>,
        shared: Shared,
    ) -> Result<Child, Why> {
        self.spawn_with(cmd, mounts, Some(shared))
    }

    fn spawn_with(
        &mut self,
        cmd: &Command<'_>,
        mounts: &Mounts<'_>,
        shared: Option<Shared>,
    ) -> Result<Child, Why> {
        let pie = Pie::parse(cmd.image).map_err(|_| b"elf".as_slice())?;
        let child = process_create(cmd.quota, cmd.band, cmd.end_notification, cmd.end_bits)
            .map_err(|_| b"process".as_slice())?;
        // Nommé d'après son premier argument (0.32.0, `stats_read`) ; sans
        // nom possible, il reste sans nom.
        if let Some(arg) = cmd.args.first() {
            let (name, len) = basalte_uspace::process_name_of(arg);
            if len > 0 {
                let _ = crate::process_name(child, &name[..len]);
            }
        }
        match self.build(cmd, mounts, &pie, child, shared) {
            Ok(base) => Ok(Child {
                process: child,
                base,
            }),
            Err(why) => {
                let _ = handle_close(child);
                Err(why)
            }
        }
    }

    fn build(
        &mut self,
        cmd: &Command<'_>,
        mounts: &Mounts<'_>,
        pie: &Pie<'_>,
        child: u64,
        shared: Option<Shared>,
    ) -> Result<u64, Why> {
        if cmd.grants.len() > MAX_NAMED || mounts.entries.len() > MAX_NAMESPACE {
            return Err(b"grants");
        }
        let loaded = self.load_from(child, pie, cmd.random, shared)?;
        let messages_va = loaded.layout.messages();
        // Poignées données : seulement celles du lanceur, droits choisis
        // par lui (le noyau refuse plus que ce qu'il tient).
        let mut named: [(&str, u32); MAX_NAMED] = [("", 0); MAX_NAMED];
        for (slot, grant) in named.iter_mut().zip(cmd.grants) {
            let index = process_grant(child, grant.handle, grant.rights)
                .map_err(|_| b"grant".as_slice())?;
            *slot = (
                grant.name,
                u32::try_from(index).map_err(|_| b"grant".as_slice())?,
            );
        }
        let mut entries: [(&str, u32); MAX_NAMESPACE] = [("", 0); MAX_NAMESPACE];
        for (slot, mount) in entries.iter_mut().zip(mounts.entries) {
            let index = process_grant(child, mount.handle, mount.rights)
                .map_err(|_| b"namespace grant".as_slice())?;
            *slot = (
                mount.prefix,
                u32::try_from(index).map_err(|_| b"namespace grant".as_slice())?,
            );
        }
        let spec = LaunchSpec {
            args: cmd.args,
            env: cmd.env,
            cwd: cmd.cwd,
            named: &named[..cmd.grants.len()],
        };
        let ns = Namespace {
            inherit: mounts.inherit,
            entries: &entries[..mounts.entries.len()],
        };
        let size = spec.size_in(&ns).map_err(|_| b"launch block".as_slice())?;
        let pages = (size as u64).div_ceil(PAGE);
        debug_assert!(size <= MAX_LAUNCH_BYTES);
        self.give_read_only(child, start_block_address(messages_va), 1, |page| {
            StartBlock::new(None).write(page)?;
            write_mark(page, size)
        })?;
        self.give_read_only(child, launch_block_address(messages_va), pages, |out| {
            spec.write_in(&ns, out).ok().map(|_| ())
        })?;
        let messages = give(child, 1, messages_va)?;
        let word = StartWord {
            restarts: 0,
            init_word: 0,
            messages: messages_va,
        };
        let made = word
            .encode()
            .ok_or(b"start word".as_slice())
            .and_then(|arg| {
                let spec = ThreadSpec {
                    version: THREAD_SPEC_VERSION,
                    entry: loaded.layout.base + pie.entry(),
                    stack: loaded.layout.stack_top,
                    arg,
                    handles: messages,
                    fs_base: loaded.fs_base,
                    ..ThreadSpec::default()
                };
                thread_create(child, &spec).map_err(|_| b"thread".as_slice())
            });
        let _ = handle_close(messages);
        let thread = made?;
        let _ = handle_close(thread);
        loop {
            match process_start(child) {
                Ok(()) => return Ok(loaded.layout.base),
                Err(Error::WouldBlock) => {}
                Err(_) => return Err(b"start"),
            }
        }
    }
}

/// Poignée donnée à l'enfant, sous un nom de son bloc de lancement.
#[derive(Debug, Clone, Copy)]
pub struct Grant<'a> {
    /// 1 à 31 octets ASCII visibles, distincts.
    pub name: &'a str,
    /// Poignée du lanceur.
    pub handle: u64,
    /// Droits donnés (au plus ceux de la poignée).
    pub rights: u64,
}

/// Entrée d'espace de noms donnée à l'enfant (0.13.0, A4).
#[derive(Debug, Clone, Copy)]
pub struct Mount<'a> {
    /// Chemin absolu normalisé (`basalte_manifest::launch`).
    pub prefix: &'a str,
    /// Poignée du lanceur (pour Ardoise : un `SEND` borné au sous-arbre).
    pub handle: u64,
    /// Droits donnés (au plus ceux de la poignée ; `DUPLICATE` pour que
    /// l'enfant puisse la redonner).
    pub rights: u64,
}

/// Espace de noms donné à l'enfant.
#[derive(Debug, Clone, Copy)]
pub struct Mounts<'a> {
    /// L'enfant peut, par défaut, transmettre cet espace de noms aux siens.
    pub inherit: bool,
    pub entries: &'a [Mount<'a>],
}

impl Mounts<'_> {
    /// Aucun espace de noms : bloc de lancement de version 1.
    pub const NONE: Mounts<'static> = Mounts {
        inherit: false,
        entries: &[],
    };
}

/// Ce qu'un lanceur demande.
#[derive(Debug, Clone, Copy)]
pub struct Command<'a> {
    /// Exécutable indépendant de la position.
    pub image: &'a [u8],
    /// Pages du quota de l'enfant, prises sur celui du lanceur.
    pub quota: u64,
    /// Bande (et `PROCESS_SUPERVISOR`), comme `process_create`.
    pub band: u64,
    /// Notification de fin (0 : aucune) et ses bits.
    pub end_notification: u64,
    pub end_bits: u64,
    pub grants: &'a [Grant<'a>],
    pub args: &'a [&'a str],
    pub env: &'a [(&'a str, &'a str)],
    pub cwd: &'a str,
    /// Deux mots aléatoires : base de l'image, sommet de la pile.
    pub random: [u64; 2],
}

/// Enfant lancé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Child {
    /// Poignée du processus (`MANAGE`) : `process_status`, `process_kill`.
    pub process: u64,
    /// Base de son image (la ligne d'une faute s'y rapporte).
    pub base: u64,
}

/// `Memory` neuve (à zéro) de `pages` pages au compte de `child`, projetée
/// chez lui à `va` en lecture et écriture. Rend la poignée du lanceur, à
/// fermer.
pub fn give(child: u64, pages: u64, va: u64) -> Result<u64, Why> {
    let mem = memory_create_for(pages, child).map_err(|_| b"memory".as_slice())?;
    if memory_map(child, mem, va, 0, pages, RW).is_err() {
        let _ = handle_close(mem);
        return Err(b"map");
    }
    Ok(mem)
}

/// Retire `pages` pages à `va` de chez le lanceur, par morceaux.
pub fn unmap_all(va: u64, pages: u64) -> bool {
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
pub fn protect_read(child: u64, va: u64, pages: u64) -> bool {
    let mut done = 0;
    while done < pages {
        match memory_protect(child, va + done * PAGE, pages - done, ACCESS_READ) {
            Ok(n) if n > 0 => done += n,
            _ => return false,
        }
    }
    true
}

/// Projette `pages` pages de `mem` à partir de sa page `offset` chez
/// `child` à `va`, par morceaux d'au plus `MAX_MAP_PAGES` (borne d'une
/// projection de mémoire présente, `ReadOnlyRam` comprise), chacun repris
/// tant que le sceau n'est pas fini.
pub fn map_pieces(child: u64, mem: u64, va: u64, offset: u64, pages: u64, access: u64) -> bool {
    let mut done = 0;
    while done < pages {
        let n = (pages - done).min(MAX_MAP_PAGES);
        loop {
            match memory_map(child, mem, va + done * PAGE, offset + done, n, access) {
                Ok(()) => break,
                Err(Error::WouldBlock) => {}
                Err(_) => return false,
            }
        }
        done += n;
    }
    true
}

/// Projection reprise tant que le sceau d'une projection exécutable n'est
/// pas fini (`WouldBlock`, travail borné du noyau).
pub fn map_resumed(child: u64, mem: u64, va: u64, pages: u64, access: u64) -> bool {
    loop {
        match memory_map(child, mem, va, 0, pages, access) {
            Ok(()) => return true,
            Err(Error::WouldBlock) => {}
            Err(_) => return false,
        }
    }
}
