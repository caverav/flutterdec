use crate::cluster::{CodeCluster, FunctionCluster};
use crate::constants::ClassKind;
use crate::info_producer::stub_functions_info::produce_code_stub_functions;
use crate::info_producer::utils::{find_object_by_id, find_owner_class, find_string_by_id};
use crate::raw_object::{Code as RawCode, Mint};
use crate::snapshot::{DataSnapshot, InstructionsSnapshot};
use flutterdec_adapter::model::{
    ClassId, Code, CodeEntryPoint, CodeEntryPointKind, CodeId, CodeRange, Function, FunctionId,
    Name, ProgramModel, Provenance,
};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};

pub(super) struct CodeBody<'a> {
    pub(super) ref_id: u32,
    pub(super) code: &'a RawCode,
    pub(super) payload_start: u64,
}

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
    let code = find_object_by_id::<RawCode>(snapshot, ref_id)?;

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

/// Payload offset and length of a body whose Code object the compiler discarded.
fn discarded_body_at(snapshot: &DataSnapshot, table_index: usize) -> anyhow::Result<(u64, u64)> {
    let entry_offset = snapshot.instruction_table.pc_offset_at(table_index)?;
    let next_table_index = table_index
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("instruction-table index overflow"))?;
    let length = snapshot
        .instruction_table
        .pc_offset_at(next_table_index)?
        .checked_sub(entry_offset)
        .ok_or_else(|| anyhow::anyhow!("instruction-table entries are not ordered"))?;
    Ok((entry_offset, length))
}

/// When the compiler drops a Function and keeps its Code, as `--split-debug-info` does
/// for bodies with a catch, it replaces the owner with the class id of what it dropped
/// (`drop_function` in the SDK's `precompiler.cc`).
fn owner_is_a_dropped_function(snapshot: &DataSnapshot, owner: u32) -> anyhow::Result<bool> {
    let function_cid = i64::from(snapshot.cid_for_class_kind(ClassKind::Function)?);
    Ok(find_object_by_id::<Mint>(snapshot, owner).is_ok_and(|cid| cid.value == function_cid))
}

/// The bodies of the functions whose Function object is not in the snapshot. They have
/// no name and no owner. One without a Code object has no reference ID either, so it
/// takes one after the snapshot's last.
fn dropped_functions(
    snapshot: &DataSnapshot,
    instructions: &InstructionsSnapshot,
    codes: &mut BTreeMap<CodeId, Code>,
) -> anyhow::Result<Vec<Function>> {
    let code_cluster = snapshot.get_cluster::<CodeCluster>(ClassKind::Code)?;
    let first_entry_with_code = snapshot.instruction_table.first_entry_with_code();
    let last_ref_id = u32::try_from(snapshot.num_objects())?;

    let mut functions = Vec::new();
    for table_index in 0..snapshot.instruction_table.len() {
        let code_id = CodeId(u32::try_from(table_index + 1)?);
        if codes.contains_key(&code_id) {
            continue;
        }
        let (id, payload_start, length, entry_points) = if table_index < first_entry_with_code {
            let (payload_start, length) = discarded_body_at(snapshot, table_index)?;
            let id = last_ref_id
                .checked_add(code_id.0)
                .ok_or_else(|| anyhow::anyhow!("dropped function ID overflow"))?;
            (id, payload_start, length, Vec::new())
        } else {
            let Some(body) = code_body_at(snapshot, code_cluster, table_index)? else {
                continue;
            };
            if !owner_is_a_dropped_function(snapshot, body.code.owner)? {
                continue;
            }
            (
                body.ref_id,
                body.payload_start,
                body.code.instructions_length_,
                code_entry_points(instructions, body.code)?,
            )
        };
        codes.insert(
            code_id,
            code_record(instructions, code_id, payload_start, length, entry_points)?,
        );
        functions.push(Function {
            id: FunctionId(id),
            name: None,
            owner: None,
            code_id,
        });
    }
    Ok(functions)
}

pub(super) fn code_entry_points(
    instructions: &InstructionsSnapshot,
    code: &RawCode,
) -> anyhow::Result<Vec<CodeEntryPoint>> {
    let mut points: Vec<CodeEntryPoint> = Vec::new();
    for (kind, offset) in [
        (CodeEntryPointKind::Entry, code.entry_point),
        (
            CodeEntryPointKind::Monomorphic,
            code.monomorphic_entry_point,
        ),
        (CodeEntryPointKind::Unchecked, code.unchecked_entry_point),
        (
            CodeEntryPointKind::MonomorphicUnchecked,
            code.monomorphic_unchecked_entry_point,
        ),
    ] {
        if offset == u64::MAX {
            continue;
        }
        let va = instructions
            .image_va
            .checked_add(offset)
            .ok_or_else(|| anyhow::anyhow!("Code entry-point address overflow"))?;
        match points.iter_mut().find(|point| point.va == va) {
            Some(point) => point.add_kind(kind),
            None => points.push(CodeEntryPoint::new(va, kind)),
        }
    }
    points.sort_by_key(|point| point.va);
    Ok(points)
}

pub(super) fn code_record(
    instructions: &InstructionsSnapshot,
    id: CodeId,
    payload_start: u64,
    instructions_length: u64,
    mut entry_points: Vec<CodeEntryPoint>,
) -> anyhow::Result<Code> {
    let start_va = instructions
        .image_va
        .checked_add(payload_start)
        .ok_or_else(|| anyhow::anyhow!("Code body virtual address overflow"))?;
    if entry_points.is_empty() {
        entry_points.push(CodeEntryPoint::new(start_va, CodeEntryPointKind::Entry));
    }

    /* for code objects we can return three ranges:
        let P = payload_start = instruction_table(first_entry_with_code + code_cluster_index).pc_offset
        S = length of the instructions in bytes and E = end of instructions
        1. Payload/body start: [P, E = P + S]
        2. Monomorphic entry: [P + 8, E = P + S]
        3. Polymorphic entry: [P + 24, E = P + S]

        I return the first one, giving us the a view of the WHOLE function code.
    */
    Ok(Code {
        id,
        range: CodeRange {
            start_va,
            size: instructions_length,
        },
        code_section_va: instructions.image_va,
        provenance: Provenance::Derived,
        entry_points,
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
    let mut codes: BTreeMap<CodeId, Code> = BTreeMap::new();
    for (index, function) in function_cluster.objs.iter().enumerate() {
        if function.code_index == 0 {
            continue;
        }

        let table_index = usize::try_from(function.code_index - 1)
            .map_err(|_| anyhow::anyhow!("Function code index does not fit in usize"))?;

        // discarded code case
        let (payload_start, instructions_length, entry_points) =
            if table_index < first_entry_with_code {
                let (entry_offset, instructions_length) = discarded_body_at(snapshot, table_index)?;
                anyhow::ensure!(
                    function.entry_point == entry_offset,
                    "discarded Function code index {} has entry offset {}, expected {}",
                    function.code_index,
                    function.entry_point,
                    entry_offset
                );

                (entry_offset, instructions_length, Vec::new())
            } else {
                let Some(body) = code_body_at(snapshot, code_cluster, table_index)? else {
                    continue;
                };
                (
                    body.payload_start,
                    body.code.instructions_length_,
                    code_entry_points(instructions, body.code)?,
                )
            };

        let id = function_cluster
            .first_ref_id
            .checked_add(u32::try_from(index)?)
            .ok_or_else(|| anyhow::anyhow!("Function reference ID overflow"))?;
        let func_name = find_string_by_id(snapshot, function.name)
            .ok()
            .filter(|name| !name.trim().is_empty())
            .map(Name::exact);
        // account for functions having PatchClass owners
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

        let code_id = CodeId(function.code_index);
        codes.insert(
            code_id,
            code_record(
                instructions,
                code_id,
                payload_start,
                instructions_length,
                entry_points,
            )?,
        );
        let function_info = Function {
            id: FunctionId(id),
            name: func_name,
            owner: func_owner_class,
            code_id,
        };
        functions_info.push(function_info);
    }

    let stubs = produce_code_stub_functions(snapshot, instructions, &mut codes, model)?;
    let function_ids: HashSet<u32> = functions_info
        .iter()
        .map(|function| function.id.0)
        .collect();
    for stub in &stubs {
        anyhow::ensure!(
            !function_ids.contains(&stub.id.0),
            "Code object reference ID {} is also a Function object reference ID",
            stub.id.0
        );
    }
    functions_info.extend(stubs);
    functions_info.extend(dropped_functions(snapshot, instructions, &mut codes)?);
    functions_info.sort_by_key(|function| function.id);

    model.functions = functions_info;
    model.codes = codes.into_values().collect();
    Ok(())
}
