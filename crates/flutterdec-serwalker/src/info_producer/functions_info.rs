use crate::cluster::{CodeCluster, FunctionCluster};
use crate::constants::ClassKind;
use crate::info_producer::stub_functions_info::produce_code_stub_functions;
use crate::info_producer::utils::{find_object_by_id, find_owner_class, find_string_by_id};
use crate::raw_object::Code;
use crate::snapshot::{DataSnapshot, InstructionsSnapshot};
use flutterdec_adapter::model::{
    ClassId, CodeRange, Function, FunctionId, Name, ProgramModel, Provenance,
};
use serde_json::json;
use std::collections::HashSet;

/// A non-deferred Code object of the root unit, with where its payload starts in
/// the instruction image.
pub(super) struct CodeBody<'a> {
    pub(super) ref_id: u32,
    pub(super) code: &'a Code,
    /// Offset of the payload start (the switchable-call-miss entry), taken from the
    /// instruction table, not from the Code object's entry point.
    pub(super) payload_start: u64,
}

/// The Code object that the instruction table entry `table_index` belongs to.
/// `table_index` is at or after `first_entry_with_code`: the entries before it
/// are discarded code, which has no Code object. `None` for deferred code, which
/// has no instructions in this unit.
pub(super) fn code_body_at<'a>(
    snapshot: &'a DataSnapshot,
    code_cluster: &CodeCluster,
    table_index: usize,
) -> anyhow::Result<Option<CodeBody<'a>>> {
    let first_entry_with_code = snapshot.instruction_table.first_entry_with_code();
    let cluster_index = table_index.checked_sub(first_entry_with_code).ok_or_else(|| {
        anyhow::anyhow!(
            "instruction-table index {table_index} is before the first entry with code {first_entry_with_code}"
        )
    })?;
    let cluster_index = u32::try_from(cluster_index)
        .map_err(|_| anyhow::anyhow!("Code cluster index does not fit in u32"))?;
    let ref_id = code_cluster
        .first_ref_id
        .checked_add(cluster_index)
        .ok_or_else(|| anyhow::anyhow!("Code reference ID overflow"))?;
    let code = find_object_by_id::<Code>(snapshot, ref_id)?;

    // deferred code case
    if table_index >= snapshot.instruction_table.len() {
        return Ok(None);
    }

    anyhow::ensure!(
        code.entry_point != u64::MAX,
        "Code object {ref_id} (instruction-table index {table_index}) has an unresolved entry point"
    );
    Ok(Some(CodeBody {
        ref_id,
        code,
        payload_start: snapshot.instruction_table.pc_offset_at(table_index)?,
    }))
}

/// The model record of one code body, for a Dart function and for the code that no
/// Function owns alike.
pub(super) fn code_record(
    instructions: &InstructionsSnapshot,
    id: FunctionId,
    name: Option<Name>,
    owner: Option<ClassId>,
    entry_offset: u64,
    instructions_length: u64,
) -> anyhow::Result<Function> {
    let entry_va = instructions
        .image_va
        .checked_add(entry_offset)
        .ok_or_else(|| anyhow::anyhow!("Function entry virtual address overflow"))?;

    /* for code objects we can return three ranges:
        let P = payload_start = instruction_table(first_entry_with_code + code_cluster_index).pc_offset
        S = length of the instructions in bytes and E = end of instructions
        1. SwitchableCallMiss entry: [P, E = P + S]
        2. Monomorphic entry: [P + 8, E = P + S]
        3. Polymorphic entry: [P + 24, E = P + S]

        I return the first one, giving us the a view of the WHOLE function code.
    */
    Ok(Function {
        id,
        name,
        owner,
        code: CodeRange {
            start_va: entry_va,
            size: instructions_length,
        },
        code_section_va: instructions.image_va,
        provenance: Provenance::Derived,
    })
}

pub fn produce_functions_info(
    snapshot: &DataSnapshot,
    instructions: &InstructionsSnapshot,
    model: &mut ProgramModel,
) -> anyhow::Result<()> {
    let mut functions_info = Vec::new();
    let known_classes: HashSet<ClassId> = model.classes.iter().map(|class| class.id).collect();

    let function_cluster = snapshot.get_cluster::<FunctionCluster>(ClassKind::Function)?;
    let code_cluster = snapshot.get_cluster::<CodeCluster>(ClassKind::Code)?;

    let first_entry_with_code = snapshot.instruction_table.first_entry_with_code();
    // The Code objects that a Function record already reports.
    let mut claimed_code = HashSet::new();
    for (index, function) in function_cluster.objs.iter().enumerate() {
        if function.code_index == 0 {
            continue;
        }

        let table_index = usize::try_from(function.code_index - 1)
            .map_err(|_| anyhow::anyhow!("Function code index does not fit in usize"))?;

        // discarded code case
        let (entry_offset, instructions_length) = if table_index < first_entry_with_code {
            let entry_offset = snapshot.instruction_table.pc_offset_at(table_index)?;
            anyhow::ensure!(
                function.entry_point == entry_offset,
                "discarded Function code index {} has entry offset {}, expected {}",
                function.code_index,
                function.entry_point,
                entry_offset
            );

            let next_table_index = table_index
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("instruction-table index overflow"))?;
            let next_entry_offset = snapshot.instruction_table.pc_offset_at(next_table_index)?;
            let instructions_length = next_entry_offset
                .checked_sub(entry_offset)
                .ok_or_else(|| anyhow::anyhow!("instruction-table entries are not ordered"))?;

            (entry_offset, instructions_length)
        } else {
            // Deferred code has no instructions in this unit and is skipped.
            let Some(body) = code_body_at(snapshot, code_cluster, table_index)? else {
                continue;
            };
            claimed_code.insert(body.ref_id);
            (body.payload_start, body.code.instructions_length_)
        };

        let id = function_cluster
            .first_ref_id
            .checked_add(u32::try_from(index)?)
            .ok_or_else(|| anyhow::anyhow!("Function reference ID overflow"))?;
        let func_name = find_string_by_id(snapshot, function.name)
            .ok()
            .filter(|name| !name.trim().is_empty())
            .map(Name::exact);
        // a Function owner is a Class or a PatchClass that wraps one
        let func_owner_class = find_owner_class(snapshot, function.owner)
            .and_then(|class| u32::try_from(class.id).ok())
            .map(ClassId)
            .filter(|id| known_classes.contains(id));

        if func_name.is_none() || func_owner_class.is_none() {
            model.extensions.insert(
                format!("serwalker.function.{id}"),
                json!({"name_ref_id": function.name, "owner_ref_id": function.owner,
                       "code_index": function.code_index}),
            );
        }

        let function_info = code_record(
            instructions,
            FunctionId(id),
            func_name,
            func_owner_class,
            entry_offset,
            instructions_length,
        )?;
        functions_info.push(function_info);
    }

    // Code that no Function owns: ObjectStore stubs and allocation stubs.
    let stubs = produce_code_stub_functions(snapshot, instructions, &claimed_code, model)?;
    let function_ids: HashSet<u32> = functions_info
        .iter()
        .map(|function| function.id.0)
        .collect();
    for stub in &stubs {
        // Reference IDs are unique across the snapshot, so a Code object and a
        // Function object cannot share one; this makes sure of it.
        anyhow::ensure!(
            !function_ids.contains(&stub.id.0),
            "Code object reference ID {} is also a Function object reference ID",
            stub.id.0
        );
    }
    functions_info.extend(stubs);
    functions_info.sort_by_key(|function| function.id);

    model.functions = functions_info;
    Ok(())
}
