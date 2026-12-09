# Silex jalon 1.1 — démarrage UEFI et banc de test — plan d'implémentation

> **Plan exécuté.** Ce plan a été suivi jusqu'au bout ; la version 0.1.0
> publie son résultat. Il est gardé tel qu'il a guidé le travail, avec des
> amendements datés par version là où la réalisation s'en est écartée, et
> toutes ses cases sont cochées. L'état final fait foi ailleurs :
> `CHANGELOG.md` pour le détail de chaque version, le manuel
> (`docs/manual/`) pour le comportement, les commandes et les messages.

**Objectif :** `cargo xtask test` démarre Silex dans QEMU par UEFI, le noyau écrit sa bannière et la mémoire utilisable sur le port série, puis QEMU s'arrête avec le code de succès ; le tout publié en version 0.1.0.

**Architecture :** Un chargeur UEFI maison lit `kernel.elf`, construit les tables de pages (noyau en moitié haute, mémoire vive projetée à `PHYS_OFFSET` — amendé en 0.0.45 : seule la mémoire vive est projetée, ses trous ne le sont pas ; le texte initial « mémoire physique projetée d'un bloc » est caduc), puis saute dans le noyau en lui passant un `BootInfo`. Toute la logique (lecture ELF, régions mémoire, tables de pages, UART) vit dans des crates `no_std` sans `unsafe`, testées sur l'hôte ; le chargeur et le noyau n'en sont que l'assemblage. `xtask` construit, lance QEMU et vérifie la sortie série.

**Technologies :** Rust 1.96.0 stable, cibles `x86_64-unknown-uefi` et `x86_64-unknown-none`, crate `uefi` (chargeur seulement), QEMU `q35` + OVMF, GitHub Actions.

**Conception :** `docs/design/2026-12-07-silex-os-design.md` (sections 4.6, 4.7, 4.8, 6.2 jalon 1.1, 6.3, 7).

## Contraintes générales

- Rust stable `1.96.0` figé dans `rust-toolchain.toml`. Aucune fonctionnalité nightly. Seule exception : Miri, sur un nightly figé, lancé par `cargo xtask check`.
- Le noyau n'a **aucune** dépendance tierce. Le chargeur n'a que `uefi`. `xtask` n'a aucune dépendance tierce. Toute dépendance tierce est listée dans `docs/dependencies.md` avec sa raison.
- `#![forbid(unsafe_code)]` dans `basalte-elf`, `basalte-boot-info`, `basalte-paging`, `basalte-uart16550`, `xtask`. Ailleurs : chaque bloc `unsafe` porte `// SAFETY:` ; lints `unsafe_op_in_unsafe_fn = "deny"` et `clippy::undocumented_unsafe_blocks = "deny"` au niveau de l'espace de travail.
- Pages jamais à la fois inscriptibles et exécutables. NX actif avant d'entrer dans le noyau.
- Aucun C ni C++. Pas de BIOS, PIC, PIT, VGA texte, PS/2.
- Code (identifiants) en anglais ; commentaires, documentation et messages de commit en français.
- Un commit = une version SemVer dans `[workspace.package] version` + une entrée en tête de `CHANGELOG.md` au format `## X.Y.Z — AAAA-MM-JJ · « titre »`. `git add` ciblé, jamais `-A`.
- Versions : tâches 1 à 10 → `0.0.4` à `0.0.13`, une par tâche, commits locaux ; tâche 11 → `0.1.0`, seule version poussée, taguée et publiée. Règle générale : jalon 1.N = version 0.N.0. Amendé en 0.0.88 : la correspondance tâche → version est caduque. Chaque commit ayant été une version, corrections de relecture comprises, les tâches 1 à 11 ont occupé les versions 0.0.4 à 0.0.x qui précèdent la 0.1.0 (détail dans `CHANGELOG.md`) ; seule la 0.1.0 est étiquetée et publiée. La règle jalon 1.N = version 0.N.0 tient.
- Patrons (spec §7) : types enveloppes pour adresses, inversion de dépendance par traits pour tout accès matériel, cœur fonctionnel / bord impératif, erreurs typées (une énumération par crate), constructeur pour la commande QEMU.
- Avant chaque commit : `cargo xtask check` passe.

## Points de relecture

1. **`kernel.elf` corrompu ou tronqué** — le chargeur affiche `boot: error: …` et ne saute pas. Tests : tâche 2 (erreurs typées), tâche 8 (scénario `corrupt-kernel`).
2. **Panique du noyau** — le message sort sur le port série et QEMU s'arrête tout de suite en échec, sans attendre le délai. Test : tâche 8 (scénario `panic`).
3. **QEMU bloqué sans sortie** — le banc tue QEMU au délai et le dit clairement. Test : tâche 6 (`run_with_timeout_kills_a_hung_process`).
4. **Firmware OVMF introuvable** — erreur qui nomme les chemins essayés et la variable `BASALTE_OVMF_CODE`. Test : tâche 6 (`locate_ovmf_reports_searched_paths`).
5. **Entrée de démarrage UEFI mal formée ou autre système qui refuse de démarrer** — l'entrée est ignorée, ou l'erreur est affichée et on revient au menu ; Silex reste toujours démarrable. Tests : tâche 9 (erreurs typées de `parse_load_option`), tâche 10.
6. **Segment inscriptible et exécutable** — refusé à la projection. Test : tâche 4 (`map_rejects_writable_executable`).

---

## Structure des fichiers

```
Cargo.toml                    espace de travail, version, lints
rust-toolchain.toml           1.96.0 + cibles + rustfmt, clippy
.cargo/config.toml            alias xtask ; relocation-model=static pour x86_64-unknown-none
lib/elf/                      basalte-elf : lecture d'un ELF64 exécutable
lib/boot-info/                basalte-boot-info : contrat chargeur → noyau, constantes d'adresses
lib/paging/                   basalte-paging : adresses typées, construction de tables de pages
lib/uart16550/                basalte-uart16550 : pilote UART générique sur un trait d'E/S
kernel/                       basalte-kernel : entrée, E/S ports, panique, script d'édition de liens
boot/                         basalte-boot : application UEFI
xtask/                        build, run, test, check, dist
.github/workflows/ci.yml      CI
docs/dependencies.md          dépendances tierces et leur raison
```

`default-members` = les quatre crates `lib/*` et `xtask` : `cargo test` à la racine ne compile que ce qui tourne sur l'hôte. `basalte-kernel` et `basalte-boot` ne se compilent que par `xtask`, avec leur cible.

---

### Tâche 1 : espace de travail et `cargo xtask check`

**Fichiers :**
- Créer : `Cargo.toml`, `rust-toolchain.toml`, `.cargo/config.toml`, `xtask/Cargo.toml`, `xtask/src/main.rs`, `xtask/src/check.rs`, `docs/dependencies.md`
- Modifier : `CHANGELOG.md`, `.gitignore`

**Interfaces :**
- Fournit : commande `cargo xtask <build|run|test|check|dist>` (seul `check` existe ici ; les autres renvoient « commande inconnue » jusqu'à la tâche 6). `check::steps() -> Vec<Step>` où `Step { name: &'static str, program: &'static str, args: Vec<String> }`. Constante `check::MIRI_TOOLCHAIN: &str`.

- [x] **Étape 1 : test qui échoue** dans `xtask/src/check.rs`

```rust
#[test]
fn check_runs_fmt_clippy_tests_then_miri_in_order() {
    let names: Vec<_> = steps().iter().map(|s| s.name).collect();
    assert_eq!(names, ["fmt", "clippy-host", "test-host", "miri"]);
}

#[test]
fn miri_is_the_only_step_using_nightly() {
    for s in steps() {
        let nightly = s.args.iter().any(|a| a.starts_with("+nightly"));
        assert_eq!(nightly, s.name == "miri");
    }
}
```

- [x] **Étape 2 :** `cargo test -p xtask` → échec de compilation (`steps` absent).
- [x] **Étape 3 : implémenter.** `Cargo.toml` : `[workspace] resolver = "3"`, `members = ["xtask"]`, `default-members = ["xtask"]`, `[workspace.package] version = "0.0.4"`, `edition = "2024"`, `license = "MIT OR Apache-2.0"`, `[workspace.lints]` selon les contraintes globales. `rust-toolchain.toml` : `channel = "1.96.0"`, `components = ["rustfmt", "clippy"]`, `targets = ["x86_64-unknown-none", "x86_64-unknown-uefi"]`. `.cargo/config.toml` : `[alias] xtask = "run -p xtask --"`. Étapes : `cargo fmt --all --check` ; `cargo clippy --workspace --all-targets -- -D warnings` (membres par défaut) ; `cargo test` ; `cargo +<MIRI_TOOLCHAIN> miri test` sur les crates `lib/*` (liste vide pour l'instant → étape sautée si aucune crate). `MIRI_TOOLCHAIN` = le nightly daté le plus récent qui fournit le composant `miri` ; l'installer avec `rustup toolchain install <date> --component miri` et noter la date dans `docs/dependencies.md`. `main` exécute chaque étape, s'arrête à la première qui échoue, sort avec un code non nul. Amendé en 0.0.54 : chaque appel de cargo lancé par `xtask` qui compile (étapes de `check` sauf `fmt`, constructions des binaires) passe `--locked` et `--target-dir <racine>/target` ; une construction avec fonctionnalités écrit dans `target/variants/<fonctionnalités>` ; `dist` compile ses binaires sans fonctionnalité juste avant d'archiver et vérifie l'ESP qu'il archive. Amendé en 0.0.57 : étape `docs` après `test-host` (`cargo xtask docs` : version de chaque page du manuel, liens internes résolus, aucune ressource externe ; sautée sans `docs/manual/`) et commande `cargo xtask bump <X.Y.Z>` (version du `Cargo.toml` racine, des pages du manuel et de la ligne d'état du README ; refus d'une version non supérieure).
- [x] **Étape 4 :** `cargo xtask check` → les quatre étapes passent.
- [x] **Étape 5 : commit** (version patch suivante) — « Espace de travail Cargo et commande de vérification ».

---

### Tâche 2 : `basalte-elf`

**Fichiers :**
- Créer : `lib/elf/Cargo.toml`, `lib/elf/src/lib.rs`, `lib/elf/src/tests.rs`
- Modifier : `Cargo.toml` (membres), `xtask/src/check.rs` (crate ajoutée à Miri), `CHANGELOG.md`

**Interfaces :**
- Fournit :

```rust
pub struct ElfFile<'a> { /* privé */ }
impl<'a> ElfFile<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, ElfError>;
    pub fn entry(&self) -> u64;
    pub fn segments(&self) -> impl Iterator<Item = Segment<'a>> + '_; // PT_LOAD uniquement
}
pub struct Segment<'a> { pub virt_addr: u64, pub mem_size: u64, pub data: &'a [u8], pub flags: SegmentFlags }
pub struct SegmentFlags { pub read: bool, pub write: bool, pub execute: bool }
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ElfError { TooShort, BadMagic, Not64Bit, NotLittleEndian, NotX86_64, NotExecutable,
                    SegmentOutOfBounds, FileSizeExceedsMemSize, MisalignedSegment }
```

`NotExecutable` : tout type autre que `ET_EXEC`. `MisalignedSegment` : `virt_addr` non multiple de 4096. `ElfError` implémente `Display` avec un texte anglais court (ex. `bad ELF magic`), réutilisé tel quel par le chargeur.

- [x] **Étape 1 : tests qui échouent.** Un utilitaire de test `fn elf(segments: &[TestSegment]) -> Vec<u8>` fabrique un ELF64 minimal. Tests, un par variante d'erreur plus le cas nominal :

```rust
#[test] fn parses_entry_and_load_segments() {
    let bytes = elf(&[seg(0xFFFF_FFFF_8000_0000, b"code", 0x1000, R | X),
                      seg(0xFFFF_FFFF_8000_1000, b"da", 0x2000, R | W)]);
    let f = ElfFile::parse(&bytes).unwrap();
    assert_eq!(f.entry(), 0xFFFF_FFFF_8000_0000);
    let s: Vec<_> = f.segments().collect();
    assert_eq!(s.len(), 2);
    assert_eq!((s[1].data, s[1].mem_size, s[1].flags.write), (&b"da"[..], 0x2000, true));
}
#[test] fn empty_input_is_too_short()      { assert_eq!(ElfFile::parse(&[]).err(), Some(ElfError::TooShort)); }
#[test] fn rejects_bad_magic()             { /* octet 0 modifié → BadMagic */ }
#[test] fn rejects_32_bit()                { /* EI_CLASS = 1 → Not64Bit */ }
#[test] fn rejects_big_endian()            { /* EI_DATA = 2 → NotLittleEndian */ }
#[test] fn rejects_other_machine()         { /* e_machine = 0xB7 → NotX86_64 */ }
#[test] fn rejects_shared_object()         { /* e_type = ET_DYN → NotExecutable */ }
#[test] fn rejects_segment_past_end()      { /* p_offset + p_filesz > len → SegmentOutOfBounds */ }
#[test] fn rejects_filesz_above_memsz()    { /* → FileSizeExceedsMemSize */ }
#[test] fn rejects_unaligned_segment()     { /* p_vaddr = 0x…0010 → MisalignedSegment */ }
#[test] fn truncated_program_header_table_is_too_short() { /* e_phoff au-delà de la fin */ }
#[test] fn ignores_non_load_segments()     { /* un PT_NOTE → 0 segment renvoyé */ }
```

- [x] **Étape 2 :** `cargo test -p basalte-elf` → échec.
- [x] **Étape 3 : implémenter.** `#![no_std]`, `#![forbid(unsafe_code)]`. Lecture par `u64::from_le_bytes` sur des tranches vérifiées ; toute arithmétique d'offset en `checked_add`. Aucune indexation pouvant paniquer.
- [x] **Étape 4 :** `cargo test -p basalte-elf` → 12 tests passent ; `cargo xtask check` passe (Miri inclus).
- [x] **Étape 5 : commit** (version patch suivante) — « Lecture des exécutables ELF64 ».

---

### Tâche 3 : `basalte-boot-info`

**Fichiers :**
- Créer : `lib/boot-info/Cargo.toml`, `lib/boot-info/src/lib.rs`
- Modifier : `Cargo.toml`, `xtask/src/check.rs`, `CHANGELOG.md`

**Interfaces :**
- Fournit :

```rust
pub const BOOT_INFO_MAGIC: u64 = 0x5349_4C45_585F_4249;       // "SILEX_BI"
pub const BOOT_INFO_VERSION: u32 = 1;
pub const KERNEL_BASE: u64 = 0xFFFF_FFFF_8000_0000;
pub const PHYS_OFFSET: u64 = 0xFFFF_8000_0000_0000;
pub const KERNEL_STACK_TOP: u64 = 0xFFFF_FFFF_C000_0000;
pub const KERNEL_STACK_PAGES: u64 = 16;                        // 64 Kio, page de garde en dessous
pub const PAGE_SIZE: u64 = 4096;

#[repr(C)] pub struct BootInfo {
    pub magic: u64, pub version: u32, pub phys_offset: u64,
    pub regions_ptr: *const MemoryRegion, pub regions_len: u64,   // adresse dans la projection physique
    pub framebuffer: FramebufferInfo, pub rsdp: u64,              // adresses physiques ; 0 = absent
}
impl BootInfo { pub fn is_valid(&self) -> bool; }                 // magic et version
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRegion { pub start: u64, pub page_count: u64, pub kind: MemoryKind }
#[repr(u32)] #[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryKind { Usable = 0, Reserved = 1, AcpiReclaimable = 2, AcpiNvs = 3, Loader = 4, Kernel = 5 }
#[repr(C)] pub struct FramebufferInfo { pub addr: u64, pub width: u32, pub height: u32, pub stride: u32, pub format: PixelFormat }
#[repr(u32)] pub enum PixelFormat { Rgb = 0, Bgr = 1 }

pub fn usable_bytes(regions: &[MemoryRegion]) -> u64;
/// Trie par adresse, fusionne les voisines de même nature, renvoie la nouvelle longueur.
pub fn normalize(regions: &mut [MemoryRegion]) -> usize;
pub fn highest_address(regions: &[MemoryRegion]) -> u64;         // fin de la région la plus haute
```

`Loader` = tout ce que le chargeur a alloué et dont le noyau a encore besoin (tables de pages, `BootInfo`, régions) ; `Kernel` = segments et pile du noyau.

Amendé en 0.0.24 (`truncated`, `BOOT_INFO_VERSION` 2), 0.0.32 (`truncated: bool` devient `flags: u32`, bit 0 `BOOT_INFO_TRUNCATED` lu par `is_truncated`, au décalage 12 ; `BOOT_INFO_VERSION` 3 ; `BootInfo::is_valid` remplacée par la fonction pure `is_valid_header(magic, version)`, que le noyau applique à deux lectures brutes avant toute référence) et 0.0.50 (`highest_address`, sans appelant, retirée avec son test `highest_address_is_end_of_last_region`) ; l'interface et les tests ci-dessus sont, sur ces points, caducs.

- [x] **Étape 1 : tests qui échouent**

```rust
#[test] fn usable_bytes_counts_only_usable() {
    let r = [region(0, 16, Usable), region(0x10000, 4, Reserved), region(0x14000, 240, Usable)];
    assert_eq!(usable_bytes(&r), 256 * 4096);
}
#[test] fn normalize_sorts_and_merges_adjacent_same_kind() {
    let mut r = [region(0x3000, 1, Usable), region(0x0, 1, Usable), region(0x1000, 2, Usable), region(0x4000, 1, Reserved)];
    let n = normalize(&mut r);
    assert_eq!(&r[..n], &[region(0x0, 4, Usable), region(0x4000, 1, Reserved)]);
}
#[test] fn normalize_keeps_a_gap_unmerged()          { /* 0x0+1 page et 0x2000+1 page → 2 régions */ }
#[test] fn normalize_of_empty_is_zero()              { assert_eq!(normalize(&mut []), 0); }
#[test] fn highest_address_is_end_of_last_region()   { /* → start + page_count * 4096 */ }
#[test] fn is_valid_rejects_wrong_magic_and_version(){ /* deux cas */ }
#[test] fn layout_is_stable() { assert_eq!(core::mem::size_of::<MemoryRegion>(), 24); }
```

- [x] **Étape 2 :** `cargo test -p basalte-boot-info` → échec.
- [x] **Étape 3 : implémenter.** `#![no_std]`, `#![forbid(unsafe_code)]`. `normalize` : `sort_unstable_by_key` puis fusion en place.
- [x] **Étape 4 :** tests et `cargo xtask check` passent.
- [x] **Étape 5 : commit** (version patch suivante) — « Contrat de démarrage entre chargeur et noyau ».

---

### Tâche 4 : `basalte-paging`

**Fichiers :**
- Créer : `lib/paging/Cargo.toml`, `lib/paging/src/lib.rs`, `lib/paging/src/addr.rs`, `lib/paging/src/mapper.rs`, `lib/paging/src/tests.rs`
- Modifier : `Cargo.toml`, `xtask/src/check.rs`, `CHANGELOG.md`

**Interfaces :**
- Fournit :

```rust
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)] pub struct PhysAddr(u64);
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)] pub struct VirtAddr(u64);
impl PhysAddr { pub const fn new(a: u64) -> Self; pub const fn as_u64(self) -> u64; }
impl VirtAddr { pub fn new(a: u64) -> Result<Self, NonCanonical>; pub const fn as_u64(self) -> u64; }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PageFlags { pub writable: bool, pub executable: bool, pub user: bool, pub global: bool }
#[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum PageSize { Size4K, Size2M }
impl PageSize { pub const fn bytes(self) -> u64; }

pub type Table = [u64; 512];
pub trait FrameAllocator { fn allocate_frame(&mut self) -> Option<PhysAddr>; }   // une trame de 4 Kio
pub trait TableAccess   { fn table(&mut self, frame: PhysAddr) -> &mut Table; }

pub struct Mapper<'a, A: FrameAllocator, T: TableAccess> { /* root, alloc, access */ }
impl<'a, A: FrameAllocator, T: TableAccess> Mapper<'a, A, T> {
    pub fn new(root: PhysAddr, alloc: &'a mut A, access: &'a mut T) -> Self;
    pub fn map(&mut self, virt: VirtAddr, phys: PhysAddr, size: PageSize, flags: PageFlags) -> Result<(), MapError>;
    pub fn map_range(&mut self, virt: VirtAddr, phys: PhysAddr, len: u64, size: PageSize, flags: PageFlags) -> Result<(), MapError>;
    pub fn translate(&mut self, virt: VirtAddr) -> Option<(PhysAddr, PageFlags)>;
}
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum MapError { OutOfFrames, AlreadyMapped, Misaligned, WritableExecutable }
```

Le `Mapper` met à zéro chaque table intermédiaire qu'il alloue. Les entrées intermédiaires sont présentes + inscriptibles (+ utilisateur si `flags.user`) ; les restrictions vivent sur la feuille. `executable == false` pose le bit NX (bit 63). `map_range` exige `len` multiple de la taille de page.

- [x] **Étape 1 : tests qui échouent.** Double de test : `Arena { tables: Vec<Table>, next: usize }` qui implémente les deux traits (trame n ↔ adresse `n * 4096`).

```rust
#[test] fn virt_addr_rejects_non_canonical() { assert!(VirtAddr::new(0x0000_8000_0000_0000).is_err()); }
#[test] fn map_4k_then_translate_returns_same_frame_and_flags() { /* 0xFFFF_FFFF_8000_0000 → 0x20_0000, RX */ }
#[test] fn translate_adds_the_offset_within_the_page()  { /* virt + 0x123 → phys + 0x123 */ }
#[test] fn map_2m_uses_three_levels_only()              { /* exactement 2 tables intermédiaires allouées */ }
#[test] fn non_executable_sets_bit_63()                 { /* lire la feuille brute */ }
#[test] fn map_rejects_writable_executable()            { /* → Err(WritableExecutable), aucune trame consommée */ }
#[test] fn map_rejects_misaligned_addresses()           { /* virt ou phys non aligné sur size → Misaligned */ }
#[test] fn map_twice_is_already_mapped()                { /* → AlreadyMapped */ }
#[test] fn map_reports_out_of_frames()                  { /* arène à 1 trame → OutOfFrames */ }
#[test] fn map_range_covers_every_page()                { /* 3 pages de 2M, translate sur chacune */ }
#[test] fn translate_of_unmapped_is_none()              { }
```

(`map_2m_uses_three_levels_only` : après une projection 2M dans une arène neuve, exactement 2 tables intermédiaires ont été allouées — PDPT et PD.)

- [x] **Étape 2 :** `cargo test -p basalte-paging` → échec.
- [x] **Étape 3 : implémenter.** `#![no_std]`, `#![forbid(unsafe_code)]`.
- [x] **Étape 4 :** tests et `cargo xtask check` passent.
- [x] **Étape 5 : commit** (version patch suivante) — « Adresses typées et construction des tables de pages ».

---

### Tâche 5 : `basalte-uart16550`

**Fichiers :**
- Créer : `lib/uart16550/Cargo.toml`, `lib/uart16550/src/lib.rs`
- Modifier : `Cargo.toml`, `xtask/src/check.rs`, `CHANGELOG.md`

**Interfaces :**
- Fournit :

```rust
pub trait PortIo { fn read(&mut self, port: u16) -> u8; fn write(&mut self, port: u16, value: u8); }
pub const COM1: u16 = 0x3F8;
pub struct Uart<P: PortIo> { /* io, base */ }
impl<P: PortIo> Uart<P> {
    pub fn new(io: P, base: u16) -> Self;   // 115200 8N1, FIFO activée, interruptions coupées
    pub fn write_byte(&mut self, byte: u8); // attend le bit « émetteur vide » (LSR bit 5)
}
impl<P: PortIo> core::fmt::Write for Uart<P> { /* '\n' émis comme "\r\n" */ }
```

- [x] **Étape 1 : tests qui échouent.** Double `FakePorts { writes: Vec<(u16, u8)>, lsr: VecDeque<u8> }`.

```rust
#[test] fn new_programs_115200_8n1() {
    // écritures attendues, dans l'ordre : IER=0x00, LCR=0x80, DLL=0x01, DLM=0x00, LCR=0x03, FCR=0xC7, MCR=0x03
}
#[test] fn write_byte_waits_until_transmitter_is_empty() { /* lsr = [0x00, 0x00, 0x20] → 3 lectures puis 1 écriture */ }
#[test] fn newline_is_sent_as_crlf() { /* write_str("a\n") → 'a', '\r', '\n' sur le port de données */ }
```

- [x] **Étape 2 :** `cargo test -p basalte-uart16550` → échec.
- [x] **Étape 3 : implémenter.** `#![no_std]`, `#![forbid(unsafe_code)]`.
- [x] **Étape 4 :** tests et `cargo xtask check` passent.
- [x] **Étape 5 : commit** (version patch suivante) — « Pilote UART générique pour la sortie série ».

---

### Tâche 6 : banc de test QEMU dans `xtask`

**Fichiers :**
- Créer : `xtask/src/qemu.rs`, `xtask/src/ovmf.rs`, `xtask/src/runner.rs`, `xtask/src/scenario.rs`, `xtask/src/build.rs`
- Modifier : `xtask/src/main.rs`, `xtask/src/check.rs`, `CHANGELOG.md`

**Interfaces :**
- Utilise : rien des tâches 2 à 5.
- Fournit :

```rust
// ovmf.rs
pub struct Ovmf { pub code: PathBuf, pub vars: PathBuf }
pub fn locate_ovmf(env: &dyn Fn(&str) -> Option<String>, exists: &dyn Fn(&Path) -> bool) -> Result<Ovmf, OvmfNotFound>;
pub struct OvmfNotFound { pub searched: Vec<PathBuf> }   // Display nomme chaque chemin et BASALTE_OVMF_CODE / BASALTE_OVMF_VARS

// qemu.rs — constructeur
pub struct QemuCommand { /* … */ }
impl QemuCommand {
    pub fn new(ovmf_code: &Path, ovmf_vars_copy: &Path, esp_dir: &Path) -> Self;
    pub fn memory_mib(self, mib: u32) -> Self;      // défaut 256 — Amendé en 0.0.53 : retiré, sans appelant ; mémoire fixe `MEMORY_MIB` (256)
    pub fn headless(self, yes: bool) -> Self;       // défaut true
    pub fn kvm(self, yes: bool) -> Self;            // défaut false
    pub fn args(&self) -> Vec<String>;
}

// runner.rs
pub enum RunEnd { Exited(i32), Matched, TimedOut }
pub fn run_with_timeout(cmd: Command, timeout: Duration, done: &mut dyn FnMut(&str) -> bool) -> io::Result<(RunEnd, String)>;

// scenario.rs
pub enum Expect { Contains(String), UsableMib { min: u64, max: u64 } }
pub struct Scenario { pub name: &'static str, pub kernel_features: &'static [&'static str],
                      pub corrupt_kernel: bool, pub expects: Vec<Expect>, pub exit_code: Option<i32> }
pub fn check_output(output: &str, expects: &[Expect]) -> Result<(), String>;   // attentes satisfaites dans l'ordre, ligne par ligne
pub fn scenarios(version: &str) -> Vec<Scenario>;
pub const EXIT_SUCCESS: i32 = 33;   // écriture de 0x10 sur isa-debug-exit
pub const EXIT_FAILURE: i32 = 35;   // écriture de 0x11
```

Valeurs fixées :
- Chemins OVMF essayés après les variables d'environnement : `/usr/share/edk2/x64/OVMF_CODE.4m.fd` + `OVMF_VARS.4m.fd` (Arch), `/usr/share/OVMF/OVMF_CODE_4M.fd` + `OVMF_VARS_4M.fd` (Ubuntu).
- Arguments QEMU : `-machine q35`, `-cpu max` (ou `-cpu host -accel kvm`), `-m <mib>M`, deux `-drive if=pflash,format=raw,…` (code en `readonly=on`, copie de vars inscriptible), `-drive format=raw,file=fat:rw:<esp>`, `-serial stdio`, `-device isa-debug-exit,iobase=0xf4,iosize=0x04`, `-no-reboot`, et `-display none` si headless.
- KVM utilisé si `/dev/kvm` est ouvrable en écriture.
- Délai : 60 s, modifiable par `BASALTE_TEST_TIMEOUT` (secondes). Amendé en 0.0.53 : une valeur qui n'est pas un entier supérieur à zéro (`0` compris) est une erreur explicite, jamais remplacée par le défaut.
- ESP : `target/esp/<scénario>/EFI/BOOT/BOOTX64.EFI` et `target/esp/<scénario>/silex/kernel.elf`.
- Scénarios :
  - `boot` : `Contains("silex <version>")`, `UsableMib { min: 128, max: 256 }`, `Contains("boot: ok")`, sortie `Some(33)`.
  - `panic` : feature noyau `selftest-panic` ; `Contains("panic: selftest")` ; sortie `Some(35)`.
  - `corrupt-kernel` : `kernel.elf` remplacé par 64 octets `0xAA` ; `Contains("boot: error: bad ELF magic")` ; sortie `None` (QEMU tué dès que la ligne est vue). Amendé en 0.0.55 : un scénario sans code de sortie attend en dernier la ligne d'OVMF `BdsDxe: failed to start` (le chargeur lui a rendu la main en erreur) et reste lu 2 s (`GRACE`) après ses attentes, puis QEMU est tué ; un texte interdit (`boot: ok` ici) arrête QEMU aussitôt dans tout scénario. `run_with_timeout` reçoit un observateur ligne par ligne (`Watch::{Continue, Stop, StopAfter}`) au lieu de `done`, et `RunEnd` gagne `Stopped`.
- `UsableMib` reconnaît une ligne `memory: <n> MiB usable`.
- Tout scénario échoue si la sortie contient `panic:` sans que le scénario l'attende.
- Commandes : `build` (compile `basalte-boot` et `basalte-kernel` en `--release` avec leur cible, assemble l'ESP), `run` (scénario `boot`, avec fenêtre), `test` (tous les scénarios, headless), `dist` (`target/dist/silex-<version>-esp.tar.gz` de l'ESP `boot`, par la commande `tar`). Amendé en 0.0.56 : l'archive contient aussi `LICENSE-MIT`, `LICENSE-APACHE`, `README.md`, `CHANGELOG.md` et `docs/manual/`, à côté de l'arborescence de l'ESP (assemblée dans `target/dist/esp`, voir l'amendement 0.0.54). `check` gagne trois étapes à la fin : `clippy-kernel`, `clippy-boot` (avec leur `--target`), `qemu-test` ; le test `check_runs_fmt_clippy_tests_then_miri_in_order` de la tâche 1 est mis à jour avec ces sept noms.

- [x] **Étape 1 : tests qui échouent**

```rust
#[test] fn locate_ovmf_prefers_environment() { /* BASALTE_OVMF_CODE et _VARS définies et existantes → renvoyées */ }
#[test] fn locate_ovmf_falls_back_to_known_paths() { /* seul le couple Ubuntu existe → renvoyé */ }
#[test] fn locate_ovmf_reports_searched_paths() {
    let e = locate_ovmf(&|_| None, &|_| false).unwrap_err();
    let msg = e.to_string();
    assert!(msg.contains("/usr/share/edk2/x64/OVMF_CODE.4m.fd") && msg.contains("BASALTE_OVMF_CODE"));
}
#[test] fn qemu_args_are_headless_q35_with_exit_device() {
    let a = QemuCommand::new(p("c"), p("v"), p("esp")).args().join(" ");
    for needle in ["-machine q35", "-m 256M", "-display none", "-serial stdio", "-no-reboot",
                   "isa-debug-exit,iobase=0xf4,iosize=0x04", "file=fat:rw:esp", "readonly=on,file=c"] {
        assert!(a.contains(needle), "{needle}");
    }
}
#[test] fn qemu_window_mode_drops_display_none() { }
#[test] fn qemu_kvm_adds_accel_and_host_cpu() { }
#[test] fn check_output_requires_order() {
    let e = [Expect::Contains("a".into()), Expect::Contains("b".into())];
    assert!(check_output("a\nb\n", &e).is_ok());
    assert!(check_output("b\na\n", &e).is_err());
}
#[test] fn check_output_names_the_missing_expectation() { /* message contient le texte attendu manquant */ }
#[test] fn usable_mib_checks_bounds() { /* "memory: 240 MiB usable" ok ; 64 et 300 refusés ; ligne absente refusée */ }
#[test] fn unexpected_panic_fails() { /* "silex 0.1.0\npanic: x" avec le scénario boot → Err */ }
#[test] fn run_with_timeout_kills_a_hung_process() {
    let (end, _) = run_with_timeout(sleep_60(), Duration::from_millis(200), &mut |_| false).unwrap();
    assert!(matches!(end, RunEnd::TimedOut));   // et le test se termine en moins de 5 s
}
#[test] fn run_with_timeout_stops_when_done_returns_true() { /* `sh -c 'echo hi; sleep 60'` → Matched, sortie "hi" */ }
// Amendé en 0.0.55 : `done` devient un observateur ligne par ligne (`Watch`) ; ce test est
// `run_with_timeout_stops_when_the_watcher_asks_for_it`, complété par `a_stop_kills_the_process_at_once`.
#[test] fn run_with_timeout_reports_exit_code() { /* `sh -c 'exit 33'` → Exited(33) */ }
#[test] fn scenarios_embed_the_version() { /* scenarios("9.9.9")[0] attend "silex 9.9.9" */ }
```

- [x] **Étape 2 :** `cargo test -p xtask` → échec.
- [x] **Étape 3 : implémenter.** `run_with_timeout` : un fil lit la sortie standard ligne à ligne et l'envoie par canal ; la boucle principale appelle `done` avec la sortie cumulée, tue l'enfant au délai ou quand `done` renvoie vrai. Copier `OVMF_VARS` dans `target/ovmf-vars-<scénario>.fd` avant chaque lancement.
- [x] **Étape 4 :** `cargo test -p xtask` passe. `cargo xtask test` **échoue** avec un message clair (les crates `basalte-kernel` / `basalte-boot` n'existent pas encore) : c'est le test d'intégration rouge des tâches 7 et 8. `check` saute `clippy-kernel`, `clippy-boot` et `qemu-test` tant que `kernel/Cargo.toml` et `boot/Cargo.toml` n'existent pas tous deux.
- [x] **Étape 5 : commit** (version patch suivante) — « Banc de test QEMU : construction, lancement, vérification de la sortie série ».

---

### Tâche 7 : `basalte-kernel`

**Fichiers :**
- Créer : `kernel/Cargo.toml`, `kernel/build.rs`, `kernel/linker.ld`, `kernel/src/main.rs`, `kernel/src/port.rs`, `kernel/src/console.rs`, `kernel/src/exit.rs`
- Modifier : `Cargo.toml` (membre, hors `default-members`), `.cargo/config.toml`, `xtask/src/build.rs` (test ELF), `CHANGELOG.md`

**Interfaces :**
- Utilise : `basalte_boot_info::{BootInfo, usable_bytes, KERNEL_BASE}`, `basalte_uart16550::{Uart, PortIo, COM1}`, `basalte_elf::ElfFile` (dans le test xtask).
- Fournit : `kernel.elf`, `ET_EXEC`, lié à `KERNEL_BASE`, segments alignés sur 4 Kio et séparés par permission (RX texte, R données constantes, RW données + bss). Point d'entrée : `extern "sysv64" fn _start(boot_info: *const BootInfo) -> !`, appelé avec `rsp = KERNEL_STACK_TOP − 8` (adresse de retour nulle empilée, `rsp % 16 == 8` comme après un `call`), interruptions coupées, NX actif. Amendé en 0.0.46 : pointeur brut (signature et version lues par des lectures brutes avant toute référence) et `rsp` du contrat de passage de relais (spec § 6.3) ; le texte initial (« `_start(boot_info: &'static BootInfo)` », « appelé avec `rsp = KERNEL_STACK_TOP` ») est caduc. Feature Cargo `selftest-panic`.

Sortie série exacte du noyau, dans l'ordre (amendé en 0.0.67 : la liste initiale de trois lignes, `silex`, `memory:`, `boot: ok`, est caduque ; voici les lignes qu'écrit le noyau, entre crochets celles qui n'apparaissent que dans un cas particulier, et sur une même ligne séparées par `|` les variantes d'une même ligne ; sept lignes dans un démarrage ordinaire, neuf au plus ; amendé en 0.0.80 : la ligne des alias donne le nombre de pages contrôlées, `paging: physmap aliases checked (<n> pages)`) :

```
silex <CARGO_PKG_VERSION>
memory: <usable_bytes / 1048576> MiB usable
[memory: map truncated]
[memory: unmapped regions reserved]
paging: lower half unmapped
paging: physmap aliases checked (<pages contrôlées>)
paging: physmap excludes non-RAM (0xa0000 unmapped) | paging: physmap non-RAM check skipped (map truncated) | paging: physmap non-RAM check skipped (0xa0000 listed as RAM)
paging: usable regions mapped
boot: ok
```

puis écriture de `0x10` sur le port `0xf4`, puis boucle `hlt` (avec `selftest-lowhalf`, `lowhalf: probing` remplace `boot: ok` et la lecture qui suit finit en triple faute). Si l'adresse reçue n'est pas alignée ou si la structure n'est pas entièrement dans `[PHYS_OFFSET, KERNEL_BASE)` (`is_boot_info_address`) : `panic!("invalid boot info: bad address")` ; si une de ses pages, ou une page du tableau des régions, n'est pas projetée dans les tables actives (`range_is_mapped`, amendé en 0.0.65) : `panic!("invalid boot info: unmapped")` ; si la signature ou la version lues brutes ne sont pas celles attendues (`is_valid_header`) : `panic!("invalid boot info")` ; si le tableau des régions est mal aligné, trop long ou hors de cette moitié (`are_valid_regions`) : `panic!("invalid boot info: bad regions")`. Amendé en 0.0.46 ; le texte initial (« si `boot_info.is_valid()` est faux ») est caduc. Avec `selftest-panic` : `panic!("selftest")` juste après la bannière. Gestionnaire de panique : écrit `panic: <message>` (message seul, sans emplacement, puis l'emplacement sur une seconde ligne `  at <fichier>:<ligne>`), écrit `0x11` sur `0xf4`, boucle `hlt`.

- [x] **Étape 1 : test qui échoue** dans `xtask/src/build.rs`. Créer d'abord `kernel/Cargo.toml` et un `main.rs` réduit à `#![no_std] #![no_main]` + un gestionnaire de panique vide, pour que le test compile et échoue sur ses assertions.

```rust
#[test] fn kernel_elf_is_well_formed() {
    let bytes = build_kernel(&[]).unwrap();                    // renvoie le contenu de kernel.elf
    let elf = basalte_elf::ElfFile::parse(&bytes).unwrap();      // donc ET_EXEC, x86_64
    assert!(elf.entry() >= basalte_boot_info::KERNEL_BASE);
    let segs: Vec<_> = elf.segments().collect();
    assert!(segs.len() >= 2);
    assert!(segs.iter().all(|s| s.virt_addr >= basalte_boot_info::KERNEL_BASE));
    assert!(segs.iter().all(|s| !(s.flags.write && s.flags.execute)));
}
```

- [x] **Étape 2 :** `cargo test -p xtask kernel_elf` → échec.
- [x] **Étape 3 : implémenter.** `#![no_std]`, `#![no_main]`. `.cargo/config.toml` : `[target.x86_64-unknown-none] rustflags = ["-C", "relocation-model=static"]`. `build.rs` : `cargo:rustc-link-arg=-T<chemin absolu de linker.ld>` et `cargo:rerun-if-changed=linker.ld`. `linker.ld` : `ENTRY(_start)`, base `0xFFFFFFFF80000000`, trois `PHDRS` (text RX, rodata R, data RW), `ALIGN(4096)` entre sections. `port.rs` : `struct X86Ports` qui implémente `PortIo` par `in`/`out` en `asm!` — seul `unsafe` de la crate avec `exit.rs`. `console.rs` : UART global derrière un verrou tournant minimal maison, macro `println!`.
- [x] **Étape 4 :** `cargo test -p xtask kernel_elf` passe ; `cargo clippy -p basalte-kernel --target x86_64-unknown-none -- -D warnings` passe.
- [x] **Étape 5 : commit** (version patch suivante) — « Noyau minimal : bannière, mémoire utilisable, arrêt propre ».

---

### Tâche 8 : `basalte-boot` (chargeur UEFI)

**Fichiers :**
- Créer : `boot/Cargo.toml`, `boot/src/main.rs`, `boot/src/load.rs`, `boot/src/memory.rs`, `boot/src/handoff.rs`
- Modifier : `Cargo.toml`, `docs/dependencies.md`, `CHANGELOG.md`

**Interfaces :**
- Utilise : `basalte_elf::{ElfFile, ElfError}`, `basalte_paging::{Mapper, FrameAllocator, TableAccess, PageFlags, PageSize, PhysAddr, VirtAddr}`, tout `basalte_boot_info`, le contrat d'entrée du noyau (tâche 7), les scénarios (tâche 6).
- Fournit : `BOOTX64.EFI`.

Séquence, dans l'ordre :

1. Lire `\silex\kernel.elf` sur le volume d'où le chargeur a démarré.
2. `ElfFile::parse`. En cas d'erreur : afficher `boot: error: <Display de l'erreur>` sur la console UEFI et renvoyer `Status::LOAD_ERROR`. Même traitement, avec un texte propre, pour : fichier absent (`kernel not found`), mémoire insuffisante (`out of memory`), projection refusée (`cannot map kernel`).
3. Pour chaque segment : allouer des pages (type mémoire UEFI personnalisé réservé au noyau), copier `data`, mettre à zéro le reste jusqu'à `mem_size`.
4. Créer une table racine neuve. Recopier telles quelles ses entrées 0 à 255 depuis la table racine du firmware (le chargeur reste ainsi projeté après le changement de `CR3` ; le noyau retire cette moitié basse dès son entrée — décidé en 0.0.20, voir spec §6.3). Puis, avec `Mapper` :
   - segments du noyau, pages de 4 Kio, permissions du segment (`executable = flags.execute`, `writable = flags.write`), `global` ;
   - pile : `KERNEL_STACK_PAGES` pages RW non exécutables se terminant à `KERNEL_STACK_TOP` ; la page juste en dessous reste non projetée ;
   - la mémoire vive, et elle seule (régions `Usable`, `Loader`, `Kernel`, `AcpiReclaimable`, `AcpiNvs` de la carte relevée après l'allocation du noyau), parcourue jusqu'à la fin de la plus haute de ces régions arrondie à 2 Mio (`physmap_end` ; aucune mémoire vive → `cannot map kernel: no usable memory`), à `PHYS_OFFSET`, non exécutable : un bloc de 2 Mio sans mémoire vive n'est pas projeté, un bloc entièrement vif sans trame du noyau est une page de 2 Mio RW, tout autre bloc est découpé en pages de 4 Kio posées pour ses seules trames vives, une trame du noyau n'y étant inscriptible que si son segment l'est (`physmap_page`). Amendé en 0.0.19 (droits), 0.0.22 (fin à la plus haute région de mémoire vive), 0.0.45 (trous non projetés, même sous cette fin) et 0.0.72 (bornée à `PHYSMAP_LIMIT` = `KERNEL_BASE − PHYS_OFFSET`, la mémoire vive au-delà transmise `Reserved` ; seuls les blocs qui contiennent de la mémoire vive sont parcourus, `physmap_end` retiré) ; le texte initial (« de 0 à `highest_address`, pages de 2 Mio, RW ») est caduc.
5. Relever le tampon d'affichage (GOP) et l'adresse RSDP (table de configuration ACPI 2.0). Absents → champs à 0.
6. Allouer la place du `BootInfo` et d'un tableau de régions (nombre d'entrées de la carte UEFI + 32 : `region_capacity`, marge portée de 8 à 32 en 0.0.22), **avant** de quitter les services de démarrage.
7. Quitter les services de démarrage. Convertir la carte UEFI : `CONVENTIONAL`, `BOOT_SERVICES_CODE`, `BOOT_SERVICES_DATA`, `LOADER_CODE` → `Usable` ; `LOADER_DATA` → `Loader` ; type personnalisé du noyau → `Kernel` ; `ACPI_RECLAIM` → `AcpiReclaimable` ; `ACPI_NON_VOLATILE` → `AcpiNvs` ; tout le reste → `Reserved`. Puis `normalize`.
8. Activer `EFER.NXE` et `CR0.WP`, charger `CR3`, placer `rsp = KERNEL_STACK_TOP` puis empiler une adresse de retour nulle (le noyau démarre donc avec `rsp = KERNEL_STACK_TOP − 8`, `rsp % 16 == 8` comme après un `call`), `rdi =` adresse du `BootInfo` dans la projection physique, sauter à `entry`. Un seul bloc `asm!`, dans `handoff.rs`.

`FrameAllocator` du chargeur : pages UEFI de type `LOADER_DATA`. `TableAccess` du chargeur : identité (UEFI projette la mémoire à l'identique) — c'est là que vit l'`unsafe`, commenté.

- [x] **Étape 1 : le test rouge existe déjà** — `cargo xtask test` (tâche 6) échoue sur les trois scénarios.
- [x] **Étape 2 :** le constater : `cargo xtask test` → `boot`, `panic`, `corrupt-kernel` en échec.
- [x] **Étape 3 : implémenter** la séquence ci-dessus avec la dernière version stable de la crate `uefi`. L'inscrire dans `docs/dependencies.md` (version, raison : interface UEFI du chargeur, absente du système une fois le noyau lancé).
- [x] **Étape 4 :** `cargo xtask test` → trois scénarios réussis, deux fois de suite. `cargo xtask check` → sept étapes réussies (amendé en 0.0.88 : sept à cette tâche ; `check` en compte neuf aujourd'hui, avec `clippy-testos` et `docs`, listées dans la référence du manuel ; et `cargo xtask test` vingt-trois scénarios, plus un lent). `cargo xtask run` → la fenêtre QEMU s'ouvre, le terminal montre les lignes du noyau (amendé en 0.0.77 : sept dans un démarrage ordinaire, voir la sortie série exacte de la tâche 7 ; « les trois lignes » du texte initial est caduc).
- [x] **Étape 5 : commit** (version patch suivante) — « Chargeur UEFI : chargement du noyau, tables de pages, passage de relais ».

---

### Tâche 9 : `basalte-bootmenu` (logique du menu de démarrage)

**Fichiers :**
- Créer : `lib/bootmenu/Cargo.toml`, `lib/bootmenu/src/lib.rs`, `lib/bootmenu/src/load_option.rs`, `lib/bootmenu/src/menu.rs`
- Modifier : `Cargo.toml`, `xtask/src/check.rs`, `CHANGELOG.md`

**Interfaces :**
- Fournit :

```rust
// load_option.rs — structure EFI_LOAD_OPTION de la spécification UEFI
pub struct LoadOption<'a> { pub active: bool, pub hidden: bool,
                            pub description: &'a [u8],   // UTF-16LE, sans le zéro final
                            pub device_path: &'a [u8], pub optional_data: &'a [u8] }
pub fn parse_load_option(bytes: &[u8]) -> Result<LoadOption<'_>, LoadOptionError>;
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum LoadOptionError { TooShort, UnterminatedDescription, DevicePathOutOfBounds, MalformedDevicePath }
/// Chemin (UTF-16LE) du dernier nœud « Media / File Path » (type 0x04, sous-type 0x04), s'il existe.
pub fn file_path_of(device_path: &[u8]) -> Option<&[u8]>;
/// Active, non cachée, désigne un fichier, et ce fichier n'est pas `own_file_path` (comparaison ASCII insensible à la casse).
pub fn is_bootable_entry(option: &LoadOption<'_>, own_file_path: &[u8]) -> bool;
// Amendé en 0.0.27 : `is_bootable_entry(option, own: &OwnImage)`, `OwnImage` portant le chemin
// du chargeur et le nœud « Hard Drive » de sa partition (voir plus bas, « Reconnaissance du chargeur »).
/// Copie la description en ASCII (tout autre caractère → '?'), renvoie la longueur écrite.
pub fn description_to_ascii(description: &[u8], out: &mut [u8]) -> usize;

// menu.rs
pub const TICK_MS: u64 = 100;
pub const MENU_TIMEOUT_TICKS: u32 = 30;        // 3 s
pub const MAX_ENTRIES: usize = 9;              // une touche chiffre par entrée
#[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum Key { Up, Down, Enter, Digit(u8), Other }
#[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum Event { Key(Key), Tick }
#[derive(Clone, Copy, PartialEq, Eq, Debug)] pub enum Outcome { Pending, Boot(usize) }
pub struct Menu { /* privé */ }
impl Menu {
    pub fn new(entries: usize, timeout_ticks: u32) -> Self;   // entrée 0 = Silex, sélectionnée
    pub fn selected(&self) -> usize;
    pub fn seconds_left(&self) -> Option<u32>;                // None une fois le compte à rebours arrêté
    pub fn handle(&mut self, event: Event) -> Outcome;
}
```

Règles du menu : toute touche arrête le compte à rebours ; `Enter` → `Boot(selected)` ; `Digit(d)` avec `1 <= d <= entries` → `Boot(d - 1)`, sinon ignoré ; `Up` / `Down` déplacent la sélection sans dépasser les bornes ; `Tick` décrémente et, arrivé à zéro, → `Boot(selected)`. Attributs : bit 0 = actif, bit 3 = caché.

- [x] **Étape 1 : tests qui échouent.** Utilitaire de test `fn load_option(attrs: u32, desc: &str, path_nodes: &[Node], data: &[u8]) -> Vec<u8>`.

```rust
#[test] fn parses_description_path_and_optional_data() { }
#[test] fn rejects_truncated_header()            { /* 5 octets → TooShort */ }
#[test] fn rejects_unterminated_description()    { /* → UnterminatedDescription */ }
#[test] fn rejects_path_longer_than_buffer()     { /* FilePathListLength trop grand → DevicePathOutOfBounds */ }
#[test] fn rejects_node_with_length_below_4()    { /* → MalformedDevicePath */ }
#[test] fn file_path_of_finds_the_file_node()    { /* HD(...) + File("\EFI\Microsoft\Boot\bootmgfw.efi") */ }
#[test] fn file_path_of_is_none_for_firmware_volume_or_bare_disk() { }
#[test] fn bootable_requires_active_visible_and_a_file() { /* quatre cas */ }
#[test] fn own_entry_is_filtered_case_insensitively() { /* "\EFI\BOOT\BOOTX64.EFI" vs "\efi\boot\bootx64.efi" */ }
#[test] fn description_to_ascii_replaces_non_ascii() { /* "Ubuntu é" → "Ubuntu ?" */ }
#[test] fn description_to_ascii_truncates_to_buffer() { }

#[test] fn timeout_boots_the_default_entry() {
    let mut m = Menu::new(3, 30);
    for _ in 0..29 { assert_eq!(m.handle(Event::Tick), Outcome::Pending); }
    assert_eq!(m.handle(Event::Tick), Outcome::Boot(0));
}
#[test] fn seconds_left_rounds_up()              { /* 30 ticks → 3 ; après 1 tick → 3 ; après 10 → 2 */ }
#[test] fn any_key_stops_the_countdown()         { /* Key(Other) puis 100 ticks → toujours Pending, seconds_left None */ }
#[test] fn digit_boots_that_entry()              { /* Digit(2) → Boot(1) */ }
#[test] fn digit_out_of_range_is_ignored()       { /* Digit(0) et Digit(4) sur 3 entrées → Pending */ }
#[test] fn arrows_move_within_bounds_then_enter_boots() { }
```

- [x] **Étape 2 :** `cargo test -p basalte-bootmenu` → échec.
- [x] **Étape 3 : implémenter.** `#![no_std]`, `#![forbid(unsafe_code)]`, aucune indexation pouvant paniquer.
- [x] **Étape 4 :** tests et `cargo xtask check` passent.
- [x] **Étape 5 : commit** (version patch suivante) — « Logique du menu de démarrage et lecture des entrées UEFI ».

---

### Tâche 10 : menu de démarrage et lancement des autres systèmes

**Fichiers :**
- Créer : `boot/src/menu.rs`, `boot/src/chainload.rs`, `test/testos/Cargo.toml`, `test/testos/src/main.rs`
- Modifier : `boot/src/main.rs`, `Cargo.toml` (membre `test/testos`, hors `default-members`), `xtask/src/scenario.rs`, `xtask/src/runner.rs`, `xtask/src/build.rs`, `xtask/src/check.rs` (étape `clippy-testos`), `CHANGELOG.md`

**Interfaces :**
- Utilise : tout `basalte_bootmenu` (tâche 9), `run_with_timeout` et `Scenario` (tâche 6).
- Fournit : `Scenario` gagne `register_testos: bool` et `input: Option<&'static str>` ; `run_with_timeout` gagne un paramètre `input: Option<(&str, &str)>` = (texte à attendre dans la sortie, texte à écrire ensuite sur l'entrée standard de QEMU). Amendé en 0.0.24 (`register_testos` devient `testos: Option<Testos>`, `Testos { features, on_esp }` ; `input` devient une liste d'envois `Input`, chacun avec son déclencheur) et 0.0.26 (attente `wait` avant un envoi, champs `slow`, `timeout` et `max_count`) ; voir `xtask/src/scenario.rs` et `xtask/src/runner.rs`.

Comportement du chargeur, avant de charger le noyau :

1. Lire `BootOrder`, puis chaque `Boot####` dans cet ordre. Garder les entrées pour lesquelles `is_bootable_entry` est vrai (`own_file_path` = chemin de l'image du chargeur ; amendé en 0.0.27 : `OwnImage`, chemin et partition du chargeur), au plus `MAX_ENTRIES - 1`. Une entrée illisible ou mal formée est ignorée, jamais fatale.
2. Aucune entrée gardée → continuer directement vers Silex : pas de menu, pas d'attente.
3. Sinon afficher, puis réafficher à chaque changement :

```
Silex boot menu
  1. Silex <version>
  2. <description ASCII de l'entrée>
Booting 1 in 3 s - press a number
```

   La dernière ligne disparaît quand le compte à rebours est arrêté. Boucle : attendre une touche ou `TICK_MS` (événement minuterie UEFI), traduire en `Event`, appeler `Menu::handle`.
4. `Boot(0)` → Silex. `Boot(n)` → `LoadImage` avec le chemin de périphérique de l'entrée, `optional_data` passé comme options de chargement, puis `StartImage`. Si l'un des deux échoue ou si l'image rend la main : afficher `boot: error: cannot start <description>` et revenir au menu, compte à rebours arrêté.

`basalte-testos` : application UEFI de test qui joue « l'autre système ». Si la variable `Boot0100` n'existe pas : elle la crée (description `Silex test OS`, chemin = son propre périphérique + `\EFI\testos\testos.efi`), l'ajoute à la fin de `BootOrder`, écrit `testos: registered`, écrit `0x10` sur le port `0xf4`. Sinon : écrit `testos: started`, écrit `0x10` sur `0xf4`.

Scénarios ajoutés (`register_testos: true` : une première exécution de QEMU avec `testos.efi` en `BOOTX64.EFI` et le même fichier de variables, qui doit afficher `testos: registered` ; puis l'exécution vérifiée, avec le chargeur Silex en `BOOTX64.EFI` et `testos.efi` dans `\EFI\testos\`) :
- `menu-default` : pas d'entrée clavier ; attend `Silex boot menu`, `2. Silex test OS`, `boot: ok` ; sortie `Some(33)`.
- `chainload` : `input = Some("2")` envoyé après `Silex boot menu` ; attend `Silex boot menu`, `2. Silex test OS`, `testos: started` ; sortie `Some(33)` ; la sortie ne doit pas contenir `boot: ok`.

Le scénario `boot` existant gagne une attente négative : la sortie ne contient pas `Silex boot menu` (les entrées par défaut d'OVMF ne désignent pas de fichier et sont filtrées).

- [x] **Étape 1 : tests qui échouent.** Ajouter les deux scénarios et l'attente négative ; tests hôte :

```rust
#[test] fn run_with_timeout_sends_input_after_trigger() { /* `sh -c 'echo ready; read x; echo got $x'`, input ("ready", "2\n") → sortie contient "got 2" */ }
#[test] fn chainload_scenario_forbids_boot_ok() { }
```

- [x] **Étape 2 :** `cargo xtask test` → `menu-default` et `chainload` en échec ; `boot`, `panic`, `corrupt-kernel` toujours réussis.
- [x] **Étape 3 : implémenter.**
- [x] **Étape 4 :** `cargo xtask test` → cinq scénarios réussis, deux fois de suite ; `cargo xtask check` passe.
- [x] **Étape 5 : commit** (version patch suivante) — « Menu de démarrage : Silex lance les autres systèmes connus du firmware ».

---

### Tâche 11 : CI, documentation et publication de la 0.1.0

**Fichiers :**
- Créer : `.github/workflows/ci.yml`
- Modifier : `README.md`, `CHANGELOG.md`, `Cargo.toml` (version `0.1.0`), `docs/dependencies.md`

**Interfaces :**
- Utilise : `cargo xtask check`, `cargo xtask dist`.

- [x] **Étape 1 : CI.** Un job sur `ubuntu-24.04`, déclenché sur `push` et `pull_request` : `apt-get install -y qemu-system-x86 ovmf` ; installation de la chaîne de `rust-toolchain.toml` et du nightly Miri figé ; `cargo xtask check` ; `cargo xtask dist` ; envoi de `target/dist/*.tar.gz` comme artefact. `BASALTE_TEST_TIMEOUT=180` (QEMU sans KVM est lent).
- [x] **Étape 2 : README.** Mettre à jour : état `0.1.0`, ce qui fonctionne (démarrage UEFI, bannière, arrêt), prérequis (Rust par rustup, `qemu-system-x86_64`, OVMF, variables `BASALTE_OVMF_CODE` / `BASALTE_OVMF_VARS`), les cinq commandes `cargo xtask`, la sortie attendue, l'organisation du dépôt, jalon 1.1 marqué fait dans la feuille de route. Relire chaque affirmation contre le comportement réel.
- [x] **Étape 3 : vérifier.** `cargo xtask check` passe depuis la racine sur un arbre propre (`git status` sans fichier non suivi inattendu).
- [x] **Étape 4 : commit** `0.1.0` — « Jalon 1.1 : Silex démarre par UEFI et parle sur le port série ». Entrée CHANGELOG `## 0.1.0 — <date> · « Premier souffle »` qui résume les versions 0.0.4 à 0.0.x qui la précèdent et publie les mesures : nombre de lignes du noyau, durée du scénario `boot`.
- [x] **Étape 5 : publication de la version.** Pousser, attendre la CI verte sur ce commit (si elle échoue : corriger, nouvelle version patch, recommencer), puis tag annoté `v0.1.0` et release GitHub dont les notes sont la section 0.1.0 du CHANGELOG, avec `silex-0.1.0-esp.tar.gz` en pièce jointe.
