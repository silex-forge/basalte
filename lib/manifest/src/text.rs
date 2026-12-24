//! Forme texte du manifeste (sous-ensemble du format de l'étape 3, 6.1),
//! lue seulement par `xtask`, sans allocation.
//!
//! ```text
//! # commentaire jusqu'à la fin de la ligne
//! [system]
//! reserve = 64M
//!
//! [pong]
//! source = boot:pong
//! caps = [receive]
//! quota = 1M
//! restart = 5/30s
//!
//! [ping]
//! source = boot:ping
//! after = [pong]
//! caps = [endpoint:pong]
//! quota = rest:100%
//! priority = service
//! budget = 20ms/100ms
//! restart = never
//! role = check
//! ```
//!
//! Tailles : `<n>K`, `<n>M`, `<n>G` (multiple de 4 Kio) ; durées :
//! `<n>ns`, `us`, `ms`, `s`, `m`. Genres de capacités : `receive`,
//! `endpoint:<service>`, `registry:<classes>` (vers `devmgr`, masque
//! décimal ou `0x…`), `acpi`, `device-root`, `dma`, `irq-root`,
//! `framebuffer`, `boot-image`, `kernel-log`, `log`, `power`, `smbios`,
//! `ports:<premier>+<nombre>`, `irq:<ligne>`, `boot-entry:<entrée>`
//! (0.29.0 : une seule entrée de l'image, par son nom), `peer:<service>`
//! (0.37.0 : l'indice de ce service, sans poignée), `log-read`
//! (0.31.0 : relire le journal du noyau), `stats` (0.32.0 : statistiques
//! du système). Suffixe `+give` (0.13.0),
//! pour `log`, `endpoint:<service>`, `boot-image` (0.17.0) et
//! `boot-entry:<entrée>` (0.37.0) seulement : capacité transmissible
//! (`init` la donne avec `DUPLICATE`, l'image et ses entrées aussi avec
//! `TRANSFER`). Suffixe `+tag` (0.14.0), pour
//! `receive` seulement : le service étiquette des poignées sur son point
//! de réception (`init` y ajoute `SEND`, `DUPLICATE`, `TRANSFER`).
//! `log:rate=<n>K` (0.14.0) : journal au débit de `n` Kio par seconde, du
//! défaut du noyau à son plafond (`LOG_RATE_MAX`). Les services sont rangés dans l'ordre de
//! lancement : chacun après ceux qu'il suit (`after`), sinon dans l'ordre
//! écrit.

use crate::{
    Band, BuildError, Cap, MAX_CAPS, MAX_SERVICES, Manifest, Quota, Restart, Service, valid_name,
};

/// Ce qu'une section de service a déclaré, avant le tri.
#[derive(Clone, Copy)]
struct Draft {
    service: Service,
    /// Clés vues (bit par clé de [`KEYS`]).
    seen: u8,
    line: usize,
}

const KEYS: [&str; 8] = [
    "source", "after", "caps", "quota", "priority", "budget", "restart", "role",
];

/// Lignes utiles : (numéro à partir de 1, texte sans commentaire ni
/// espaces autour), vides omises.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines().enumerate().filter_map(|(i, l)| {
        let l = l.split('#').next().unwrap_or("").trim();
        (!l.is_empty()).then_some((i + 1, l))
    })
}

fn section(l: &str) -> Option<&str> {
    l.strip_prefix('[')?.strip_suffix(']').map(str::trim)
}

/// Lit `text` ; erreurs de syntaxe et de valeur nommées par leur ligne,
/// puis [`Manifest::validate`] sans l'image (la construction la refait
/// avec les sources).
pub fn parse(text: &str) -> Result<Manifest, BuildError> {
    // Premier passage : les noms de services, pour les références en
    // avant dans `after` et `endpoint:`.
    let mut names: [&str; MAX_SERVICES] = [""; MAX_SERVICES];
    let mut count = 0;
    let mut system = false;
    for (line, l) in lines(text) {
        let Some(name) = section(l) else {
            continue;
        };
        if name == "system" {
            if system {
                return Err(BuildError::BadSection { line });
            }
            system = true;
            continue;
        }
        if !valid_name(name) || names[..count].contains(&name) {
            return Err(BuildError::BadSection { line });
        }
        if count == MAX_SERVICES {
            return Err(BuildError::TooManyServices);
        }
        names[count] = name;
        count += 1;
    }
    let names = &names[..count];
    let index_of = |name: &str, line: usize| {
        names
            .iter()
            .position(|n| *n == name)
            .ok_or(BuildError::UnknownService { line })
    };
    let mut drafts = [Draft {
        service: Service::EMPTY,
        seen: 0,
        line: 0,
    }; MAX_SERVICES];
    let mut reserve = None;
    // Section courante : `None` avant la première, `Some(None)` pour
    // `[system]`, `Some(Some(i))` pour le service `i`.
    let mut current: Option<Option<usize>> = None;
    for (line, l) in lines(text) {
        if let Some(name) = section(l) {
            current = Some(if name == "system" {
                None
            } else {
                let i = index_of(name, line)?;
                drafts[i].service.set_name(name);
                drafts[i].line = line;
                Some(i)
            });
            continue;
        }
        let (key, value) = l.split_once('=').ok_or(BuildError::Syntax { line })?;
        let (key, value) = (key.trim(), value.trim());
        let bad = BuildError::BadValue { line };
        match current {
            None => return Err(BuildError::OutsideSection { line }),
            Some(None) => {
                if key != "reserve" {
                    return Err(BuildError::UnknownKey { line });
                }
                if reserve.is_some() {
                    return Err(BuildError::DuplicateKey { line });
                }
                reserve = Some(size_pages(value).ok_or(bad)?);
            }
            Some(Some(i)) => {
                let k = KEYS
                    .iter()
                    .position(|k| *k == key)
                    .ok_or(BuildError::UnknownKey { line })?;
                let d = &mut drafts[i];
                if d.seen & (1 << k) != 0 {
                    return Err(BuildError::DuplicateKey { line });
                }
                d.seen |= 1 << k;
                let s = &mut d.service;
                match key {
                    "source" => {
                        let entry = value.strip_prefix("boot:").ok_or(bad)?;
                        if !s.set_source(entry) {
                            return Err(bad);
                        }
                    }
                    "after" => {
                        for name in list(value).ok_or(bad)? {
                            s.after |= 1 << index_of(name, line)?;
                        }
                    }
                    "caps" => {
                        for word in list(value).ok_or(bad)? {
                            let (word, flags) = if let Some(w) = word.strip_suffix("+give") {
                                (w, crate::CAP_GIVE)
                            } else if let Some(w) = word.strip_suffix("+tag") {
                                (w, crate::CAP_TAG)
                            } else {
                                (word, 0)
                            };
                            let (cap, rate) = match word.strip_prefix("log:rate=") {
                                Some(r) => (Cap::Log, log_rate(r).ok_or(bad)?),
                                None => (cap(word, line, &index_of)?, 0),
                            };
                            if s.caps().contains(&cap) || s.caps().len() == MAX_CAPS {
                                return Err(BuildError::TooManyCaps { index: i });
                            }
                            if !s.push_cap_flags(cap, flags)
                                || (cap == Cap::Log && !s.set_log_rate(rate))
                            {
                                return Err(bad);
                            }
                        }
                    }
                    "quota" => s.quota = quota(value).ok_or(bad)?,
                    "priority" => {
                        s.band = match value {
                            "kernel" => Band::Kernel,
                            "service" => Band::Service,
                            "session" => Band::Session,
                            "app" => Band::App,
                            _ => return Err(bad),
                        }
                    }
                    "budget" => {
                        let (t, p) = value.split_once('/').ok_or(bad)?;
                        s.budget = Some((
                            duration_ns(t.trim()).ok_or(bad)?,
                            duration_ns(p.trim()).ok_or(bad)?,
                        ));
                    }
                    "restart" => {
                        s.restart = if value == "never" {
                            Restart::Never
                        } else {
                            let (n, w) = value.split_once('/').ok_or(bad)?;
                            Restart::Window {
                                count: n.trim().parse().map_err(|_| bad)?,
                                window_ns: duration_ns(w.trim()).ok_or(bad)?,
                            }
                        }
                    }
                    "role" => {
                        if value != "check" {
                            return Err(bad);
                        }
                        s.check = true;
                    }
                    _ => unreachable!("clé de KEYS"),
                }
            }
        }
    }
    let reserve = reserve.ok_or(BuildError::NoReserve)?;
    for (index, d) in drafts[..count].iter().enumerate() {
        let has = |k: &str| d.seen & (1 << KEYS.iter().position(|x| *x == k).unwrap_or(0)) != 0;
        if !has("source") {
            return Err(BuildError::NoSource { index });
        }
        if !has("restart") {
            return Err(BuildError::NoRestart { index });
        }
        if !has("quota") {
            return Err(BuildError::NoQuota { index });
        }
    }
    let manifest = sorted(&drafts[..count], reserve)?;
    manifest.validate(None)?;
    Ok(manifest)
}

/// Range les services dans l'ordre de lancement (tri topologique de
/// `after`, le plus petit indice écrit d'abord) et renumérote `after` et
/// les cibles des capacités.
fn sorted(drafts: &[Draft], reserve: u64) -> Result<Manifest, BuildError> {
    let n = drafts.len();
    let mut order = [0usize; MAX_SERVICES];
    let mut rank = [usize::MAX; MAX_SERVICES];
    let mut placed = 0u64;
    for (slot, at) in order[..n].iter_mut().enumerate() {
        let next = (0..n)
            .find(|&i| placed & (1 << i) == 0 && drafts[i].service.after & !placed == 0)
            .ok_or(BuildError::Cycle)?;
        placed |= 1 << next;
        *at = next;
        rank[next] = slot;
    }
    let remap = |mask: u64| {
        (0..n)
            .filter(|i| mask & (1 << i) != 0)
            .fold(0, |m, i| m | 1 << rank[i])
    };
    let mut m = Manifest::EMPTY;
    m.reserve = reserve;
    m.count = n;
    for (slot, &i) in order[..n].iter().enumerate() {
        let mut s = drafts[i].service;
        s.after = remap(s.after);
        for c in s.caps[..s.cap_count as usize].iter_mut() {
            *c = match *c {
                Cap::Endpoint(t) => Cap::Endpoint(rank[usize::from(t)] as u8),
                Cap::Peer(t, tag) => Cap::Peer(rank[usize::from(t)] as u8, tag),
                Cap::Registry(t, classes) => Cap::Registry(rank[usize::from(t)] as u8, classes),
                other => other,
            };
        }
        m.services[slot] = s;
    }
    Ok(m)
}

/// Éléments d'une liste `[a, b, …]` (vide permis).
fn list(value: &str) -> Option<impl Iterator<Item = &str>> {
    let inner = value.strip_prefix('[')?.strip_suffix(']')?.trim();
    let mut items = inner.split(',').map(str::trim).peekable();
    if inner.is_empty() {
        items.next();
    }
    let ok = inner.is_empty() || inner.split(',').all(|w| !w.trim().is_empty());
    ok.then_some(items)
}

fn cap(
    word: &str,
    line: usize,
    index_of: &dyn Fn(&str, usize) -> Result<usize, BuildError>,
) -> Result<Cap, BuildError> {
    let bad = BuildError::BadValue { line };
    if let Some(range) = word.strip_prefix("ports:") {
        let (first, count) = range.split_once('+').ok_or(bad)?;
        let port = |s: &str| number(s).and_then(|n| u16::try_from(n).ok()).ok_or(bad);
        return Ok(Cap::Ports(port(first)?, port(count)?));
    }
    if let Some(irq) = word.strip_prefix("irq:") {
        return Ok(Cap::Irq(
            number(irq).and_then(|n| u8::try_from(n).ok()).ok_or(bad)?,
        ));
    }
    if let Some(entry) = word.strip_prefix("boot-entry:") {
        return crate::valid_source(entry)
            .then(|| Cap::BootEntry(crate::entry_tag(entry)))
            .ok_or(bad);
    }
    if let Some(name) = word.strip_prefix("endpoint:") {
        return Ok(Cap::Endpoint(index_of(name, line)? as u8));
    }
    if let Some(name) = word.strip_prefix("peer:") {
        return Ok(Cap::Peer(
            index_of(name, line)? as u8,
            crate::entry_tag(name),
        ));
    }
    if let Some(classes) = word.strip_prefix("registry:") {
        let classes = number(classes).and_then(|c| u32::try_from(c).ok());
        let classes = classes
            .filter(|c| *c != 0)
            .ok_or(BuildError::BadValue { line })?;
        return Ok(Cap::Registry(index_of("devmgr", line)? as u8, classes));
    }
    Ok(match word {
        "receive" => Cap::Receive,
        "acpi" => Cap::Acpi,
        "device-root" => Cap::DeviceRoot,
        "dma" => Cap::Dma,
        "irq-root" => Cap::IrqRoot,
        "framebuffer" => Cap::Framebuffer,
        "boot-image" => Cap::BootImage,
        "kernel-log" => Cap::KernelLog,
        "log" => Cap::Log,
        "log-read" => Cap::LogRead,
        "stats" => Cap::Stats,
        "power" => Cap::Power,
        "smbios" => Cap::Smbios,
        "clock" => Cap::Clock,
        _ => return Err(BuildError::UnknownCap { line }),
    })
}

/// Débit d'un journal : `<n>K` (Kio par seconde) ou un nombre d'octets par
/// seconde ; la borne est vérifiée par `set_log_rate`. 0 est refusé ici :
/// le défaut s'écrit `log`.
fn log_rate(s: &str) -> Option<u64> {
    let rate = match s.strip_suffix('K') {
        Some(k) => k.parse::<u64>().ok()?.checked_mul(1024)?,
        None => s.parse().ok()?,
    };
    (rate != 0).then_some(rate)
}

/// Entier décimal ou `0x…`.
fn number(s: &str) -> Option<u64> {
    match s.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => s.parse().ok(),
    }
}

/// `<n>K|M|G` en pages, multiple de 4 Kio, non nul.
fn size_pages(s: &str) -> Option<u64> {
    let (digits, unit) = s.split_at(s.len().checked_sub(1)?);
    let shift = match unit {
        "K" => 10,
        "M" => 20,
        "G" => 30,
        _ => return None,
    };
    let n: u64 = digits.parse().ok()?;
    let bytes = n.checked_mul(1 << shift)?;
    (bytes != 0 && bytes.is_multiple_of(4096)).then_some(bytes / 4096)
}

/// `rest:<p>%` (1 à 100) ou une taille.
fn quota(s: &str) -> Option<Quota> {
    if let Some(p) = s.strip_prefix("rest:") {
        let pct: u8 = p.strip_suffix('%')?.parse().ok()?;
        return (1..=100).contains(&pct).then_some(Quota::Rest(pct));
    }
    size_pages(s).map(Quota::Pages)
}

/// `<n>ns|us|ms|s|m` en nanosecondes.
fn duration_ns(s: &str) -> Option<u64> {
    let at = s.find(|c: char| !c.is_ascii_digit())?;
    let (digits, unit) = s.split_at(at);
    let scale: u64 = match unit {
        "ns" => 1,
        "us" => 1_000,
        "ms" => 1_000_000,
        "s" => 1_000_000_000,
        "m" => 60_000_000_000,
        _ => return None,
    };
    digits.parse::<u64>().ok()?.checked_mul(scale)
}

#[cfg(test)]
pub(crate) fn duration_for_tests(s: &str) -> Option<u64> {
    duration_ns(s)
}
