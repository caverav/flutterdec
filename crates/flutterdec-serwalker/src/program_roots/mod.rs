pub mod structs;

#[cfg(test)]
mod tests;

use structs::{DispatchTable, DispatchTableEntry, FieldTable, ObjectStore};

use anyhow::Context;
use serde::Deserialize;

use crate::{
    profile_reader::{profile::DataProfile, profile_json_dictionary::UNIFIED_ROOTS},
    stream::Stream,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnifiedRootsRecipe {
    refs_before_stubs: usize,
    stubs: Vec<String>,
    refs_after_stubs: usize,
}

/// The roots that `ProgramDeserializationRoots::ReadRoots` reads before the
/// ObjectStore since Dart 3.13: one ref per entry of `Roots`, then one per
/// predefined class. Returns the VM stub handles, named as the profile spells them.
pub fn parse_unified_roots(
    stream: &mut Stream,
    profile: &DataProfile,
    num_objects: u64,
) -> anyhow::Result<Vec<(String, u32)>> {
    let recipe = profile
        .parsing_operations
        .get(UNIFIED_ROOTS)
        .ok_or_else(|| anyhow::anyhow!("profile has no {UNIFIED_ROOTS} recipe"))?;
    let recipe = UnifiedRootsRecipe::deserialize(recipe)
        .with_context(|| format!("decode the {UNIFIED_ROOTS} recipe"))?;
    let mut read_root = || {
        let reference = stream.read_ref_id()?;
        anyhow::ensure!(
            (1..=num_objects).contains(&u64::from(reference)),
            "root reference {reference} is outside 1..={num_objects}"
        );
        Ok(reference)
    };

    for _ in 0..recipe.refs_before_stubs {
        read_root()?;
    }
    let stubs = recipe
        .stubs
        .into_iter()
        .map(|name| Ok((name, read_root()?)))
        .collect::<anyhow::Result<_>>()?;
    for _ in 0..recipe.refs_after_stubs {
        read_root()?;
    }
    Ok(stubs)
}

pub fn parse_object_store(
    stream: &mut Stream,
    profile: &DataProfile,
) -> anyhow::Result<ObjectStore> {
    ObjectStore::read(stream, profile)
}

pub fn parse_field_table(stream: &mut Stream) -> anyhow::Result<FieldTable> {
    let mut field_table = FieldTable::default();
    let table_length = stream.read_unsigned()?;

    // extremely unlikely but one never knows
    field_table.length = table_length.try_into().map_err(|_| {
        anyhow::anyhow!(
            "field table of length {} does not fit in usize",
            table_length
        )
    })?;

    for _ in 0..table_length {
        let refid = stream.read_ref_id()?;
        field_table.field_refs.push(refid);
    }

    Ok(field_table)
}

pub fn parse_dispatch_table(stream: &mut Stream) -> anyhow::Result<DispatchTable> {
    const RECENT_COUNT: usize = 1 << 6;
    const RECENT_MASK: usize = RECENT_COUNT - 1;
    const MAX_REPEAT: i64 = RECENT_COUNT as i64 - 1;
    const RECENT_MIN: i64 = -(RECENT_COUNT as i64);
    const INDEX_BASE: i64 = MAX_REPEAT + 1;

    let encoded_length = stream.read_unsigned()?;
    let length: usize = encoded_length.try_into().map_err(|_| {
        anyhow::anyhow!("dispatch table of length {encoded_length} does not fit in usize")
    })?;

    // for an empty table, the serializer writes only its length.
    if length == 0 {
        return Ok(DispatchTable::default());
    }

    let reference = stream.read_unsigned()?;
    let first_code_ref = reference.try_into().map_err(|_| {
        anyhow::anyhow!("first Code-cluster reference {reference} does not fit in u32")
    })?;

    let mut table = DispatchTable {
        first_code_ref: Some(first_code_ref),
        // dont reserve from an untrusted claimed length before consuming
        // entries, same thing as FieldTable parsing.
        entries: Vec::new(),
    };
    let mut previous = DispatchTableEntry::Invalid;
    let mut recent: [Option<DispatchTableEntry>; RECENT_COUNT] = [None; RECENT_COUNT];
    let mut recent_index = 0;
    let mut repeat_remaining = 0usize;

    while table.entries.len() < length {
        if repeat_remaining != 0 {
            table.entries.push(previous);
            repeat_remaining -= 1;
            continue;
        }

        let encoded = stream.read()? as i64;
        match encoded {
            0 => previous = DispatchTableEntry::Invalid,
            RECENT_MIN..=-1 => {
                let slot = (!encoded) as usize;
                previous = recent[slot].ok_or_else(|| {
                    anyhow::anyhow!(
                        "dispatch table recent-entry reference {slot} appears before it is defined"
                    )
                })?;
            }
            1..=MAX_REPEAT => {
                repeat_remaining = (encoded - 1) as usize;
            }
            _ => {
                let code_index = (encoded - INDEX_BASE) as u64;
                previous = DispatchTableEntry::CodeIndex(code_index);
                recent[recent_index] = Some(previous);
                recent_index = (recent_index + 1) & RECENT_MASK;
            }
        }
        table.entries.push(previous);
    }

    if repeat_remaining != 0 {
        anyhow::bail!(
            "dispatch table repeat encoding exceeds its declared length by {repeat_remaining} entries"
        );
    }

    Ok(table)
}
