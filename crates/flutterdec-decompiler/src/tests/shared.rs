use super::*;
use flutterdec_disasm_arm64::{AsmInstruction, FunctionDisassembly};
use flutterdec_ir::{BasicBlock, FunctionIr, IROp, LlirInstr};
use std::fs;
use std::path::PathBuf;

/// What `ir` takes, for an emitter that is not built by the program path.
fn taking(ir: &FunctionIr, registers: &[&str]) -> Cow<'static, HashMap<u64, RegisterSet>> {
    Cow::Owned(HashMap::from([(ir.entry_va, RegisterSet::of(registers))]))
}

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join("golden")
        .join(name)
}

fn assert_golden(name: &str, actual: &str) {
    let path = golden_path(name);
    if std::env::var("FLUTTERDEC_UPDATE_GOLDEN")
        .ok()
        .as_deref()
        == Some("1")
    {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("failed to create golden directory");
        }
        fs::write(&path, format!("{}\n", actual.trim_end()))
            .expect("failed to update golden snapshot");
    }

    let expected = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "missing golden snapshot at {} ({e})",
            path.display()
        )
    });
    assert_eq!(
        actual.trim_end(),
        expected.trim_end(),
        "golden mismatch for {} (set FLUTTERDEC_UPDATE_GOLDEN=1 to refresh)",
        path.display()
    );
}

/// A function at `entry_va`, one instruction per `; ` and an annotation after ` // `.
fn assembled(entry_va: u64, source: &str) -> FunctionIr {
    let instructions: Vec<AsmInstruction> = (entry_va..)
        .step_by(4)
        .zip(source.split("; "))
        .map(|(va, line)| {
            let (code, annotation) = line.split_once(" // ").unwrap_or((line, ""));
            let (mnemonic, op_str) = code.split_once(' ').unwrap_or((code, ""));
            AsmInstruction {
                va,
                word: 0,
                mnemonic: mnemonic.to_string(),
                op_str: op_str.to_string(),
                annotation: annotation.to_string(),
            }
        })
        .collect();
    flutterdec_ir::build_function_ir(&FunctionDisassembly {
        function_id: entry_va,
        function_name: None,
        owner_class: None,
        entry_va,
        size: 4 * instructions.len() as u64,
        instructions,
    })
}
