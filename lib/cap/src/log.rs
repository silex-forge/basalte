//! Journaux de service (0.7.13). Seule la racine permet d'en créer un ;
//! elle-même ne s'écrit pas. Un journal porte le nom donné à sa création
//! et un débit borné, qui lui appartient : un double de la poignée n'y
//! gagne rien. Le texte n'est pas ici : l'appelant du noyau le copie et
//! l'écrit quand [`Kernel::sys_log_write`] accepte la ligne.

use basalte_abi::{
    BUFFER_DATA, INIT_LOG_ROOT, LOG_BURST_BYTES, LOG_BYTES_PER_SECOND, LOG_LINE_COST, LOG_LINE_MAX,
    LOG_NAME_MAX, LOG_RATE_MAX, MESSAGE_MAX_BYTES, ObjectType, Rights,
};

use crate::layout::*;
use crate::{Error, Kernel, Machine, ProcessRef, ThreadRef};

/// Ligne acceptée : sous quel nom l'écrire, et combien de lignes du même
/// journal ont été refusées depuis la précédente.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogLine {
    name: [u8; 16],
    pub dropped: u16,
}

impl LogLine {
    /// Nom du journal.
    pub fn name(&self) -> &[u8] {
        let len = self.name.iter().position(|b| *b == 0).unwrap_or(16);
        &self.name[..len]
    }
}

/// Nom de service : minuscules, chiffres et tirets, sans tiret en tête.
/// Ni espace, ni deux-points, ni fin de ligne : un nom n'imite pas une
/// autre ligne du journal.
pub(crate) fn valid_name(name: &[u8]) -> bool {
    (1..=LOG_NAME_MAX as usize).contains(&name.len())
        && name[0] != b'-'
        && name
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Rafale d'un journal au débit `rate` : deux secondes de débit
/// ([`LOG_BURST_BYTES`] au défaut) ; tient dans les 16 bits de l'état
/// jusqu'à [`LOG_RATE_MAX`].
const fn burst(rate: u64) -> u64 {
    2 * rate
}

const _: () = assert!(burst(LOG_BYTES_PER_SECOND) == LOG_BURST_BYTES);
const _: () = assert!(burst(LOG_RATE_MAX) <= 0xFFFF);

impl<M: Machine> Kernel<M> {
    /// Pose la racine des journaux à son indice de départ, avec `MANAGE`
    /// (créer des journaux), `READ` (relire le journal du noyau, 0.31.0) et
    /// `DUPLICATE` (en donner la lecture seule).
    pub fn install_log_root(&mut self) -> Result<(), Error> {
        let obj = self.new_object(self.root, L_SIZE, ObjectType::Log, KIND_LOG_ROOT)?;
        self.hold(obj);
        let placed = self.insert_at(
            self.root,
            u64::from(INIT_LOG_ROOT),
            obj,
            ObjectType::Log,
            // `READ` et `DUPLICATE` (0.31.0) : `init` relit le journal et en
            // donne la lecture seule (`log-read`).
            Rights::MANAGE | Rights::READ | Rights::DUPLICATE,
        );
        self.unless_placed(obj, placed)
    }

    /// `log_create(racine, nom)` (74) : journal neuf au nom `name`, payé
    /// par l'appelant, rafale pleine.
    pub fn sys_log_create(
        &mut self,
        caller: &ProcessRef,
        root: u64,
        name: &[u8],
    ) -> Result<u64, Error> {
        self.sys_log_create_rate(caller, root, name, 0)
    }

    /// `log_create(racine, nom, longueur, débit)` (74, 0.14.0, A23) :
    /// comme [`Kernel::sys_log_create`], au débit `rate` octets par seconde
    /// (0 : [`LOG_BYTES_PER_SECOND`]), de ce défaut à [`LOG_RATE_MAX`]
    /// (`InvalidArgument` hors de là) ; rafale de deux secondes de débit.
    pub fn sys_log_create_rate(
        &mut self,
        caller: &ProcessRef,
        root: u64,
        name: &[u8],
        rate: u64,
    ) -> Result<u64, Error> {
        let rate = match rate {
            0 => LOG_BYTES_PER_SECOND,
            r if (LOG_BYTES_PER_SECOND..=LOG_RATE_MAX).contains(&r) => r,
            _ => return Err(Error::InvalidArgument),
        };
        let caller = self.live(caller)?;
        let cap = self.find_as(caller, root, ObjectType::Log, Rights::MANAGE)?;
        if self.kind(cap.object) != KIND_LOG_ROOT {
            return Err(Error::AccessDenied);
        }
        if !valid_name(name) {
            return Err(Error::InvalidArgument);
        }
        let mut padded = [0u8; 16];
        padded[..name.len()].copy_from_slice(name);
        let word = |at: usize| {
            let mut w = [0u8; 8];
            w.copy_from_slice(&padded[at..at + 8]);
            u64::from_le_bytes(w)
        };
        let obj = self.new_object(caller, L_SIZE, ObjectType::Log, 0)?;
        self.w(obj + L_NAME, word(0));
        self.w(obj + L_NAME + 8, word(8));
        self.w(obj + L_RATE, rate);
        self.w(obj + L_STATE, burst(rate));
        self.handle_for(caller, obj, ObjectType::Log)
    }

    /// `log_write(journal, texte, longueur)` (75), sans le texte : débite
    /// une ligne de `len` octets à l'instant `now_ns`. `Busy` quand le
    /// débit est épuisé : la ligne est comptée, et la prochaine acceptée
    /// le dira ([`LogLine::dropped`]).
    pub fn sys_log_write(
        &mut self,
        caller: &ProcessRef,
        h: u64,
        len: u64,
        now_ns: u64,
    ) -> Result<LogLine, Error> {
        let obj = self
            .find_as(self.live(caller)?, h, ObjectType::Log, Rights::WRITE)?
            .object;
        if self.kind(obj) != 0 {
            return Err(Error::AccessDenied);
        }
        if !(1..=LOG_LINE_MAX).contains(&len) {
            return Err(Error::InvalidArgument);
        }
        let state = self.r(obj + L_STATE);
        let (mut tokens, mut dropped, last) = (state & 0xFFFF, state >> 16 & 0xFFFF, state >> 32);
        // Millisecondes modulo 2³² : l'écart reste juste tant qu'il est
        // sous 49 jours ; au-delà il est sous-estimé, jamais surestimé.
        let now = (now_ns / 1_000_000) & 0xFFFF_FFFF;
        let elapsed = now.wrapping_sub(last) & 0xFFFF_FFFF;
        let rate = self.r(obj + L_RATE);
        let gained = elapsed.saturating_mul(rate) / 1000;
        // À la milliseconde : un écart nul ne rapporte rien et ne déplace
        // pas l'instant.
        let last = now;
        tokens = (tokens + gained).min(burst(rate));
        let cost = len + LOG_LINE_COST;
        let accepted = tokens >= cost;
        let reported = dropped;
        if accepted {
            tokens -= cost;
            dropped = 0;
        } else {
            dropped = (dropped + 1).min(0xFFFF);
        }
        self.w(obj + L_STATE, tokens | dropped << 16 | last << 32);
        if !accepted {
            return Err(Error::Busy);
        }
        let mut name = [0u8; 16];
        name[..8].copy_from_slice(&self.r(obj + L_NAME).to_le_bytes());
        name[8..].copy_from_slice(&self.r(obj + L_NAME + 8).to_le_bytes());
        Ok(LogLine {
            name,
            dropped: reported as u16,
        })
    }

    /// `log_read(racine, curseur)` (79, 0.31.0) : la racine des journaux
    /// avec `READ` (un journal de service, que son service écrit, ne lit
    /// rien : `AccessDenied`), tampon de messages déclaré (`BadState`).
    /// `read` (le noyau : son journal, sous son verrou) copie au plus
    /// [`MESSAGE_MAX_BYTES`] octets à partir du curseur et rend (octets,
    /// curseur suivant, octets perdus), ou `None` pour un curseur au-delà
    /// de ce qui a été écrit (`InvalidArgument`) ; les octets vont au début
    /// du tampon. Le journal ne connaît pas ses lecteurs : chacun tient son
    /// curseur, l'écrivain n'attend jamais qu'on le lise.
    pub fn sys_log_read(
        &mut self,
        caller: &ProcessRef,
        t: &ThreadRef,
        h: u64,
        read: impl FnOnce(&mut [u8; MESSAGE_MAX_BYTES as usize]) -> Option<(u64, u64, u64)>,
    ) -> Result<(u64, u64, u64), Error> {
        let cap = self.find_as(self.live(caller)?, h, ObjectType::Log, Rights::READ)?;
        if self.kind(cap.object) != KIND_LOG_ROOT {
            return Err(Error::AccessDenied);
        }
        let frame = match self.r(t.0 + T_MSG_FRAME) {
            0 => return Err(Error::BadState),
            frame => frame,
        };
        let mut bytes = [0u8; MESSAGE_MAX_BYTES as usize];
        let got = read(&mut bytes).ok_or(Error::InvalidArgument)?;
        for (i, word) in bytes.chunks_exact(8).enumerate() {
            let mut w = [0u8; 8];
            w.copy_from_slice(word);
            self.w(frame + BUFFER_DATA + 8 * i as u64, u64::from_le_bytes(w));
        }
        Ok(got)
    }
}
