//! Vérification de l'écran d'un scénario : la capture d'écran de QEMU
//! (`screendump`, format PPM) est relue avec la police du noyau
//! (`basalte-screen`) et comparée aux lignes du port série — l'écran doit
//! porter les mêmes lignes, au même endroit, que ce que le noyau y a écrit.

use std::path::Path;

use basalte_boot_info::handoff::{MARK_COLOURS, MARK_KERNEL_ENTERED, handoff_mark};
use basalte_screen::{CELL_HEIGHT, Console, Geometry, MAX_COLS, NoPixels, read_cell};

use crate::scenario::KERNEL_BANNER;

/// Ligne du noyau quand un service projette le tampon d'écran.
pub const SCREEN_HANDED: &str = "screen: handed to a service";
/// Résultat de la commande `print /d 6*7*10101` que l'hôte fait suivre à
/// `screendump` sur le moniteur de QEMU : la capture est écrite quand il
/// apparaît. L'écho de la commande ne le contient pas.
pub const SCREEN_CAPTURED: &str = "424242";
/// Commandes du moniteur qui produisent [`SCREEN_CAPTURED`] après la
/// capture dans `<fichier>` (à insérer après `screendump `).
pub const CAPTURE_TAIL: &str = "\nprint /d 6*7*10101\n";

/// Ce qu'un scénario attend de l'écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenKind {
    /// Les lignes du noyau, de la bannière à [`SCREEN_HANDED`], en blanc,
    /// puis sur la dernière rangée la ligne d'état d'`init`.
    BootThenStatus(&'static str),
    /// Toutes les lignes, de la bannière à celle-ci (la dernière que le
    /// noyau dessine avant la ligne de capture) ; à partir de la rangée
    /// de `panic:`, en couleur d'alerte.
    Panic(&'static str),
    /// Toutes les lignes, de la bannière à celle-ci, en blanc : l'écran
    /// n'a pas été pris, le noyau y écrit aussi les lignes d'`init` et des
    /// services (0.7.13).
    Lines(&'static str),
    /// L'écran du chargeur, tel quel, alors que le noyau a dit cette ligne
    /// ([`untouched`], 0.42.1).
    Untouched(&'static str),
}

/// Capture et vérification de l'écran d'un scénario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenCheck {
    /// Ligne série sur laquelle l'hôte capture l'écran : écrite après que
    /// tout ce qui est comparé est dessiné (le noyau écrit chaque ligne
    /// sur le port série avant de la dessiner).
    pub after: &'static str,
    pub kind: ScreenKind,
    /// Texte envoyé sur le port série après la capture (libère un noyau
    /// de test qui attend un octet).
    pub release: &'static str,
}

/// Une image : largeur, hauteur, points `[r, g, b]`.
#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<[u8; 3]>,
}

/// Lit une image PPM binaire (`P6`, 255 niveaux), telle que QEMU l'écrit.
pub fn parse_ppm(bytes: &[u8]) -> Result<Image, String> {
    let mut at = 0;
    let mut field = || -> Result<&[u8], String> {
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        let start = at;
        while bytes.get(at).is_some_and(|b| !b.is_ascii_whitespace()) {
            at += 1;
        }
        if start == at {
            return Err("capture d'écran : en-tête PPM tronqué".to_string());
        }
        // Un seul blanc sépare l'en-tête des points.
        let field = &bytes[start..at];
        at += 1;
        Ok(field)
    };
    let number = |field: &[u8]| -> Result<usize, String> {
        std::str::from_utf8(field)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| "capture d'écran : nombre illisible dans l'en-tête PPM".to_string())
    };
    if field()? != b"P6" {
        return Err("capture d'écran : pas une image PPM binaire (P6)".to_string());
    }
    let width = number(field()?)?;
    let height = number(field()?)?;
    if number(field()?)? != 255 {
        return Err("capture d'écran : PPM à plus ou moins de 255 niveaux".to_string());
    }
    let data = bytes.get(at..).unwrap_or(&[]);
    let pixels = width
        .checked_mul(height)
        .filter(|&n| n <= 1 << 26 && n * 3 == data.len())
        .ok_or_else(|| {
            format!(
                "capture d'écran : {width}x{height} annoncés, {} octets de points",
                data.len()
            )
        })?;
    let rgb = data.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    debug_assert_eq!(pixels, width * height);
    Ok(Image { width, height, rgb })
}

const WHITE: [u8; 3] = [0xFF, 0xFF, 0xFF];
const ALERT: [u8; 3] = [0xFF, 0x60, 0x60];
const BLACK: [u8; 3] = [0, 0, 0];

/// Rangées de texte attendues à l'écran, pour une sortie série et une
/// géométrie : le texte passe par la console du noyau elle-même (retours
/// à la ligne et défilement compris), sans rien dessiner.
fn expected_rows(lines: &[&str], geometry: &Geometry) -> Vec<String> {
    let mut console = Console::new();
    console.attach(*geometry);
    for line in lines {
        console.write(line.as_bytes(), &mut NoPixels);
        console.write(b"\n", &mut NoPixels);
    }
    let mut out = [0u8; MAX_COLS];
    (0..geometry.rows())
        .map(|row| {
            let len = console.row_text(row, &mut out);
            out[..len].iter().map(|&b| b as char).collect()
        })
        .collect()
}

/// Vérifie que l'écran est resté celui du chargeur : ses cinq jalons entiers,
/// aucun du noyau ; ailleurs, son texte `loader`, un tracé dans la case de
/// chaque caractère, et aucun point des couleurs du noyau. Une écriture effacée avant la capture, ou du
/// noir sur du noir, lui échappe : l'absence de projection la rend
/// impossible (`screen::QUIET`), la capture ne la prouve pas.
fn untouched(image: &Image, loader: &[&str]) -> Result<(), String> {
    let pixel = |x: usize, y: usize| image.rgb[y * image.width + x];
    let mut corner = (image.width, image.height);
    for (step, &(r, g, b)) in MARK_COLOURS.iter().enumerate() {
        let mark = handoff_mark(image.width, image.height, step).ok_or("écran : trop petit")?;
        // Au-dessus de sa rangée, le chargeur peint une seconde rangée.
        corner = (corner.0.min(mark.x), mark.y.saturating_sub(mark.side));
        let wanted = if step < MARK_KERNEL_ENTERED {
            [r, g, b]
        } else {
            BLACK
        };
        let whole = (mark.y..mark.y + mark.side)
            .all(|y| (mark.x..mark.x + mark.side).all(|x| pixel(x, y) == wanted));
        if !whole {
            return Err(format!("écran : place {step} des jalons changée"));
        }
    }
    // Premier point du texte, en haut et à gauche.
    let mut origin = (image.width, image.height);
    for y in 0..image.height {
        for x in 0..image.width {
            let seen = pixel(x, y);
            if x >= corner.0 && y >= corner.1 || seen == BLACK {
                continue;
            }
            if seen == WHITE || seen == ALERT {
                return Err(format!("écran : point du noyau en ({x}, {y})"));
            }
            origin = (origin.0.min(x), origin.1.min(y));
        }
    }
    if loader.is_empty() || origin.1 == image.height {
        return Err("écran : texte du chargeur effacé".to_string());
    }
    let (width, height) = FIRMWARE_CELL;
    let left = origin.0 / width * width;
    for (row, line) in loader.iter().enumerate() {
        let top = origin.1 + row * height;
        let kept = line.chars().enumerate().all(|(col, c)| {
            let x = left + col * width;
            c == ' '
                || (top..(top + height).min(image.height))
                    .any(|y| (x..(x + width).min(image.width)).any(|x| pixel(x, y) != BLACK))
        });
        if !kept {
            return Err(format!("écran : texte du chargeur « {line} » entamé"));
        }
    }
    Ok(())
}

/// Case d'un caractère de la console UEFI (police d'EDK II).
const FIRMWARE_CELL: (usize, usize) = (8, 19);
/// Première ligne du chargeur ; les suivantes commencent par [`LOADER_LINE`].
const LOADER_FIRST: &str = "Démarrage de Silex";
const LOADER_LINE: &str = "boot: ";

/// Lignes que le chargeur a écrites à l'écran, d'après le port série.
fn loader_lines(output: &str) -> Vec<&str> {
    let Some(at) = output.find(LOADER_FIRST) else {
        return Vec::new();
    };
    let mut lines = output[at..].lines();
    let first = lines.next();
    first
        .into_iter()
        .chain(lines.take_while(|l| l.starts_with(LOADER_LINE)))
        .map(str::trim_end)
        .collect()
}

/// Vérifie la capture `ppm` contre la sortie série `output`.
pub fn check_screen(ppm: &[u8], output: &str, check: &ScreenCheck) -> Result<(), String> {
    let image = parse_ppm(ppm)?;
    let geometry = Geometry::of_image(image.width as u32, image.height as u32).map_err(|e| {
        format!(
            "capture d'écran : {}x{} refusé ({e:?})",
            image.width, image.height
        )
    })?;
    // Lignes écrites par le noyau, de sa bannière à la dernière attendue.
    let lines: Vec<&str> = output.lines().collect();
    let first = lines
        .iter()
        .position(|l| l.starts_with(KERNEL_BANNER))
        .ok_or("écran : bannière du noyau absente de la sortie série")?;
    let last_text = match check.kind {
        ScreenKind::BootThenStatus(_) => SCREEN_HANDED,
        ScreenKind::Panic(last) | ScreenKind::Lines(last) | ScreenKind::Untouched(last) => last,
    };
    let last = lines[first..]
        .iter()
        .position(|l| l.contains(last_text))
        .ok_or_else(|| format!("écran : ligne « {last_text} » absente de la sortie série"))?
        + first;
    let mut expected = expected_rows(&lines[first..=last], &geometry);
    if let ScreenKind::BootThenStatus(status) = check.kind {
        let rows = expected.len();
        expected[rows - 1] = status.to_string();
    }
    let alert_from = match check.kind {
        ScreenKind::BootThenStatus(_) | ScreenKind::Lines(_) | ScreenKind::Untouched(_) => {
            expected.len()
        }
        ScreenKind::Panic(_) => expected
            .iter()
            .position(|row| row.starts_with("panic:"))
            .ok_or("écran : aucune rangée attendue ne commence par « panic: »")?,
    };
    let pixel = |x: usize, y: usize| image.rgb[y * image.width + x];
    let read_row = |row: usize| -> String {
        let row: String = (0..geometry.cols())
            .map(|col| {
                read_cell(&geometry, row, col, |x, y| pixel(x, y) != BLACK)
                    .map_or('\u{fffd}', char::from)
            })
            .collect();
        row.trim_end().to_string()
    };
    if let ScreenKind::Untouched(_) = check.kind {
        return untouched(&image, &loader_lines(output));
    }
    for (row, wanted) in expected.iter().enumerate() {
        let seen = read_row(row);
        if seen != *wanted {
            return Err(format!(
                "écran, rangée {row} : « {seen} » au lieu de « {wanted} »"
            ));
        }
        let ink = if row >= alert_from { ALERT } else { WHITE };
        let height = CELL_HEIGHT * geometry.scale();
        for y in row * height..(row + 1) * height {
            for x in 0..image.width {
                let p = pixel(x, y);
                if p != BLACK && p != ink {
                    return Err(format!(
                        "écran, rangée {row} (« {wanted} ») : point {p:?} en {x},{y}, encre attendue {ink:?}"
                    ));
                }
            }
        }
    }
    // Sous la dernière rangée de texte, rien.
    let text_bottom = geometry.rows() * CELL_HEIGHT * geometry.scale();
    if (text_bottom..image.height).any(|y| (0..image.width).any(|x| pixel(x, y) != BLACK)) {
        return Err("écran : des points allumés sous la dernière rangée de texte".to_string());
    }
    Ok(())
}

/// Lit la capture `path` et la vérifie ([`check_screen`]).
pub fn check_screen_file(path: &Path, output: &str, check: &ScreenCheck) -> Result<(), String> {
    let ppm = std::fs::read(path)
        .map_err(|e| format!("capture d'écran {} illisible : {e}", path.display()))?;
    check_screen(&ppm, output, check)
}

#[cfg(test)]
mod tests {
    use basalte_screen::{Pixels, Style, draw_row};

    use super::*;

    /// Écran de test : ce que le noyau y dessinerait, rendu en PPM.
    struct Shot {
        geometry: Geometry,
        pixels: Vec<u32>,
    }

    impl Pixels for Shot {
        fn put(&mut self, index: usize, value: u32) {
            self.pixels[index] = value;
        }
    }

    impl Shot {
        fn new(width: u32, height: u32) -> Self {
            let geometry = Geometry::of_image(width, height).unwrap();
            Self {
                geometry,
                pixels: vec![0; geometry.pixels()],
            }
        }

        /// Dessine `plain` puis, en alerte, `alert`, comme le noyau.
        fn draw(&mut self, plain: &[&str], alert: &[&str]) -> &mut Self {
            let mut console = Console::new();
            console.attach(self.geometry);
            for (lines, style) in [(plain, Style::Plain), (alert, Style::Alert)] {
                console.set_style(style);
                for line in lines {
                    console.write(line.as_bytes(), self);
                    console.write(b"\n", self);
                }
            }
            self
        }

        fn status(&mut self, text: &str) -> &mut Self {
            let geometry = self.geometry;
            draw_row(
                &geometry,
                geometry.rows() - 1,
                text.as_bytes(),
                Style::Plain,
                self,
            );
            self
        }

        /// `Geometry::of_image` est au format RGB : octets croissants.
        fn ppm(&self) -> Vec<u8> {
            let g = &self.geometry;
            let mut out = format!("P6\n{} {}\n255\n", g.width(), g.height()).into_bytes();
            for p in &self.pixels {
                out.extend_from_slice(&p.to_le_bytes()[..3]);
            }
            out
        }
    }

    const BOOT: [&str; 4] = [
        "silex 1.2.3",
        "memory: 244 MiB usable",
        "user: init entered at 41 ms",
        SCREEN_HANDED,
    ];

    fn serial(lines: &[&str]) -> String {
        let mut out = String::from("BdsDxe: starting Boot0002\nloader: test kernel\n");
        for line in lines {
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    fn boot_check() -> ScreenCheck {
        ScreenCheck {
            after: "kernel: idle",
            kind: ScreenKind::BootThenStatus("status: checks passed, system at rest"),
            release: "",
        }
    }

    fn panic_check() -> ScreenCheck {
        ScreenCheck {
            after: "panic-hold: capture",
            kind: ScreenKind::Panic("panic-hold: waiting"),
            release: "g",
        }
    }

    #[test]
    fn a_ppm_is_read_and_its_defects_are_named() {
        let image = parse_ppm(b"P6\n2 1\n255\n\x01\x02\x03\x0a\x0b\x0c").unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        // Un point dont le premier octet est un blanc n'est pas mangé.
        assert_eq!(image.rgb, [[1, 2, 3], [0x0a, 0x0b, 0x0c]]);
        for bad in [
            &b"P5\n2 1\n255\n123456"[..],
            b"P6\n2 1\n65535\n123456",
            b"P6\n2 1\n255\n12345",
            b"P6\n2 1\n255\n1234567",
            b"P6\n2 x\n255\n123456",
            b"P6\n2",
            b"",
        ] {
            assert!(parse_ppm(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_boot_screen_must_show_the_kernel_lines_then_the_status_line() {
        let check = boot_check();
        let mut output = serial(&BOOT);
        // Lignes d'`init` après la remise : dans la sortie, pas à l'écran.
        output.push_str("init: started\nkernel: idle, every thread waiting without deadline\n");
        let mut shot = Shot::new(1280, 800);
        shot.draw(&BOOT, &[])
            .status("status: checks passed, system at rest");
        assert_eq!(check_screen(&shot.ppm(), &output, &check), Ok(()));
        // Sans la ligne d'état.
        let mut none = Shot::new(1280, 800);
        none.draw(&BOOT, &[]);
        let err = check_screen(&none.ppm(), &output, &check).unwrap_err();
        assert!(
            err.contains("rangée 49") && err.contains("au lieu de « status: checks"),
            "{err}"
        );
        // Une ligne du noyau manque à l'écran, ou diffère.
        let mut short = Shot::new(1280, 800);
        short
            .draw(&BOOT[..3], &[])
            .status("status: checks passed, system at rest");
        let err = check_screen(&short.ppm(), &output, &check).unwrap_err();
        assert!(
            err.contains("rangée 3 : «  » au lieu de « screen: handed to a service »"),
            "{err}"
        );
        let mut other = Shot::new(1280, 800);
        other
            .draw(
                &["silex 1.2.3", "memory: 245 MiB usable", BOOT[2], BOOT[3]],
                &[],
            )
            .status("status: checks passed, system at rest");
        let err = check_screen(&other.ppm(), &output, &check).unwrap_err();
        assert!(
            err.contains("rangée 1 : « memory: 245 MiB usable »"),
            "{err}"
        );
        // Une ligne de trop à l'écran (le noyau a continué d'y écrire).
        let mut more = Shot::new(1280, 800);
        more.draw(&[BOOT[0], BOOT[1], BOOT[2], BOOT[3], "init: started"], &[])
            .status("status: checks passed, system at rest");
        let err = check_screen(&more.ppm(), &output, &check).unwrap_err();
        assert!(
            err.contains("rangée 4 : « init: started » au lieu de «  »"),
            "{err}"
        );
        // Écran noir, écran illisible.
        let black = Shot::new(1280, 800);
        assert!(check_screen(&black.ppm(), &output, &check).is_err());
        let mut noise = Shot::new(1280, 800);
        noise
            .draw(&BOOT, &[])
            .status("status: checks passed, system at rest");
        noise.pixels[3 * 1280 + 1] ^= 0x00FF_FFFF;
        let err = check_screen(&noise.ppm(), &output, &check).unwrap_err();
        assert!(err.contains("rangée 0 : « \u{fffd}ilex 1.2.3 »"), "{err}");
        // Sortie série sans bannière, ou sans la remise.
        assert!(check_screen(&shot.ppm(), "loader\n", &check).is_err());
        let err = check_screen(&shot.ppm(), &serial(&BOOT[..3]), &check).unwrap_err();
        assert!(err.contains(SCREEN_HANDED), "{err}");
    }

    /// 0.41.0, 0.42.1 : noyau d'essai qui ne peint pas.
    #[test]
    fn an_untouched_screen_is_the_one_the_loader_left() {
        let check = ScreenCheck {
            after: "kernel: idle",
            kind: ScreenKind::Untouched(SCREEN_HANDED),
            release: "",
        };
        const LOADER: [&str; 2] = ["Démarrage de Silex...", "boot: measuring the clock"];
        let output = format!("\x1b[2J{}\n{}", LOADER.join("\n"), serial(&BOOT));
        let colour = |step: usize| {
            let (r, g, b) = MARK_COLOURS[step];
            u32::from_le_bytes([r, g, b, 0])
        };
        let paint = |shot: &mut Shot, step: usize, colour: u32| {
            let mark = handoff_mark(1280, 800, step).unwrap();
            for y in mark.y..mark.y + mark.side {
                shot.pixels[y * 1280 + mark.x..][..mark.side].fill(colour);
            }
        };
        // Ce qu'a laissé le chargeur : ses jalons, un texte gris.
        let loader = || {
            let mut shot = Shot::new(1280, 800);
            for (row, line) in LOADER.iter().enumerate() {
                for (col, _) in line.chars().enumerate().filter(|c| c.1 != ' ') {
                    let at = (165 + 19 * row) * 1280 + 320 + 8 * col;
                    shot.pixels[at + 1..at + 7].fill(0x0098_9898);
                }
            }
            for step in 0..MARK_KERNEL_ENTERED {
                paint(&mut shot, step, colour(step));
            }
            shot
        };
        let judge = |shot: &Shot| check_screen(&shot.ppm(), &output, &check);
        assert_eq!(judge(&loader()), Ok(()));
        // Effacé, en tout ou en partie.
        assert!(judge(&Shot::new(1280, 800)).is_err());
        let mut shot = loader();
        shot.pixels[..300 * 1280].fill(0);
        assert!(judge(&shot).unwrap_err().contains("texte"));
        // Un seul point gris, puis une ligne, puis un caractère de moins.
        shot.pixels[165 * 1280 + 321] = 0x0098_9898;
        assert!(judge(&shot).unwrap_err().contains("texte"));
        let mut shot = loader();
        shot.pixels[180 * 1280..200 * 1280].fill(0);
        assert!(judge(&shot).unwrap_err().contains("measuring"));
        let mut shot = loader();
        shot.pixels[165 * 1280 + 328..][..8].fill(0);
        assert!(judge(&shot).unwrap_err().contains("Démarrage"));
        let mut shot = loader();
        paint(&mut shot, 2, 0);
        assert!(judge(&shot).unwrap_err().contains("place 2"));
        // Un jalon du noyau, une ligne, un seul point.
        let mut shot = loader();
        paint(&mut shot, MARK_KERNEL_ENTERED, colour(MARK_KERNEL_ENTERED));
        assert!(judge(&shot).unwrap_err().contains("place 5"));
        let mut shot = loader();
        shot.draw(&["silex 1.2.3"], &[]);
        assert!(judge(&shot).unwrap_err().contains("point du noyau"));
        let mut shot = loader();
        shot.pixels[400 * 1280 + 7] = 0x00FF_FFFF;
        assert!(judge(&shot).unwrap_err().contains("(7, 400)"));
        // La dernière ligne attendue manque au port série.
        let short = output.replace(SCREEN_HANDED, "");
        assert!(check_screen(&loader().ppm(), &short, &check).is_err());
    }

    /// 0.7.13 : écran jamais pris, tout ce que dit le journal y est, les
    /// lignes d'`init` et des services comprises, en blanc.
    #[test]
    fn a_screen_nobody_took_shows_every_line_to_the_last_expected() {
        let check = ScreenCheck {
            after: "kernel: idle",
            kind: ScreenKind::Lines("kernel: idle"),
            release: "",
        };
        let lines = [
            "silex 1.2.3",
            "user: init entered at 41 ms",
            "init: started",
            "log-probe: ready",
            "kernel: idle",
        ];
        let mut output = serial(&lines);
        output.push_str("(qemu) screendump x.ppm\n");
        let mut shot = Shot::new(1280, 800);
        shot.draw(&lines, &[]);
        assert_eq!(check_screen(&shot.ppm(), &output, &check), Ok(()));
        // La ligne d'un service manque à l'écran.
        let mut short = Shot::new(1280, 800);
        short.draw(&[lines[0], lines[1], lines[2], lines[4]], &[]);
        let err = check_screen(&short.ppm(), &output, &check).unwrap_err();
        assert!(
            err.contains("rangée 3 : « kernel: idle » au lieu de « log-probe: ready »"),
            "{err}"
        );
        // Aucune rangée n'est en encre d'alerte.
        let mut alert = Shot::new(1280, 800);
        alert.draw(&lines[..4], &lines[4..]);
        let err = check_screen(&alert.ppm(), &output, &check).unwrap_err();
        assert!(err.contains("encre attendue"), "{err}");
    }

    #[test]
    fn the_boot_screen_is_checked_after_scrolling_and_wrapping() {
        // 640x480 : 60 rangées de 106 colonnes ; 70 lignes dont une de 150
        // caractères.
        let long = "x".repeat(150);
        let mut lines: Vec<String> = vec!["silex 1.2.3".to_string(), long];
        lines.extend((0..67).map(|i| format!("line {i}")));
        lines.push(SCREEN_HANDED.to_string());
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut shot = Shot::new(640, 480);
        shot.draw(&lines, &[])
            .status("status: checks passed, system at rest");
        assert_eq!(
            check_screen(&shot.ppm(), &serial(&lines), &boot_check()),
            Ok(())
        );
    }

    #[test]
    fn the_panic_screen_must_show_every_line_and_the_panic_in_alert_ink() {
        let check = panic_check();
        let plain = ["silex 1.2.3", "memory: 244 MiB usable"];
        let alert = [
            "panic: selftest",
            "  at kernel/src/main.rs:72",
            "panic-hold: waiting",
        ];
        let all: Vec<&str> = plain.iter().chain(&alert).copied().collect();
        let mut output = serial(&all);
        output.push_str("panic-hold: capture\n(qemu) screendump x.ppm\n");
        let mut shot = Shot::new(1280, 800);
        shot.draw(&plain, &alert);
        assert_eq!(check_screen(&shot.ppm(), &output, &check), Ok(()));
        // Panique en blanc : refusée ; ligne ordinaire en alerte : refusée.
        let mut white = Shot::new(1280, 800);
        white.draw(&all, &[]);
        let err = check_screen(&white.ppm(), &output, &check).unwrap_err();
        assert!(
            err.contains("rangée 2") && err.contains("encre attendue"),
            "{err}"
        );
        let mut red = Shot::new(1280, 800);
        red.draw(&[], &all);
        let err = check_screen(&red.ppm(), &output, &check).unwrap_err();
        assert!(
            err.contains("rangée 0") && err.contains("encre attendue"),
            "{err}"
        );
        // Rouge et bleu inversés (format de points mal lu).
        let mut swapped = Shot::new(1280, 800);
        swapped.draw(&plain, &alert);
        for p in &mut swapped.pixels {
            *p = (*p & 0xFF00) | (*p >> 16 & 0xFF) | (*p & 0xFF) << 16;
        }
        assert!(check_screen(&swapped.ppm(), &output, &check).is_err());
        // Panique absente de l'écran.
        let mut none = Shot::new(1280, 800);
        none.draw(&plain, &[]);
        assert!(check_screen(&none.ppm(), &output, &check).is_err());
        // Sortie sans panique : rien à vérifier, donc un échec.
        let quiet = serial(&["silex 1.2.3", "panic-hold: waiting"]);
        let err = check_screen(&shot.ppm(), &quiet, &check).unwrap_err();
        assert!(err.contains("panic:"), "{err}");
    }

    #[test]
    fn points_below_the_text_grid_are_refused() {
        // 1280x805 : 50 rangées de 16 points, 5 lignes de points en trop.
        let mut shot = Shot::new(1280, 805);
        shot.draw(&BOOT, &[])
            .status("status: checks passed, system at rest");
        let output = serial(&BOOT);
        assert_eq!(check_screen(&shot.ppm(), &output, &boot_check()), Ok(()));
        shot.pixels[802 * 1280 + 7] = 0x00FF_FFFF;
        let err = check_screen(&shot.ppm(), &output, &boot_check()).unwrap_err();
        assert!(err.contains("sous la dernière rangée"), "{err}");
    }
}
