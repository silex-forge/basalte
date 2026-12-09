/* Disposition du noyau Basalte : moitié haute, trois segments séparés par
 * permission (texte RX, données constantes R, données + bss RW), chacun
 * aligné sur une page de 4 Kio.
 *
 * Les symboles `__<partie>_start`/`__<partie>_end` bornent chaque partie :
 * le noyau contrôle à chaque démarrage l'alias de chacune de leurs pages
 * dans la projection physique (`physmap::check_kernel_aliases`).
 *
 * Toute section est nommée ici : `build.rs` passe `--orphan-handling=error`,
 * une section inconnue fait échouer l'édition de liens au lieu de rejoindre
 * un segment en silence. */

ENTRY(_start)

PHDRS
{
    text   PT_LOAD FLAGS(5); /* R + X */
    rodata PT_LOAD FLAGS(4); /* R */
    data   PT_LOAD FLAGS(6); /* R + W */
}

SECTIONS
{
    . = 0xFFFFFFFF80000000;

    .text : ALIGN(4096)
    {
        __text_start = .;
        *(.text .text.*)
        /* Points d'entrée et de sortie du noyau (jalon 1.5), seuls dans
         * leurs pages : ce sont les seules pages de texte projetées dans
         * la vue utilisateur quand les tables du noyau sont isolées. Placés
         * après le reste du texte : la première page du noyau
         * (`KERNEL_BASE`, lue par la sonde de l'`init` de test) n'est pas
         * dans la vue utilisateur (0.4.52). */
        . = ALIGN(4096);
        __entry_text_start = .;
        *(.entry.text .entry.text.*)
        . = ALIGN(4096);
        __entry_text_end = .;
        __text_end = .;
    } :text

    . = ALIGN(4096);
    .rodata : ALIGN(4096)
    {
        __rodata_start = .;
        *(.rodata .rodata.*)
        /* Données constantes qui contiennent des adresses : le noyau est
         * lié en `relocation-model=static` à une adresse fixe (`ET_EXEC`,
         * sans section dynamique), elles sont résolues à l'édition de liens
         * et rien ne les modifie à l'exécution. */
        *(.data.rel.ro .data.rel.ro.*)
        __rodata_end = .;
    } :rodata

    . = ALIGN(4096);
    .data : ALIGN(4096)
    {
        __data_start = .;
        *(.data .data.*)
        /* Table d'adresses globales du `core` précompilé, résolue
         * statiquement ; placée avant `.bss` pour que celle-ci reste en
         * fin de segment, hors du fichier. */
        *(.got .got.*)
    } :data

    .bss : ALIGN(16)
    {
        *(.bss .bss.*)
        *(COMMON)
        __bss_end = .;
    } :data

    /* Sections non chargées que l'éditeur de liens produit (symboles) ou
     * que garde une compilation sans `--strip-debug` (informations de
     * débogage DWARF) : hors de tout segment. */
    .symtab 0 : { *(.symtab) }
    .strtab 0 : { *(.strtab) }
    .shstrtab 0 : { *(.shstrtab) }
    .debug_abbrev 0 : { *(.debug_abbrev) }
    .debug_info 0 : { *(.debug_info) }
    .debug_line 0 : { *(.debug_line) }
    .debug_line_str 0 : { *(.debug_line_str) }
    .debug_str 0 : { *(.debug_str) }
    .debug_str_offsets 0 : { *(.debug_str_offsets) }
    .debug_addr 0 : { *(.debug_addr) }
    .debug_aranges 0 : { *(.debug_aranges) }
    .debug_ranges 0 : { *(.debug_ranges) }
    .debug_rnglists 0 : { *(.debug_rnglists) }
    .debug_loc 0 : { *(.debug_loc) }
    .debug_loclists 0 : { *(.debug_loclists) }
    .debug_frame 0 : { *(.debug_frame) }
    .debug_pubnames 0 : { *(.debug_pubnames) }
    .debug_pubtypes 0 : { *(.debug_pubtypes) }
    .debug_gdb_scripts 0 : { *(.debug_gdb_scripts) }

    /DISCARD/ :
    {
        *(.eh_frame .eh_frame_hdr .comment .note .note.*)
    }
}
