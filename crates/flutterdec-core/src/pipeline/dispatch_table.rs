fn write_dispatch_table(out_dir: &Path, model: &ProgramModel) -> Result<()> {
    let path = out_dir.join("dispatch_table.json");
    let Some(table) = model.extensions.get("serwalker.dispatch_table") else {
        // A file left by an earlier run would describe another snapshot.
        if path.exists() {
            fs::remove_file(&path)
                .with_context(|| format!("failed removing stale {}", path.display()))?;
        }
        return Ok(());
    };
    fs::write(
        &path,
        serde_json::to_vec(&dispatch_table_document(table, model))?,
    )
    .with_context(|| format!("failed writing {}", path.display()))
}

fn dispatch_table_document(table: &serde_json::Value, model: &ProgramModel) -> serde_json::Value {
    let classes: BTreeMap<u32, &str> = model
        .classes
        .iter()
        .map(|class| (class.id.0, class.name.as_str()))
        .collect();
    let targets: HashSet<u64> = table["runs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|run| run[2].as_u64())
        .collect();
    let mut functions: BTreeMap<u32, Vec<serde_json::Value>> = BTreeMap::new();
    for function in &model.functions {
        functions
            .entry(function.code_id.0)
            .or_default()
            .push(json!({
                "id": function.id.0,
                "class": function.owner.and_then(|owner| classes.get(&owner.0)),
                "name": function.name.as_ref().map(|name| name.text.as_str()),
            }));
    }
    let codes: BTreeMap<u32, serde_json::Value> = model
        .codes
        .iter()
        .filter(|code| targets.contains(&u64::from(code.id.0)))
        .map(|code| {
            let functions = functions.remove(&code.id.0).unwrap_or_default();
            (
                code.id.0,
                json!({"va": format!("0x{:x}", code.range.start_va), "functions": functions}),
            )
        })
        .collect();
    json!({
        "lookup": "slot = selector_offset + class_id; runs are [first_slot, slot_count, code_id]",
        "length": table["length"],
        "runs": table["runs"],
        "codes": codes,
        "classes": classes,
    })
}
