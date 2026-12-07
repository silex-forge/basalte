/* Disposition du noyau Silex : moitié haute, trois segments séparés par
 * permission (texte RX, données constantes R, données + bss RW), chacun
 * aligné sur une page de 4 Kio. */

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
        *(.text .text.*)
    } :text

    . = ALIGN(4096);
    .rodata : ALIGN(4096)
    {
        *(.rodata .rodata.*)
    } :rodata

    . = ALIGN(4096);
    .data : ALIGN(4096)
    {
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
    } :data

    /DISCARD/ :
    {
        *(.eh_frame .eh_frame_hdr .comment .note .note.*)
    }
}
