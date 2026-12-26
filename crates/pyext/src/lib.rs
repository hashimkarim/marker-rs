//! Python behaviour that the port has to reproduce exactly.

pub mod difflib;
pub mod env;
pub mod log;
mod num;
mod text;
mod unicode_data;

pub use num::*;
pub use text::*;

/// The order in which CPython iterates `{*range(n)} - other`, given the
/// numbers that remain, in rising order, and the sizes of both sets.
pub fn set_difference_order(rest: &[usize], len: usize, other_len: usize) -> Vec<usize> {
    if len >> 2 > other_len {
        // CPython copies the range and removes the others, which keeps it
        // in order.
        return rest.to_vec();
    }
    const PROBES: usize = 9;
    let insert = |table: &mut Vec<Option<usize>>, value: usize| {
        let mask = table.len() - 1;
        let (mut i, mut perturb) = (value & mask, value);
        loop {
            let last = if i + PROBES <= mask { i + PROBES } else { i };
            if let Some(slot) = (i..=last).find(|&k| table[k].is_none()) {
                table[slot] = Some(value);
                return;
            }
            perturb >>= 5;
            i = (i * 5 + 1 + perturb) & mask;
        }
    };
    let mut table = vec![None; 8];
    for (used, value) in (1..).zip(rest) {
        insert(&mut table, *value);
        if used * 5 >= (table.len() - 1) * 3 {
            let wanted = if used > 50000 { used * 2 } else { used * 4 };
            let mut grown = vec![None; (wanted + 1).next_power_of_two()];
            table.iter().flatten().for_each(|v| insert(&mut grown, *v));
            table = grown;
        }
    }
    table.into_iter().flatten().collect()
}
