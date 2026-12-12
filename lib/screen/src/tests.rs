use std::string::String;
use std::vec;
use std::vec::Vec;

use crate::font::{self, GLYPHS, UNKNOWN};
use crate::{
    CELL_HEIGHT, CELL_WIDTH, Console, FORMAT_BGR, FORMAT_RGB, Format, Geometry, MAX_COLS,
    MAX_DIMENSION, MAX_ROWS, NoPixels, Pixels, Refusal, Style, draw_row, read_cell, row_pixels,
};

/// Tampon d'écran de test : refuse toute écriture hors de ses bornes et
/// compte les points écrits.
struct Fake {
    pixels: Vec<u32>,
    stride: usize,
    writes: usize,
}

impl Fake {
    fn of(g: &Geometry) -> Self {
        // Motif non nul : un point jamais peint se voit.
        Self {
            pixels: vec![0xDEAD_BEEF; g.pixels()],
            stride: g.stride(),
            writes: 0,
        }
    }

    fn lit(&self, x: usize, y: usize) -> bool {
        self.pixels[y * self.stride + x] != 0
    }

    /// Texte relu de l'écran, rangée par rangée, espaces de fin retirés.
    fn text(&self, g: &Geometry) -> Vec<String> {
        (0..g.rows())
            .map(|row| {
                let line: String = (0..g.cols())
                    .map(|col| {
                        read_cell(g, row, col, |x, y| self.lit(x, y))
                            .unwrap_or_else(|| panic!("case {row},{col} illisible"))
                            as char
                    })
                    .collect();
                String::from(line.trim_end())
            })
            .collect()
    }
}

impl Pixels for Fake {
    fn put(&mut self, index: usize, value: u32) {
        assert!(index < self.pixels.len(), "point {index} hors du tampon");
        self.pixels[index] = value;
        self.writes += 1;
    }
}

fn geometry(width: u32, height: u32, stride: u32) -> Geometry {
    Geometry::new(0x8000_0000, width, height, stride, FORMAT_BGR).unwrap()
}

/// Console attachée et écran peint.
fn console(g: Geometry) -> (Console, Fake) {
    let mut c = Console::new();
    c.attach(g);
    let mut fb = Fake::of(&g);
    c.repaint(&mut fb);
    (c, fb)
}

#[test]
fn every_glyph_is_drawn_distinct_and_within_five_columns() {
    for (i, glyph) in GLYPHS.iter().enumerate() {
        assert!(glyph.iter().all(|row| row >> 5 == 0), "glyphe {i}");
        if i != 0 {
            assert!(glyph.iter().any(|&row| row != 0), "glyphe {i} vide");
        }
        assert_ne!(*glyph, UNKNOWN, "glyphe {i}");
        for (j, other) in GLYPHS.iter().enumerate().skip(i + 1) {
            assert_ne!(glyph, other, "glyphes {i} et {j} identiques");
        }
    }
    assert_eq!(GLYPHS.len(), 95);
    assert_eq!(GLYPHS[0], [0; 7], "l'espace est vide");
}

#[test]
fn glyphs_are_the_ones_drawn_in_the_source() {
    // Deux glyphes relus point par point : l'ordre des bits et des rangées.
    assert_eq!(
        *font::glyph(b'L'),
        [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111
        ]
    );
    assert_eq!(
        *font::glyph(b'7'),
        [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000
        ]
    );
    assert_eq!(*font::glyph(0x1F), UNKNOWN);
    assert_eq!(*font::glyph(0x7F), UNKNOWN);
    assert_eq!(*font::glyph(0xC3), UNKNOWN);
}

#[test]
fn a_framebuffer_is_validated_field_by_field() {
    let ok = |a, w, h, s, f| Geometry::new(a, w, h, s, f);
    assert_eq!(ok(0, 0, 0, 0, 0), Err(Refusal::NoFramebuffer));
    assert_eq!(ok(0, 0, 0, 0, 7), Err(Refusal::NoFramebuffer));
    assert_eq!(ok(0, 800, 600, 800, 1), Err(Refusal::Address));
    assert_eq!(ok(0x8000_0800, 800, 600, 800, 1), Err(Refusal::Address));
    assert_eq!(ok(0x8000_0000, 0, 600, 800, 1), Err(Refusal::Dimensions));
    assert_eq!(ok(0x8000_0000, 800, 0, 800, 1), Err(Refusal::Dimensions));
    let big = MAX_DIMENSION + 1;
    assert_eq!(ok(0x8000_0000, big, 600, big, 1), Err(Refusal::Dimensions));
    assert_eq!(ok(0x8000_0000, 800, big, 800, 1), Err(Refusal::Dimensions));
    assert_eq!(ok(0x8000_0000, 800, 600, 799, 1), Err(Refusal::Stride));
    assert_eq!(ok(0x8000_0000, 800, 600, big, 1), Err(Refusal::Stride));
    assert_eq!(ok(0x8000_0000, 800, 600, 800, 2), Err(Refusal::Format));
    assert_eq!(
        ok(0x8000_0000, 800, 600, 800, u32::MAX),
        Err(Refusal::Format)
    );
    assert_eq!(ok(0x8000_0000, 5, 600, 800, 1), Err(Refusal::TooSmall));
    assert_eq!(ok(0x8000_0000, 800, 7, 800, 1), Err(Refusal::TooSmall));
    let g = ok(
        0x8000_0000,
        MAX_DIMENSION,
        MAX_DIMENSION,
        MAX_DIMENSION,
        FORMAT_RGB,
    )
    .unwrap();
    assert_eq!(g.format(), Format::Rgb);
    assert_eq!(g.bytes(), 256 << 20);
    assert_eq!(
        ok(0x8000_0000, 6, 8, 6, 1).map(|g| (g.cols(), g.rows())),
        Ok((1, 1))
    );
}

#[test]
fn scale_and_grid_follow_the_width_and_stay_bounded() {
    let grid = |w, h| {
        let g = geometry(w, h, w);
        (g.scale(), g.cols(), g.rows())
    };
    assert_eq!(grid(639, 480), (1, 106, 60));
    assert_eq!(grid(640, 480), (1, 106, 60));
    assert_eq!(grid(1024, 768), (1, MAX_COLS, MAX_ROWS));
    assert_eq!(grid(1280, 800), (2, 106, 50));
    assert_eq!(grid(1920, 1080), (3, 106, 45));
    assert_eq!(grid(2560, 1440), (4, 106, 45));
    assert_eq!(grid(3840, 2160), (4, MAX_COLS, MAX_ROWS));
    assert_eq!(grid(8192, 8192), (4, MAX_COLS, MAX_ROWS));
}

#[test]
fn colors_follow_the_pixel_format() {
    let rgb = Geometry::new(4096, 640, 480, 640, FORMAT_RGB).unwrap();
    let bgr = Geometry::new(4096, 640, 480, 640, FORMAT_BGR).unwrap();
    assert_eq!(rgb.color(0x11, 0x22, 0x33), 0x0033_2211);
    assert_eq!(bgr.color(0x11, 0x22, 0x33), 0x0011_2233);
}

#[test]
fn a_new_console_is_all_zeroes() {
    // Le noyau garde sa console dans un statique : faite de zéros, elle
    // tient dans la section `.bss` et ne pèse rien dans son image. Champ
    // par champ : les octets de bourrage n'ont pas de valeur à lire
    // (0.6.23 : la lecture brute de la structure était un comportement
    // indéfini, vu par Miri).
    let c = Console::new();
    assert_eq!(
        (c.geometry.width, c.geometry.height, c.geometry.stride),
        (0, 0, 0)
    );
    assert_eq!(c.geometry.format as u32, 0);
    assert_eq!(Format::Rgb as u32, 0);
    assert_eq!(
        (c.attached as u8, c.alert as u8, c.row, c.col),
        (0, 0, 0, 0)
    );
    assert!(c.cells.iter().flatten().all(|&b| b == 0));
    assert_eq!(crate::BLANK, 0);
}

#[test]
fn a_console_without_geometry_ignores_everything() {
    let mut c = Console::new();
    struct Never;
    impl Pixels for Never {
        fn put(&mut self, _: usize, _: u32) {
            panic!("aucun point sans géométrie");
        }
    }
    c.write(b"silex\n", &mut Never);
    c.repaint(&mut Never);
    assert_eq!(c.row_text(0, &mut [0; MAX_COLS]), 0);
    assert!(c.geometry().is_none());
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn repaint_covers_the_visible_screen_and_never_the_padding() {
    // Pas plus grand que la largeur : les points de bourrage ne sont
    // jamais écrits.
    let g = geometry(640, 480, 672);
    let (_, fb) = console(g);
    for y in 0..480 {
        for x in 0..672 {
            let value = fb.pixels[y * 672 + x];
            if x < 640 {
                assert_eq!(value, 0, "{x},{y}");
            } else {
                assert_eq!(value, 0xDEAD_BEEF, "bourrage {x},{y}");
            }
        }
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn text_is_drawn_scaled_and_read_back() {
    // Grands écrans ou longues séquences : trop lent sous Miri, qui garde
    // les autres tests de la grille.
    if cfg!(miri) {
        return;
    }
    for (w, h) in [(640, 480), (1280, 800), (1920, 1080), (3840, 2160)] {
        let g = geometry(w, h, w + 16);
        let (mut c, mut fb) = console(g);
        c.write(b"silex 0.6.19\nmemory: 244 MiB usable\n", &mut fb);
        let text = fb.text(&g);
        assert_eq!(text[0], "silex 0.6.19", "{w}x{h}");
        assert_eq!(text[1], "memory: 244 MiB usable");
        assert!(text[2..].iter().all(String::is_empty));
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn every_printable_byte_is_read_back_as_itself_and_others_as_a_block() {
    // Grands écrans ou longues séquences : trop lent sous Miri, qui garde
    // les autres tests de la grille.
    if cfg!(miri) {
        return;
    }
    let g = geometry(1280, 800, 1280);
    let (mut c, mut fb) = console(g);
    let all: Vec<u8> = (0x20..=0x7E).collect();
    c.write(&all, &mut fb);
    c.write(b"\n\x01\xC3\xA9\x7F\t", &mut fb);
    let text = fb.text(&g);
    assert_eq!(text[0].as_bytes(), &all[..]);
    assert_eq!(text[1].as_bytes(), [0x7F; 5]);
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn a_cell_is_exactly_its_scaled_glyph() {
    // Grands écrans ou longues séquences : trop lent sous Miri, qui garde
    // les autres tests de la grille.
    if cfg!(miri) {
        return;
    }
    let g = geometry(1280, 800, 1280);
    let (mut c, mut fb) = console(g);
    c.write(b"L", &mut fb);
    let white = g.color(0xFF, 0xFF, 0xFF);
    // Échelle 2 : la barre verticale du L fait 2 points de large sur 14
    // de haut, le pied 10 de large sur 2 ; le reste de la case est noir.
    for y in 0..CELL_HEIGHT * 2 {
        for x in 0..CELL_WIDTH * 2 {
            let lit = (x < 2 && y < 14) || (x < 10 && (12..14).contains(&y));
            assert_eq!(
                fb.pixels[y * 1280 + x],
                if lit { white } else { 0 },
                "{x},{y}"
            );
        }
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn carriage_returns_are_ignored_and_long_lines_wrap() {
    let g = geometry(640, 480, 640);
    let (mut c, mut fb) = console(g);
    let long: Vec<u8> = (0..250).map(|i| b'a' + (i % 26) as u8).collect();
    c.write(b"one\r\n", &mut fb);
    c.write(&long, &mut fb);
    c.write(b"\nend\n", &mut fb);
    let text = fb.text(&g);
    assert_eq!(text[0], "one");
    assert_eq!(text[1].as_bytes(), &long[..106]);
    assert_eq!(text[2].as_bytes(), &long[106..212]);
    assert_eq!(text[3].as_bytes(), &long[212..]);
    assert_eq!(text[4], "end");
    // Une ligne d'exactement la largeur ne laisse pas de rangée vide.
    let (mut c, mut fb) = console(g);
    c.write(&long[..106], &mut fb);
    c.write(b"\nnext\n", &mut fb);
    assert_eq!(fb.text(&g)[1], "next");
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn the_screen_scrolls_and_keeps_the_most_recent_lines() {
    // Grands écrans ou longues séquences : trop lent sous Miri, qui garde
    // les autres tests de la grille.
    if cfg!(miri) {
        return;
    }
    let g = geometry(640, 480, 640);
    let rows = g.rows();
    let (mut c, mut fb) = console(g);
    let line = |i: usize| std::format!("line {i} of the kernel log");
    for i in 0..rows + 25 {
        c.write(line(i).as_bytes(), &mut fb);
        c.write(b"\n", &mut fb);
    }
    let text = fb.text(&g);
    // Le curseur attend sur la dernière rangée, vide ; au-dessus, les
    // `rows - 1` dernières lignes.
    for (row, shown) in text.iter().enumerate().take(rows - 1) {
        assert_eq!(*shown, line(26 + row), "rangée {row}");
    }
    assert_eq!(text[rows - 1], "");
    // La grille dit la même chose que l'écran.
    let mut out = [0; MAX_COLS];
    let len = c.row_text(0, &mut out);
    assert_eq!(&out[..len], line(26).as_bytes());
    assert_eq!(c.row_text(rows, &mut out), 0);
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn scrolling_redraws_only_the_cells_that_change() {
    let g = geometry(640, 480, 640);
    let rows = g.rows();
    let (mut c, mut fb) = console(g);
    for _ in 0..rows - 1 {
        c.write(b"same line\n", &mut fb);
    }
    // Écran plein de lignes identiques : le défilement ne redessine que la
    // rangée qui se vide (neuf cases), pas l'écran.
    let before = fb.writes;
    c.write(b"\n", &mut fb);
    assert_eq!(fb.writes - before, 9 * CELL_WIDTH * CELL_HEIGHT);
    c.write(b"\n", &mut fb);
    assert_eq!(fb.writes - before, 18 * CELL_WIDTH * CELL_HEIGHT);
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn the_alert_style_changes_the_ink_by_format_and_is_still_read_back() {
    for (format, ink) in [(FORMAT_RGB, 0x0060_60FF), (FORMAT_BGR, 0x00FF_6060)] {
        let g = Geometry::new(4096, 640, 480, 640, format).unwrap();
        let (mut c, mut fb) = console(g);
        c.write(b"ok\n", &mut fb);
        c.set_style(Style::Alert);
        c.write(b"panic: x\n", &mut fb);
        c.set_style(Style::Plain);
        c.write(b"after\n", &mut fb);
        let colors = |row: usize| -> Vec<u32> {
            let mut seen: Vec<u32> = fb.pixels
                [row * CELL_HEIGHT * 640..(row + 1) * CELL_HEIGHT * 640]
                .iter()
                .copied()
                .filter(|&p| p != 0)
                .collect();
            seen.dedup();
            seen
        };
        assert_eq!(colors(0), [0x00FF_FFFF]);
        assert_eq!(colors(1), [ink]);
        assert_eq!(colors(2), [0x00FF_FFFF]);
        assert_eq!(fb.text(&g)[1], "panic: x");
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn the_grid_advances_without_pixels_and_repaint_shows_it() {
    // Le noyau a rendu l'écran à `init` : la grille suit toujours, rien
    // n'est dessiné ; à la panique, tout est repeint.
    let g = geometry(640, 480, 640);
    let (mut c, mut fb) = console(g);
    c.write(b"before\n", &mut fb);
    let drawn = fb.writes;
    c.write(b"while init owns the screen\n", &mut NoPixels);
    assert_eq!(fb.writes, drawn);
    assert_eq!(fb.text(&g)[1], "");
    // `init` a dessiné par-dessus.
    fb.pixels.fill(0x00AB_CDEF);
    c.repaint(&mut fb);
    let text = fb.text(&g);
    assert_eq!(text[0], "before");
    assert_eq!(text[1], "while init owns the screen");
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn the_last_row_takes_a_status_line_without_touching_the_rest() {
    // `init` écrit sa ligne d'état sur la dernière rangée d'un écran que
    // le noyau a rempli : rien d'autre n'est repeint.
    let g = geometry(640, 480, 640);
    let (mut kernel, mut fb) = console(g);
    kernel.write(b"silex 0.6.19\n", &mut fb);
    let last = g.rows() - 1;
    // Une rangée déjà écrite est remplacée en entier, pas surchargée.
    draw_row(
        &g,
        last,
        b"something longer than the status line",
        Style::Plain,
        &mut fb,
    );
    let before = fb.writes;
    /// N'accepte que les points de la rangée annoncée.
    struct Only<'a>(&'a mut Fake, (usize, usize));
    impl Pixels for Only<'_> {
        fn put(&mut self, index: usize, value: u32) {
            assert!(
                (self.1.0..self.1.1).contains(&index),
                "point {index} hors de la rangée"
            );
            self.0.put(index, value);
        }
    }
    let range = row_pixels(&g, last);
    assert_eq!(
        range,
        (last * CELL_HEIGHT * 640, g.rows() * CELL_HEIGHT * 640)
    );
    draw_row(
        &g,
        last,
        b"init: checks passed\xFF",
        Style::Plain,
        &mut Only(&mut fb, range),
    );
    assert_eq!(fb.writes - before, g.cols() * CELL_WIDTH * CELL_HEIGHT);
    let text = fb.text(&g);
    assert_eq!(text[0], "silex 0.6.19");
    assert_eq!(text[last], "init: checks passed\u{7f}");
    assert!(text[1..last].iter().all(String::is_empty));
    // Texte plus long que la rangée : coupé ; rangée hors écran : rien.
    draw_row(
        &g,
        last,
        &[b'x'; 300],
        Style::Alert,
        &mut Only(&mut fb, range),
    );
    assert_eq!(fb.text(&g)[last], "x".repeat(g.cols()));
    let before = fb.writes;
    draw_row(&g, g.rows(), b"nothing", Style::Plain, &mut fb);
    assert_eq!(fb.writes, before);
    assert_eq!(Geometry::of(640, 480, 640, 2), Err(Refusal::Format));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn read_cell_refuses_what_is_not_a_glyph() {
    let g = geometry(1280, 800, 1280);
    let (mut c, mut fb) = console(g);
    c.write(b"A", &mut fb);
    assert_eq!(read_cell(&g, 0, 0, |x, y| fb.lit(x, y)), Some(b'A'));
    assert_eq!(read_cell(&g, 0, 1, |x, y| fb.lit(x, y)), Some(b' '));
    // Un point de plus dans le glyphe, dans un point grossi, dans l'espace.
    for (x, y) in [(0, 0), (5, 1), (11, 3), (3, 15)] {
        let was = fb.pixels[y * 1280 + x];
        fb.pixels[y * 1280 + x] = if was == 0 { 0x00FF_FFFF } else { 0 };
        assert_eq!(read_cell(&g, 0, 0, |x, y| fb.lit(x, y)), None, "{x},{y}");
        fb.pixels[y * 1280 + x] = was;
    }
    assert_eq!(
        Geometry::of_image(1280, 800).map(|i| (i.cols(), i.rows())),
        Ok((106, 50))
    );
}

#[test]
#[cfg_attr(
    miri,
    ignore = "dessin point par point d'un écran entier : des minutes sous Miri, et la crate n'a aucun code unsafe"
)]
fn the_largest_screen_stays_within_its_buffer() {
    if cfg!(miri) {
        return;
    }
    let g = geometry(MAX_DIMENSION, MAX_DIMENSION, MAX_DIMENSION);
    let (mut c, mut fb) = console(g);
    for _ in 0..MAX_ROWS + 2 {
        c.write(&[b'#'; MAX_COLS + 1], &mut fb);
    }
    assert_eq!(MAX_COLS * CELL_WIDTH * 4, 3072);
    // 66 écritures de 129 caractères sur 128 colonnes : 66 rangées
    // pleines, puis 66 caractères sur la dernière.
    assert_eq!(fb.text(&g)[MAX_ROWS - 1], "#".repeat(66));
    assert_eq!(fb.text(&g)[MAX_ROWS - 2], "#".repeat(MAX_COLS));
}
