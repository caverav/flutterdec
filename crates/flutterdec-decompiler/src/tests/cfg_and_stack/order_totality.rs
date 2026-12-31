// A hash map's iteration order is seeded per map, so rendering one function several
// times in one process varies it the way separate runs do.

/// Fail unless fresh `HashSet`s over `regs` really do iterate differently within
/// this process, which is the premise every repetition test below rests on.
fn assert_hash_order_varies(regs: &[&str], rounds: usize) {
    let orders: Vec<Vec<String>> = (0..rounds)
        .map(|_| {
            regs.iter()
                .map(|reg| (*reg).to_string())
                .collect::<HashSet<String>>()
                .into_iter()
                .collect()
        })
        .collect();
    assert!(
        orders.iter().any(|order| order != &orders[0]),
        "the premise failed: {rounds} fresh HashSets over {regs:?} all iterated \
         identically, so a repetition test proves nothing about hash order"
    );
}

/// A join whose two arms write different registers.
fn disjoint_coverage_join_ir(function_id: u64) -> FunctionIr {
    FunctionIr {
        function_id,
        name: "disjointCoverageJoin".to_string(),
        entry_va: 0x1000,
        blocks: vec![
            blk(0, 0x1000, vec![cbz(0x1000, "x1", 0x1020)], vec![1, 2]),
            blk(
                1,
                0x1010,
                vec![stmt(0x1010, "mov x0, #7"), stmt(0x1014, "mov x2, #8")],
                vec![3],
            ),
            blk(
                2,
                0x1020,
                vec![stmt(0x1020, "mov x3, #9"), stmt(0x1024, "mov x5, #11")],
                vec![3],
            ),
            blk(
                3,
                0x1030,
                vec![
                    stmt(0x1030, "stur x0, [x2, #0x10]"),
                    stmt(0x1034, "stur x3, [x29, #-0x18]"),
                    stmt(0x1038, "stur x5, [x29, #-0x20]"),
                    ret(0x103c),
                ],
                Vec::new(),
            ),
        ],
    }
}

/// A loop entered from two arms that write different registers, with a body that
/// writes them all.
fn loop_entry_multi_register_ir(function_id: u64) -> FunctionIr {
    FunctionIr {
        function_id,
        name: "loopEntryMultiRegister".to_string(),
        entry_va: 0x1000,
        blocks: vec![
            blk(0, 0x1000, vec![cbz(0x1000, "x6", 0x1020)], vec![1, 2]),
            blk(
                1,
                0x1010,
                vec![stmt(0x1010, "mov x0, #7"), stmt(0x1014, "mov x2, #8")],
                vec![3],
            ),
            blk(
                2,
                0x1020,
                vec![stmt(0x1020, "mov x3, #9"), stmt(0x1024, "mov x5, #11")],
                vec![3],
            ),
            blk(
                3,
                0x1030,
                vec![
                    stmt(0x1030, "stur x0, [x29, #-0x10]"),
                    stmt(0x1034, "stur x2, [x29, #-0x18]"),
                    stmt(0x1038, "stur x3, [x29, #-0x20]"),
                    stmt(0x103c, "stur x5, [x29, #-0x28]"),
                    cbz(0x1040, "x7", 0x1060),
                ],
                vec![4, 5],
            ),
            blk(
                4,
                0x1050,
                vec![
                    stmt(0x1050, "mov x0, #21"),
                    stmt(0x1054, "mov x2, #22"),
                    stmt(0x1058, "mov x3, #23"),
                    stmt(0x105c, "mov x5, #24"),
                ],
                vec![3],
            ),
            blk(5, 0x1060, vec![ret(0x1060)], Vec::new()),
        ],
    }
}

/// Merge variables are settled over hash maps of what each edge left, so a value that
/// depended on their order would move the body itself.
#[test]
fn merge_variables_emit_one_body_under_every_hash_seed() {
    assert_hash_order_varies(&["x0", "x2", "x3", "x5"], 24);
    for ir in [
        disjoint_coverage_join_ir(0x3105),
        loop_entry_multi_register_ir(0x3106),
    ] {
        let emitted = || emit_pseudocode(&ir, &HashMap::new()).source;
        let first = emitted();
        assert!(
            first.contains("tmp3 = "),
            "the fixture needs variables:\n{first}"
        );
        for round in 1..24 {
            assert_eq!(emitted(), first, "emission {round} differs from the first");
        }
    }
}

/// Workers finish in any order; the result must still come back in IR order. A
/// worker that pulled the wrong index, or a missing reorder, would change the
/// returned list.
#[test]
fn worker_count_does_not_change_pseudocode() {
    let branchy = |function_id: u64, name: &str, base: u64| FunctionIr {
        function_id,
        name: name.to_string(),
        entry_va: base,
        blocks: vec![
            blk(
                0,
                base,
                vec![
                    stmt(base, "cmp x5, x6"),
                    LlirInstr {
                        va: base + 4,
                        op: IROp::Branch,
                        src: format!("b.lt #0x{:x}", base + 0x10),
                        target: format!("#0x{:x}", base + 0x10),
                    },
                ],
                vec![1, 2],
            ),
            blk(
                1,
                base + 8,
                vec![stmt(base + 8, "stur x9, [x3, #7]"), ret(base + 0xc)],
                vec![],
            ),
            blk(2, base + 0x10, vec![ret(base + 0x10)], vec![]),
        ],
    };
    let ir = vec![
        branchy(1101, "workerA", 0x1000),
        branchy(1102, "workerB", 0x2000),
        branchy(1103, "workerC", 0x3000),
        branchy(1104, "workerD", 0x4000),
    ];
    let sequential = emit_program_with_workers(
        &ir,
        &[],
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        1,
    );
    let parallel = emit_program_with_workers(
        &ir,
        &[],
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        4,
    );
    assert_eq!(
        sequential.len(),
        ir.len(),
        "one artifact per function, emitted sequentially"
    );
    assert_eq!(
        parallel.len(),
        sequential.len(),
        "the worker count must not change how many functions are emitted"
    );
    for (want, got) in sequential.iter().zip(&parallel) {
        assert_eq!(
            want.function_id, got.function_id,
            "artifacts must come out in IR order whichever worker emitted them"
        );
        assert_eq!(
            want.source, got.source,
            "function {} rendered differently with 4 workers",
            want.function_name
        );
    }
}
