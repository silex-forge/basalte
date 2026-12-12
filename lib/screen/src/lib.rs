//! Console de texte sur un tampon d'écran linéaire à 32 bits par point.
//!
//! - [`Geometry::new`] valide ce que le chargeur dit du tampon (rien n'est
//!   cru sur parole : dimensions, pas, format, adresse) ;
//! - [`Console`] tient une grille de texte bornée, dessine chaque caractère
//!   avec la police embarquée ([`font`]), passe à la ligne et fait défiler ;
//! - les points sont écrits par un [`Pixels`] fourni par l'appelant, jamais
//!   relus : le tampon d'écran n'est pas une mémoire où lire.
//!
//! Aucune allocation, aucune dépendance : le noyau s'en sert pendant le
//! démarrage et dans la panique, `init` pour sa ligne d'état, les outils
//! de test pour relire une capture d'écran.

#![no_std]

pub mod font;

use font::{GLYPH_HEIGHT, GLYPH_WIDTH};

/// Largeur d'une case de texte, en points de la police (un point d'espace
/// à droite du glyphe).
pub const CELL_WIDTH: usize = GLYPH_WIDTH + 1;
/// Hauteur d'une case de texte, en points de la police (un point d'espace
/// sous le glyphe).
pub const CELL_HEIGHT: usize = GLYPH_HEIGHT + 1;
/// Colonnes de texte au plus.
pub const MAX_COLS: usize = 128;
/// Rangées de texte au plus.
pub const MAX_ROWS: usize = 64;
/// Largeur, hauteur et pas d'un tampon d'écran au plus, en points.
pub const MAX_DIMENSION: u32 = 8192;
/// Grossissement de la police au plus.
pub const MAX_SCALE: usize = 4;

/// Code du format « rouge, vert, bleu, réservé » (octets croissants).
pub const FORMAT_RGB: u32 = 0;
/// Code du format « bleu, vert, rouge, réservé » (octets croissants).
pub const FORMAT_BGR: u32 = 1;

/// Ordre des composantes d'un point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Rgb = 0,
    Bgr = 1,
}

/// Pourquoi un tampon d'écran est refusé.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Adresse, largeur et hauteur nulles : le chargeur n'en a pas trouvé.
    NoFramebuffer,
    /// Adresse nulle ou non alignée sur une page.
    Address,
    /// Largeur ou hauteur nulle, ou au-delà de [`MAX_DIMENSION`].
    Dimensions,
    /// Pas inférieur à la largeur ou au-delà de [`MAX_DIMENSION`].
    Stride,
    /// Code de format inconnu.
    Format,
    /// Pas la place d'une case de texte.
    TooSmall,
}

/// Géométrie validée d'un tampon d'écran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    width: usize,
    height: usize,
    stride: usize,
    format: Format,
}

impl Geometry {
    /// Valide la description brute d'un tampon d'écran : `format` est le
    /// code reçu, pas encore une énumération.
    pub const fn new(
        addr: u64,
        width: u32,
        height: u32,
        stride: u32,
        format: u32,
    ) -> Result<Self, Refusal> {
        if addr == 0 && width == 0 && height == 0 {
            return Err(Refusal::NoFramebuffer);
        }
        if addr == 0 || addr & 0xFFF != 0 {
            return Err(Refusal::Address);
        }
        Self::of(width, height, stride, format)
    }

    /// Comme [`Geometry::new`] pour qui ne connaît pas l'adresse du tampon
    /// (un processus qui le reçoit par une capacité).
    pub const fn of(width: u32, height: u32, stride: u32, format: u32) -> Result<Self, Refusal> {
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(Refusal::Dimensions);
        }
        if stride < width || stride > MAX_DIMENSION {
            return Err(Refusal::Stride);
        }
        let format = match format {
            FORMAT_RGB => Format::Rgb,
            FORMAT_BGR => Format::Bgr,
            _ => return Err(Refusal::Format),
        };
        if (width as usize) < CELL_WIDTH || (height as usize) < CELL_HEIGHT {
            return Err(Refusal::TooSmall);
        }
        Ok(Self {
            width: width as usize,
            height: height as usize,
            stride: stride as usize,
            format,
        })
    }

    /// Géométrie d'une image sans pas propre (capture d'écran) : le pas
    /// vaut la largeur.
    pub const fn of_image(width: u32, height: u32) -> Result<Self, Refusal> {
        Self::of(width, height, width, FORMAT_RGB)
    }

    pub const fn width(&self) -> usize {
        self.width
    }

    pub const fn height(&self) -> usize {
        self.height
    }

    pub const fn stride(&self) -> usize {
        self.stride
    }

    pub const fn format(&self) -> Format {
        self.format
    }

    /// Points du tampon, pas compris : au plus 2^26.
    pub const fn pixels(&self) -> usize {
        self.stride * self.height
    }

    /// Octets du tampon : au plus 256 Mio.
    pub const fn bytes(&self) -> usize {
        self.pixels() * 4
    }

    /// Grossissement de la police : un par tranche de 640 points de
    /// large, de 1 à [`MAX_SCALE`].
    pub const fn scale(&self) -> usize {
        let scale = self.width / 640;
        if scale < 1 {
            1
        } else if scale > MAX_SCALE {
            MAX_SCALE
        } else {
            scale
        }
    }

    /// Colonnes de texte : au moins une, au plus [`MAX_COLS`].
    pub const fn cols(&self) -> usize {
        let cols = self.width / (CELL_WIDTH * self.scale());
        if cols > MAX_COLS { MAX_COLS } else { cols }
    }

    /// Rangées de texte : au moins une, au plus [`MAX_ROWS`].
    pub const fn rows(&self) -> usize {
        let rows = self.height / (CELL_HEIGHT * self.scale());
        if rows > MAX_ROWS { MAX_ROWS } else { rows }
    }

    /// Valeur d'un point de composantes `r`, `g`, `b` dans ce format.
    pub const fn color(&self, r: u8, g: u8, b: u8) -> u32 {
        let (first, third) = match self.format {
            Format::Rgb => (r, b),
            Format::Bgr => (b, r),
        };
        first as u32 | (g as u32) << 8 | (third as u32) << 16
    }
}

/// Où écrire les points. `index` compte les points depuis le début du
/// tampon (rangée × pas + colonne) ; la console ne dépasse jamais
/// [`Geometry::pixels`], l'écrivain peut le vérifier encore.
pub trait Pixels {
    fn put(&mut self, index: usize, value: u32);
}

/// Écrivain qui n'écrit rien : la grille de texte avance sans dessin.
pub struct NoPixels;

impl Pixels for NoPixels {
    fn put(&mut self, _index: usize, _value: u32) {}
}

/// Style d'un caractère.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Blanc sur noir.
    Plain,
    /// Rouge clair sur noir : la panique.
    Alert,
}

/// Marque du style d'alerte dans une case de la grille.
const ALERT: u8 = 0x80;
/// Case vide.
const BLANK: u8 = 0;

/// Console de texte : grille bornée, curseur, style courant. Une console
/// neuve ([`Console::new`]) n'a pas de géométrie et ignore tout ce qu'on
/// lui écrit ; elle ne contient que des zéros.
pub struct Console {
    /// Géométrie, si `attached`. Un champ et un drapeau plutôt qu'une
    /// option : une console neuve doit n'être faite que de zéros.
    geometry: Geometry,
    attached: bool,
    row: usize,
    col: usize,
    alert: bool,
    cells: [[u8; MAX_COLS]; MAX_ROWS],
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

impl Console {
    pub const fn new() -> Self {
        Self {
            geometry: Geometry {
                width: 0,
                height: 0,
                stride: 0,
                format: Format::Rgb,
            },
            attached: false,
            row: 0,
            col: 0,
            alert: false,
            cells: [[BLANK; MAX_COLS]; MAX_ROWS],
        }
    }

    /// Donne sa géométrie à la console et vide sa grille ; ne dessine rien
    /// ([`Console::repaint`] le fait).
    pub fn attach(&mut self, geometry: Geometry) {
        *self = Self::new();
        self.geometry = geometry;
        self.attached = true;
    }

    pub const fn geometry(&self) -> Option<Geometry> {
        if self.attached {
            Some(self.geometry)
        } else {
            None
        }
    }

    /// Style des caractères écrits ensuite.
    pub fn set_style(&mut self, style: Style) {
        self.alert = matches!(style, Style::Alert);
    }

    /// Texte de la rangée `row`, espaces de fin retirés ; vide hors grille.
    pub fn row_text(&self, row: usize, out: &mut [u8; MAX_COLS]) -> usize {
        let Some(geometry) = self.geometry() else {
            return 0;
        };
        if row >= geometry.rows() {
            return 0;
        }
        let mut len = 0;
        let cells = &self.cells[row][..geometry.cols()];
        for (col, (cell, out)) in cells.iter().zip(out.iter_mut()).enumerate() {
            let cell = cell & !ALERT;
            *out = if cell == BLANK { b' ' } else { cell };
            if cell != BLANK && cell != b' ' {
                len = col + 1;
            }
        }
        len
    }

    /// Peint tout l'écran : fond noir partout, puis chaque case de la
    /// grille. À l'attache, et quand un autre a pu dessiner sur l'écran.
    pub fn repaint(&self, pixels: &mut impl Pixels) {
        let Some(geometry) = self.geometry() else {
            return;
        };
        for y in 0..geometry.height() {
            let line = y * geometry.stride();
            for x in 0..geometry.width() {
                pixels.put(line + x, 0);
            }
        }
        for row in 0..geometry.rows() {
            for col in 0..geometry.cols() {
                let cell = self.cells[row][col];
                if cell != BLANK {
                    draw(&geometry, pixels, row, col, cell);
                }
            }
        }
    }

    /// Écrit `bytes` à la suite : `\n` passe à la ligne, `\r` est ignoré,
    /// une ligne trop longue continue sur la suivante, la dernière rangée
    /// pleine fait défiler. Tout octet hors de l'ASCII imprimable est
    /// dessiné comme un pavé.
    pub fn write(&mut self, bytes: &[u8], pixels: &mut impl Pixels) {
        let Some(geometry) = self.geometry() else {
            return;
        };
        for &byte in bytes {
            match byte {
                b'\n' => self.new_line(&geometry, pixels),
                b'\r' => {}
                _ => {
                    if self.col == geometry.cols() {
                        self.new_line(&geometry, pixels);
                    }
                    let shown = if (font::FIRST..=font::LAST).contains(&byte) {
                        byte
                    } else {
                        0x7F
                    };
                    let cell = shown | if self.alert { ALERT } else { 0 };
                    self.set(&geometry, pixels, self.row, self.col, cell);
                    self.col += 1;
                }
            }
        }
    }

    /// Change une case et la redessine si elle diffère.
    fn set(
        &mut self,
        geometry: &Geometry,
        pixels: &mut impl Pixels,
        row: usize,
        col: usize,
        cell: u8,
    ) {
        if self.cells[row][col] != cell {
            self.cells[row][col] = cell;
            draw(geometry, pixels, row, col, cell);
        }
    }

    fn new_line(&mut self, geometry: &Geometry, pixels: &mut impl Pixels) {
        self.col = 0;
        if self.row + 1 < geometry.rows() {
            self.row += 1;
            return;
        }
        // Défilement : chaque case prend celle du dessous ; seules celles
        // qui changent sont redessinées.
        for row in 0..geometry.rows() {
            for col in 0..geometry.cols() {
                let below = if row + 1 < geometry.rows() {
                    self.cells[row + 1][col]
                } else {
                    BLANK
                };
                self.set(geometry, pixels, row, col, below);
            }
        }
    }
}

/// Dessine la case (`row`, `col`) : glyphe et fond, grossis.
fn draw(geometry: &Geometry, pixels: &mut impl Pixels, row: usize, col: usize, cell: u8) {
    let scale = geometry.scale();
    let ink = if cell & ALERT != 0 {
        geometry.color(0xFF, 0x60, 0x60)
    } else {
        geometry.color(0xFF, 0xFF, 0xFF)
    };
    // Une case vide se dessine comme un espace.
    let glyph = match cell & !ALERT {
        BLANK => font::glyph(b' '),
        code => font::glyph(code),
    };
    let left = col * CELL_WIDTH * scale;
    let top = row * CELL_HEIGHT * scale;
    for y in 0..CELL_HEIGHT * scale {
        let bits = if y / scale < GLYPH_HEIGHT {
            glyph[y / scale]
        } else {
            0
        };
        let line = (top + y) * geometry.stride() + left;
        for x in 0..CELL_WIDTH * scale {
            let lit = x / scale < GLYPH_WIDTH && bits & (1 << (GLYPH_WIDTH - 1 - x / scale)) != 0;
            pixels.put(line + x, if lit { ink } else { 0 });
        }
    }
}

/// Dessine `text` sur la rangée `row`, sans grille : le texte, coupé à la
/// largeur, puis des cases vides jusqu'au bout de la rangée. Seuls les
/// points de cette rangée sont écrits ([`row_pixels`]). Sans effet hors de
/// l'écran. Pour la ligne d'état d'un programme qui n'a pas de console.
pub fn draw_row(
    geometry: &Geometry,
    row: usize,
    text: &[u8],
    style: Style,
    pixels: &mut impl Pixels,
) {
    if row >= geometry.rows() {
        return;
    }
    let mark = if matches!(style, Style::Alert) {
        ALERT
    } else {
        0
    };
    for col in 0..geometry.cols() {
        let cell = match text.get(col) {
            Some(&byte) if (font::FIRST..=font::LAST).contains(&byte) => byte | mark,
            Some(_) => 0x7F | mark,
            None => BLANK,
        };
        draw(geometry, pixels, row, col, cell);
    }
}

/// Points de la rangée de texte `row` : du premier au dernier exclu,
/// comptés depuis le début du tampon. Ce que [`draw_row`] peut écrire.
pub const fn row_pixels(geometry: &Geometry, row: usize) -> (usize, usize) {
    let height = CELL_HEIGHT * geometry.scale();
    let first = row * height * geometry.stride();
    (first, first + height * geometry.stride())
}

/// Relit le texte d'une image : pour chaque case, le caractère dont le
/// glyphe grossi est exactement dessiné (`lit(x, y)` dit si le point est
/// allumé). Rend `None` si une case ne porte aucun glyphe connu. Sert aux
/// outils de test, qui comparent une capture d'écran aux lignes du port
/// série.
pub fn read_cell(
    geometry: &Geometry,
    row: usize,
    col: usize,
    lit: impl Fn(usize, usize) -> bool,
) -> Option<u8> {
    let scale = geometry.scale();
    let left = col * CELL_WIDTH * scale;
    let top = row * CELL_HEIGHT * scale;
    let mut rows = [0u8; GLYPH_HEIGHT];
    for y in 0..CELL_HEIGHT * scale {
        for x in 0..CELL_WIDTH * scale {
            let on = lit(left + x, top + y);
            let (gx, gy) = (x / scale, y / scale);
            if gx < GLYPH_WIDTH && gy < GLYPH_HEIGHT {
                let bit = 1 << (GLYPH_WIDTH - 1 - gx);
                let first = x % scale == 0 && y % scale == 0;
                if first {
                    if on {
                        rows[gy] |= bit;
                    }
                } else if on != (rows[gy] & bit != 0) {
                    // Point grossi inégal : ce n'est pas un glyphe.
                    return None;
                }
            } else if on {
                // Espace entre les cases allumé.
                return None;
            }
        }
    }
    if rows == font::UNKNOWN {
        return Some(0x7F);
    }
    (font::FIRST..=font::LAST).find(|&byte| *font::glyph(byte) == rows)
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
