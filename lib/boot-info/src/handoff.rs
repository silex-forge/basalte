//! Écran du passage de relais : la fenêtre du tampon d'image que le
//! chargeur pose dans les tables du noyau, et les jalons — une rangée de
//! pavés de couleur en bas à droite de l'écran, un par étape franchie entre
//! la dernière ligne du chargeur et les premières instructions du noyau.
//! Sur une machine sans port série, le dernier pavé visible dit où le
//! démarrage s'est arrêté.
//!
//! Le chargeur peint les cinq premiers, le noyau les trois suivants, par la
//! fenêtre du chargeur : rien à projeter, donc dès la première instruction.
//! Galet porte la même règle (`galet_gfx::handoff`) ; le scénario
//! `handoff-marks` vérifie que les deux s'accordent.

/// Bit 4 de `BootInfo::flags` (version 11, ajout) : le chargeur a projeté
/// le tampon d'image dans les tables du noyau, à [`SCREEN_WINDOW_BASE`],
/// en pages de 2 Mio inscriptibles et non exécutables qui couvrent
/// `stride × height × 4` octets à partir de `framebuffer.addr`. Sans ce
/// bit (chargeur plus ancien, pas d'écran, tampon hors des adresses du
/// processeur), le noyau ne peint pas de jalon.
pub const BOOT_INFO_SCREEN_MAPPED: u32 = 1 << 4;

/// Adresse virtuelle de la page de 2 Mio qui contient le début du tampon
/// d'image, quand le chargeur l'a projeté : un Gio que le noyau n'emploie
/// pas, sous ses propres fenêtres et hors de la mémoire vive projetée.
pub const SCREEN_WINDOW_BASE: u64 = 0xFFFF_FFFE_8000_0000;

const WINDOW_PAGE: u64 = 2 << 20;
/// Taille de la fenêtre : 512 pages de 2 Mio.
pub const SCREEN_WINDOW_BYTES: u64 = 512 * WINDOW_PAGE;

/// Adresse virtuelle du premier pixel du tampon d'image d'adresse physique
/// `addr` dans la fenêtre du chargeur.
#[must_use]
pub const fn screen_window_address(addr: u64) -> u64 {
    SCREEN_WINDOW_BASE + addr % WINDOW_PAGE
}

/// Places de la rangée : cinq pour le chargeur, trois pour le noyau.
pub const MARK_SLOTS: usize = 8;

/// Dernier jalon du chargeur : tables du noyau chargées.
pub const MARK_KERNEL_TABLES: usize = 4;
/// Premier jalon du noyau : entré, avant toute autre instruction utile.
pub const MARK_KERNEL_ENTERED: usize = 5;
/// Second jalon du noyau : sa GDT, son TSS et son IDT sont chargés, une
/// faute devient une panique décrite.
pub const MARK_KERNEL_TRAPS: usize = 6;
/// Troisième jalon du noyau, en démarrage de diagnostic seulement (il
/// recouvre un coin du texte) : sa console a ouvert l'écran et l'a repeint
/// (les sept premiers pavés sont alors recouverts par le texte du noyau ;
/// celui-ci, peint après, reste seul). Visible sans texte du noyau, il dit
/// que le noyau écrit à l'écran par sa propre fenêtre sans que rien n'y
/// arrive.
pub const MARK_KERNEL_SCREEN: usize = 7;

/// Couleur de chaque jalon, composantes rouge, verte et bleue : blanc
/// (dernière ligne du chargeur écrite), jaune (heure lue), orange
/// (services de démarrage quittés), rouge (contrat écrit), magenta (tables
/// du noyau chargées) ; cyan (noyau entré), vert (tables du noyau en
/// place), bleu (écran ouvert par la console du noyau).
pub const MARK_COLOURS: [(u8, u8, u8); 8] = [
    (0xFF, 0xFF, 0xFF),
    (0xFF, 0xE0, 0x00),
    (0xFF, 0x80, 0x00),
    (0xFF, 0x20, 0x20),
    (0xFF, 0x40, 0xFF),
    (0x00, 0xE0, 0xFF),
    (0x20, 0xE0, 0x20),
    (0x30, 0x60, 0xFF),
];

/// Un pavé : son coin haut gauche, son côté en pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub x: usize,
    pub y: usize,
    pub side: usize,
}

/// Pavé du jalon `step` sur un écran de `width` × `height` pixels : côté
/// d'un trente-deuxième de la hauteur, entre 8 et 64 pixels ; rangée de
/// [`MARK_SLOTS`] places collée au coin bas droit, la place 0 à gauche.
/// `None` si l'écran est trop petit pour la rangée ou si `step` n'a pas
/// de couleur.
#[must_use]
pub fn handoff_mark(width: usize, height: usize, step: usize) -> Option<Mark> {
    let side = (height / 32).clamp(8, 64);
    if step >= MARK_COLOURS.len() || height < side || width < MARK_SLOTS * side {
        return None;
    }
    Some(Mark {
        x: width - (MARK_SLOTS - step) * side,
        y: height - side,
        side,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marks_form_a_row_at_the_bottom_right() {
        let first = handoff_mark(800, 600, 0).unwrap();
        assert_eq!(
            first,
            Mark {
                x: 800 - 8 * 18,
                y: 600 - 18,
                side: 18
            }
        );
        for step in 1..MARK_COLOURS.len() {
            let mark = handoff_mark(800, 600, step).unwrap();
            assert_eq!(mark.x, first.x + step * 18);
            assert_eq!((mark.y, mark.side), (first.y, first.side));
            assert!(mark.x + mark.side <= 800);
        }
        assert_eq!(handoff_mark(1280, 800, 0).unwrap().side, 25);
        assert_eq!(handoff_mark(2880, 1800, 0).unwrap().side, 56);
        assert_eq!(handoff_mark(7680, 4320, 0).unwrap().side, 64);
        assert_eq!(handoff_mark(640, 200, 0).unwrap().side, 8);
    }

    #[test]
    fn no_mark_without_room_or_without_a_colour() {
        assert_eq!(handoff_mark(63, 600, 0), None);
        assert_eq!(handoff_mark(800, 7, 0), None);
        assert_eq!(handoff_mark(0, 0, 0), None);
        assert_eq!(handoff_mark(800, 600, MARK_COLOURS.len()), None);
        assert!(handoff_mark(64, 8, MARK_KERNEL_SCREEN).is_some());
    }

    #[test]
    fn the_kernel_marks_follow_the_loader_ones_in_their_own_colours() {
        assert_eq!(MARK_KERNEL_ENTERED, MARK_KERNEL_TABLES + 1);
        assert_eq!(MARK_KERNEL_TRAPS, MARK_KERNEL_ENTERED + 1);
        assert_eq!(MARK_KERNEL_SCREEN + 1, MARK_COLOURS.len());
        assert!(MARK_COLOURS.len() <= MARK_SLOTS);
        for (i, a) in MARK_COLOURS.iter().enumerate() {
            assert_ne!(*a, (0, 0, 0));
            for b in &MARK_COLOURS[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn the_screen_window_keeps_the_offset_in_its_first_large_page() {
        assert_eq!(BOOT_INFO_SCREEN_MAPPED, 0x10);
        assert_eq!(screen_window_address(0x40_0000_0000), SCREEN_WINDOW_BASE);
        assert_eq!(
            screen_window_address(0x7E8A_7000),
            SCREEN_WINDOW_BASE + 0xA_7000
        );
        // Un Gio entier sous les fenêtres du noyau (`0xFFFF_FFFE_C000_0000`).
        assert_eq!(SCREEN_WINDOW_BASE % (1 << 30), 0);
        assert_eq!(
            SCREEN_WINDOW_BASE + SCREEN_WINDOW_BYTES,
            0xFFFF_FFFE_C000_0000
        );
    }
}
