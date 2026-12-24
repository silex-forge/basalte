//! Service sans `stats` du scénario `stats` (0.32.0) : il tient son
//! journal de service et rien d'autre ; aucune de ses poignées ne lit les
//! statistiques du système.
#![no_std]
#![no_main]

use basalte_sys::{
    STATS_CPU, STATS_KERNEL, STATS_MEMORY, STATS_PROCESSES, debug_write, process_exit, stats_read,
};

#[used]
static TEST_BUILD: [u8; 31] = *b"BASALTE-TEST-BUILD: stats-blind";

#[unsafe(no_mangle)]
extern "C" fn basalte_main(_word: u64) -> ! {
    let blind = (0..64u64).all(|h| {
        [STATS_CPU, STATS_MEMORY, STATS_PROCESSES, STATS_KERNEL]
            .iter()
            .all(|page| stats_read(h, *page, 0).is_err())
    });
    let line: &[u8] = if blind {
        b"stats-blind: no handle reads the statistics\n"
    } else {
        b"stats-blind: FAILED (a handle reads the statistics)\n"
    };
    let _ = debug_write(line);
    process_exit(if blind { 0 } else { 1 })
}
