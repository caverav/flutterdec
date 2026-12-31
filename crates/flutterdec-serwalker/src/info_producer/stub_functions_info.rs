//! Model records for the code bodies of the root unit that no `Function` object
//! owns.
//!
//! The Code cluster holds more bodies than the Function cluster names, and only two
//! kinds of them have a name in the snapshot. Each one becomes a `Code` record and
//! a `Function` record that points at it:
//!
//! 1. Runtime stubs. The roots keep one slot per stub (`allocate_array_stub`,
//!    `write_barrier_wrappers_stub`, and so on): the ObjectStore through Dart 3.12,
//!    the VM's `Roots` since 3.13. In this module an ObjectStore slot is either. A
//!    Code object that a slot references is that stub. The slot name is the
//!    profile's label for a slot the snapshot fills, not a string of the snapshot,
//!    so the name is `Derived`. Two slots that reference the same Code leave the
//!    name ambiguous: the record has no name and an extension lists the slots.
//! 2. Allocation stubs. In the VM `Code::IsAllocationStubCode()` is exactly "the
//!    owner is a Class", and that class is the one the stub allocates. The name is
//!    `allocate_<class name>`, with the class name as the model's Class record
//!    spells it, so a class the model does not have gives no name and no owner.
//!    A body that an ObjectStore slot references and a class owns has no name
//!    either, however many slots reference it and whether or not the model has
//!    the class.
//!
//! Every other Code object without a Function has no name in the snapshot and is
//! not reported here: code owned by a `Type` object, code owned by an object of any
//! other class, and code with a null owner that no ObjectStore slot references. The
//! code of a Function that the compiler dropped is in `functions_info`.

use crate::cluster::CodeCluster;
use crate::constants::ClassKind;
use crate::info_producer::functions_info::{code_body_at, code_entry_points, code_record};
use crate::info_producer::utils::find_object_by_id;
use crate::raw_object::Class;
use crate::snapshot::{DataSnapshot, InstructionsSnapshot};
use flutterdec_adapter::model::{
    ClassId, Code, CodeId, Function, FunctionId, Name, ProgramModel, Provenance,
};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};

/// The Function records for the ObjectStore stubs and allocation stubs of the root
/// unit, ordered by reference ID. Their bodies are added to `codes`; a body already
/// there belongs to a Function and is not reported again. Deferred Code has no
/// instructions in this unit and is skipped.
pub(super) fn produce_code_stub_functions(
    snapshot: &DataSnapshot,
    instructions: &InstructionsSnapshot,
    codes: &mut BTreeMap<CodeId, Code>,
    model: &mut ProgramModel,
) -> anyhow::Result<Vec<Function>> {
    let code_cluster = snapshot.get_cluster::<CodeCluster>(ClassKind::Code)?;
    let first_entry_with_code = snapshot.instruction_table.first_entry_with_code();
    let non_deferred_count = snapshot
        .instruction_table
        .len()
        .checked_sub(first_entry_with_code)
        .ok_or_else(|| anyhow::anyhow!("instruction-table first Code entry exceeds its length"))?;
    let non_deferred_count = u32::try_from(non_deferred_count)
        .map_err(|_| anyhow::anyhow!("Code cluster size does not fit in u32"))?;
    let first_ref_id = code_cluster.first_ref_id;
    let end_ref_id = first_ref_id
        .checked_add(non_deferred_count)
        .ok_or_else(|| anyhow::anyhow!("Code reference ID overflow"))?;

    // ObjectStore slots by the Code object they reference, selected by what they
    // reference (a non-deferred Code of the root unit), not by their name.
    let mut slots_by_code: BTreeMap<u32, Vec<&str>> = BTreeMap::new();
    for (slot, reference_id) in snapshot.roots.stub_slots() {
        if (first_ref_id..end_ref_id).contains(&reference_id) {
            slots_by_code.entry(reference_id).or_default().push(slot);
        }
    }
    let class_names: HashMap<ClassId, &str> = model
        .classes
        .iter()
        .map(|class| (class.id, class.name.as_str()))
        .collect();

    let mut stubs = Vec::new();
    let mut extensions = Vec::new();
    for table_index in first_entry_with_code..first_entry_with_code + non_deferred_count as usize {
        let code_id = CodeId(u32::try_from(table_index + 1)?);
        if codes.contains_key(&code_id) {
            continue;
        }
        let Some(body) = code_body_at(snapshot, code_cluster, table_index)? else {
            continue;
        };
        let slots = slots_by_code.get(&body.ref_id).map(Vec::as_slice);
        let owner_class = find_object_by_id::<Class>(snapshot, body.code.owner).ok();
        if slots.is_none() && owner_class.is_none() {
            // No name in the snapshot: a type's, a null owner's that no slot references.
            continue;
        }

        // The class the model has under the owner's id, with the name it spells.
        let owner = owner_class.and_then(|class| {
            let id = ClassId(u32::try_from(class.id).ok()?);
            Some((id, *class_names.get(&id)?))
        });
        // One piece of evidence names the body. A slot that two ObjectStore fields
        // share, a body that a slot references and a class owns, or a class the
        // model does not have, names nothing: the evidence goes to an extension.
        let name = match (slots, owner_class.is_some()) {
            (Some([slot]), false) => Some(derived_name(slot.to_string())),
            (None, true) => {
                owner.map(|(_, class_name)| derived_name(format!("allocate_{class_name}")))
            }
            _ => None,
        };
        if name.is_none() {
            extensions.push((
                body.ref_id,
                json!({"code_ref_id": body.ref_id, "owner_ref_id": body.code.owner,
                       "owner_class_cid": owner_class.map(|class| class.id),
                       "object_store_slots": slots}),
            ));
        }
        codes.insert(
            code_id,
            code_record(
                instructions,
                code_id,
                body.payload_start,
                body.code.instructions_length_,
                code_entry_points(instructions, body.code)?,
            )?,
        );
        stubs.push(Function {
            id: FunctionId(body.ref_id),
            name,
            owner: owner.map(|(id, _)| id),
            code_id,
        });
    }

    for (ref_id, value) in extensions {
        model
            .extensions
            .insert(format!("serwalker.function.{ref_id}"), value);
    }
    Ok(stubs)
}

fn derived_name(text: String) -> Name {
    Name {
        text,
        provenance: Provenance::Derived,
        confidence: None,
    }
}
