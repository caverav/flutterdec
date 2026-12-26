// Renders a function by walking its region structure, emitting every reachable
// basic block exactly once.
//
// The emit-once invariant is checked rather than assumed: reaching a block that
// has already been emitted, and that is neither the enclosing loop's header nor
// its exit, is a structural failure. The whole function then falls back to the
// flat listing, so this pass can only improve output, never truncate it.

use std::sync::OnceLock;

/// Quality counters, saved and restored around a structuring attempt.
#[derive(Clone, Copy)]
pub(super) struct Counters {
    placeholder_ifs: usize,
    unresolved_cf: usize,
    raw_register_calls: usize,
    total_calls: usize,
    indirect_calls: usize,
    semantic_direct_calls: usize,
    semantic_indirect_calls: usize,
    dispatch_selector_calls: usize,
    dispatch_table_calls: usize,
    repeated_blocks: usize,
    unlifted_instructions: usize,
    target_va_symbol_calls: usize,
}

/// The emitter as it was before a rendering that may be given up.
pub(super) struct Attempt {
    lines: Vec<String>,
    state: LiftState,
    counters: Counters,
    call_index: usize,
    snapshot_index: usize,
    /// A call anchor holds the index of the line it was rendered on, so an
    /// abandoned attempt leaves indices pointing into a body that no longer
    /// exists. Left in place they resolve against the lines of the next one
    /// and annotate whatever happens to be there.
    call_anchors: usize,
    call_snapshots: usize,
}

/// What a block's terminator does, once its body has been emitted.
enum Flow {
    /// Control leaves the function.
    Ends,
    /// Straight-line continuation.
    Goto(usize),
    /// Two-way branch with a rendered condition.
    Branch {
        condition: String,
        taken: Option<usize>,
        not_taken: Option<usize>,
        raw_target: String,
    },
}

// The side table is lookup-only; candidate text is sorted before output, so no map or
// set iteration reaches output.

/// The site tag every key this site writes carries. One constant, so the loss
/// site's name and its key space cannot drift apart, and the three key spaces
/// stay disjoint by construction rather than by hoping block-id ranges never meet
/// an instruction address.
pub(crate) const JOIN_LOSS_SITE: &str = "join";

/// The tag of a candidate's `path_key`: an incoming path at a join is one
/// predecessor block. Deliberately not the site's own tag - a predecessor is not
/// a join, and labelling it one would claim a construct that is not there.
const JOIN_PATH_KIND: &str = "block";

/// The loop-header site's name in the coverage ledger. A loop header reached
/// from several arms is also a join, and loop semantics win: the back-edge value
/// is never rendered at the header, so join semantics would eventually claim a
/// value that is not there.
pub(crate) const LOOP_LOSS_SITE: &str = "loop_entry";

/// The site tag of a loop-entry `site_key`, which is `("loop", header)`. Distinct
/// from `JOIN_LOSS_SITE` so a block that is both a header and a join lands in one
/// key space rather than being claimed twice at one output coordinate.
const LOOP_SITE_TAG: &str = "loop";

/// Whether the audit rows are worth building at all.
///
/// A run that did not ask for an audit builds none: the rows are kept per
/// function until the artifact is final, and the corpus run that measures emitted
/// output must not carry instrumentation it never reads. Test builds always
/// build them, so the rows themselves are assertable without an audit directory
/// and without a process-wide environment variable that whichever test ran first
/// would have decided for everyone.
fn annotation_provenance_wanted() -> bool {
    audit_enabled() || cfg!(test)
}

/// One annotation the emitter has decided to insert: where it goes, what it
/// says, and the site it came from. The site travels with the insertion so the
/// audit cannot derive it a second time and disagree.
struct PlannedJoinAnnotation {
    line: usize,
    /// Byte offset the annotation is inserted at, which is the end of the
    /// register token it describes.
    at: usize,
    text: String,
    join: usize,
    register: String,
}

/// One annotation the insertion path decided not to insert, before the site it
/// belongs to is looked up.
///
/// The block id is kept rather than the site tag: a loop header is also a join
/// by predecessor count, and the classification made at capture is the single
/// reader of that difference everywhere else in this file.
struct PlannedCapOmission {
    join: usize,
    register: String,
    rendered: String,
    reason: &'static str,
    line_len: usize,
    planned_len: usize,
}

/// Exact provenance of one candidate: the predecessor whose end snapshot held
/// it, and the id of that snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JoinCandidateProvenance {
    /// The predecessor block this value came from. Not an arm root: an arm root
    /// is not the block whose end state produced the value, and a join can have
    /// predecessors that are no branch arm at all.
    pub pred: usize,
    pub value: String,
    pub snapshot_id: String,
}

/// The canonical candidate order: ascending predecessor id.
///
/// One order shared by the audit array and the rendered list is what makes the
/// two comparable. Each deduplicates by first occurrence over it, so without a
/// shared order they would dedup independently and disagree while both being
/// stable across runs - which a cross-run byte-identity check cannot catch.
/// Value breaks the tie so the order is total whatever the input order was.
pub(crate) fn ordered_join_candidate_provenance(
    values: impl IntoIterator<Item = JoinCandidateProvenance>,
) -> Vec<JoinCandidateProvenance> {
    let mut ordered = values.into_iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        left.pred
            .cmp(&right.pred)
            .then_with(|| left.value.cmp(&right.value))
    });
    ordered
}

/// The rendered value list: first occurrence over the canonical order, with
/// equal values collapsed. Every attribution stays in the provenance, including
/// the duplicates collapsed here - two predecessors carrying one value are one
/// rendered value and two attributions, and the audit is where both survive.
pub(crate) fn rendered_candidate_values(provenance: &[JoinCandidateProvenance]) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    for candidate in provenance {
        if !values.iter().any(|value| value == &candidate.value) {
            values.push(candidate.value.clone());
        }
    }
    values
}

/// The three forms a candidate may take. There is no fourth: the rule is a
/// whitelist, so a spelling nobody anticipated is rejected by default rather
/// than emitted until someone thinks to name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CandidateForm {
    /// `0`, `0x3b`, `-1`.
    Literal,
    /// A dotted chain: `arg0.f16`, `thread.f104.f1968`.
    FieldAccess,
    /// A call spanning the whole value: `smiTag(local_m16)`.
    Call,
}

/// Which allowed form `value` is, or `None` when it is none of them.
///
/// Classification is over the **whole** value, not over a substring of it. A
/// containment test accepts anything with an allowed form buried in it -
/// `(thread.f80 + 1)` contains a field access and is not one - and that is the
/// gap a positively stated rule closes. Truncated and malformed text falls out
/// of the same test rather than needing its own: an unbalanced or unterminated
/// value matches no form.
///
/// Every loss site - join, loop entry and pre-call - classifies through this one
/// function, and the atom-level rejection below comes from
/// `unrecovered_value_spellings` alone. A site with its own list is a partial
/// subset of that set, which is how four defects on this branch produced a
/// convincing false pass.
pub(crate) fn candidate_form(value: &str) -> Option<CandidateForm> {
    // The value is classified exactly as it will be rendered, surrounding
    // whitespace included. Trimming here would accept a candidate the reader is
    // shown untrimmed, and an independent scan of the emitted text would then
    // disagree with the filter that emitted it.
    if value.is_empty() || value.trim() != value || contains_uninformative_token(value) {
        return None;
    }
    if is_numeric_literal(value) {
        return Some(CandidateForm::Literal);
    }
    if is_field_access(value) {
        return Some(CandidateForm::FieldAccess);
    }
    if is_call_shaped(value) {
        return Some(CandidateForm::Call);
    }
    None
}

pub(crate) fn is_informative_annotation_candidate(value: &str) -> bool {
    candidate_form(value).is_some()
}

fn is_identifier(token: &str) -> bool {
    let mut bytes = token.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// An identifier followed by at least one `.field`. The base is an identifier
/// too, so an indexed or parenthesised base - `local_m8.f12[0x107]`,
/// `((arg0.f24 + 1)).f24` - is not a field access.
fn is_field_access(value: &str) -> bool {
    let mut segments = value.split('.');
    let Some(base) = segments.next() else {
        return false;
    };
    if !is_identifier(base) {
        return false;
    }
    let mut fields = 0usize;
    for segment in segments {
        if !is_identifier(segment) {
            return false;
        }
        fields += 1;
    }
    fields > 0
}

/// A callee - identifier or field chain - and one argument list closing on the
/// last byte. `foo(1) + 2` and `(a + b)(c)` are not calls; neither is a value
/// whose brackets do not balance.
fn is_call_shaped(value: &str) -> bool {
    let Some(open) = value.find('(') else {
        return false;
    };
    let callee = &value[..open];
    if !(is_identifier(callee) || is_field_access(callee)) {
        return false;
    }
    let rest = &value[open..];
    let mut parens = 0isize;
    let mut brackets = 0isize;
    for (index, byte) in rest.bytes().enumerate() {
        match byte {
            b'(' => parens += 1,
            b')' => {
                parens -= 1;
                if parens < 0 {
                    return false;
                }
                if parens == 0 {
                    return index + 1 == rest.len() && brackets == 0;
                }
            }
            b'[' => brackets += 1,
            b']' => {
                brackets -= 1;
                if brackets < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    false
}

fn is_numeric_literal(value: &str) -> bool {
    let value = value.trim().strip_prefix('-').unwrap_or(value.trim());
    value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .map_or_else(
            || !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()),
            |hex| !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit()),
        )
}

/// A candidate containing a fallback register or local temporary would merely
/// decorate one admitted gap with another, so omit the whole candidate.
fn contains_uninformative_token(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        while start < bytes.len() && !bytes[start].is_ascii_alphanumeric() && bytes[start] != b'_' {
            start += 1;
        }
        let end = start
            + bytes[start..]
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
                .count();
        let token = &value[start..end];
        if is_unrecovered_value_spelling(token) || is_opaque_temporary(token) {
            return true;
        }
        start = end.saturating_add(1);
    }
    false
}

/// Replay the body's identifier renames onto a candidate captured before them.
///
/// `arg0` becomes `slot0`, which is live in the signature line, so `slot0.f8`
/// stays a field access on an identifier the reader can find. `local_m32`
/// usually becomes `tmpN`, which `candidate_form` then rejects as one gap
/// decorating another.
///
/// `rename_identifiers` matches whole identifiers, so `local_m8` cannot corrupt
/// `local_m88`.
pub(crate) fn replay_identifier_renames(value: &str, renames: &HashMap<String, String>) -> String {
    FuncEmitter::rename_identifiers(value, renames).unwrap_or_else(|| value.to_string())
}

/// Every identifier token in the body's code, snapshotted before any annotation is
/// inserted.
///
/// Built once rather than scanning `self.lines` per token for two reasons. The
/// insertion loop mutates those lines as it goes, so a token could otherwise count
/// as live because an *earlier annotation* mentioned it rather than because the code
/// does - annotations validating each other. And the scan was
/// O(candidates x tokens x lines x line length) on functions running to hundreds of
/// lines, where this is a hash lookup. Being order-independent by construction also
/// keeps it out of `VAL-DETERM-011`'s way.
fn live_identifier_tokens(body: &[String]) -> HashSet<String> {
    let mut live = HashSet::new();
    for line in body {
        let bytes = line.as_bytes();
        let mut index = 0usize;
        while index < bytes.len() {
            if let Some(len) = FuncEmitter::recovered_text_len(bytes, index) {
                index += len;
                continue;
            }
            if !(bytes[index].is_ascii_alphabetic() || bytes[index] == b'_') {
                index += 1;
                continue;
            }
            let start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            live.insert(line[start..index].to_string());
        }
    }
    live
}

/// Whether every identifier a candidate names still exists in the emitted body.
///
/// A candidate is captured while its line is rendered, which is *before*
/// `apply_name_and_type_hints` runs, so it spells locals `argN`, `local_mN` and
/// `local_pN`. Those names are gone by insertion time: the body now says `slotN`,
/// `tmpN`, `poolValN` or `resultTmpN`. An annotation that survives with the old
/// spelling names an identifier that appears nowhere in the file, which is the
/// feature failing at its only job - telling a reader which value a register held.
///
/// Rejecting is the honest outcome rather than replaying the rename map, and two
/// facts decided it. A rename cannot fix every case: when a value was captured from
/// dataflow state that was never rendered into a line there is no rename entry, so
/// the annotation would still dangle. And where a rename does exist it usually maps
/// to `tmpN`, which `contains_uninformative_token` already rejects - `candidate_form`
/// promises the value "is classified exactly as it will be rendered", so emitting
/// text the filter would refuse would break that contract and fail an independent
/// scan of the emitted output.
///
/// The rule is **structural, not a spelling list**. A list of naming families
/// is fail-open: it passes silently the next time the naming pass gains a
/// family. So every identifier must be present in the body unless its position
/// proves it is not a
/// local: followed by `(` it is a callee (`smiTag`, `bitField`, `classId`), preceded
/// by `.` it is a field (`f8`, `_tag`), and `RESERVED_EMITTER_IDENTIFIERS` covers the
/// globals the emitter renders without ever renaming. Numeric literals name nothing.
fn candidate_names_only_live_locals(value: &str, live: &HashSet<String>) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if !(bytes[index].is_ascii_alphabetic() || bytes[index] == b'_') {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
        {
            index += 1;
        }
        let token = &value[start..index];
        // Preceded by `.`: a field name, not an identifier in scope.
        if start > 0 && bytes[start - 1] == b'.' {
            continue;
        }
        // Followed by `(`: a callee. Emitted helpers are not locals.
        if bytes.get(index) == Some(&b'(') {
            continue;
        }
        if RESERVED_EMITTER_IDENTIFIERS.contains(&token) {
            continue;
        }
        if !live.contains(token) {
            return false;
        }
    }
    true
}

/// Every unrecovered-value spelling of x0..x30, mapped to its canonical
/// register. Built once, because the recognisers below consult it for every
/// token.
fn register_spelling_table() -> &'static HashMap<String, String> {
    static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = HashMap::new();
        for index in 0..=30 {
            let canonical = format!("x{index}");
            for spelling in unrecovered_value_spellings(&canonical) {
                table.entry(spelling).or_insert_with(|| canonical.clone());
            }
        }
        table
    })
}

fn is_unrecovered_value_spelling(token: &str) -> bool {
    register_spelling_table().contains_key(token)
}

/// Prefixes for a value whose name states nothing about where it came from.
///
/// **This is not "every prefix the naming pass emits", and must not become
/// that.** `slotN` and `poolValN` are deliberately absent. A parameter was
/// never opaque - `receiver` and `paramN` were not listed either - and
/// `poolValN` states an observed source, so both are legitimate annotation
/// candidates. Adding either would silently reject a whole class of candidates,
/// moving annotation coverage and the quality counters: a ruler change.
fn is_opaque_temporary(token: &str) -> bool {
    ["t", "tmp", "resultTmp"].iter().any(|prefix| {
        token.strip_prefix(prefix).is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
        })
    })
}

/// Comments pass through brace-sensitive compaction, so a candidate needing
/// escaping is omitted rather than allowed to alter later structural rewrites.
///
/// Shared by every loss site, and deliberately separate from
/// `is_informative_annotation_candidate`: capture keeps a safe-but-uninformative
/// candidate in the provenance record, and it is that record which decides
/// whether a site's evidence is exhaustive.
pub(crate) fn is_recordable_annotation_candidate(value: &str) -> bool {
    // The brace and comment-terminator test is asked of the authority that owns
    // the terminator, for the same reason the separator test is: a second
    // spelling here would drift the moment either delimiter is reworded.
    !contains_forbidden_sequence(value)
        // A value containing the separator renders identically to two values, so
        // the list stops being readable back into candidates. Asked of the
        // authority that owns the separator rather than spelled here.
        && !contains_candidate_separator(value)
}

fn canonical_register_spelling(token: &str) -> Option<String> {
    register_spelling_table().get(token).cloned()
}

fn contains_identifier_token(line: &str, needle: &str) -> bool {
    line.contains(needle)
        && FuncEmitter::code_identifiers(line).any(|(start, end)| &line[start..end] == needle)
}

/// `return x0;` as both emitters print it when nothing is tracked, in any of
/// the register's spellings.
fn is_untracked_return(line: &str) -> bool {
    line.trim()
        .strip_prefix("return ")
        .and_then(|rest| rest.strip_suffix(';'))
        .is_some_and(|value| {
            unrecovered_value_spellings("x0")
                .iter()
                .any(|spelling| spelling == value)
        })
}

fn register_tokens(line: &str) -> Vec<String> {
    let mut tokens: Vec<String> = FuncEmitter::code_identifiers(line)
        .filter_map(|(start, end)| canonical_register_spelling(&line[start..end]))
        .collect();
    tokens.sort();
    tokens.dedup();
    tokens
}

/// Whether `value` reads an integer or a floating-point register by name.
fn names_a_register(value: &str) -> bool {
    FuncEmitter::code_identifiers(value).any(|(start, end)| {
        let token = &value[start..end];
        is_unrecovered_value_spelling(token)
            || token
                .strip_prefix(['b', 'h', 's', 'd', 'q', 'v'])
                .is_some_and(|number| number.parse::<u8>().is_ok_and(|number| number < 32))
    })
}

/// The x15 and x29 offsets from a loop header's entry address at one point in
/// the loop, as far as the loop's own offset arithmetic follows them.
#[derive(Clone, Copy, PartialEq, Eq)]
struct StackPointerOffsets {
    /// x15's offset. This is the one the loop's decision reads.
    pointer: Option<i64>,
    /// x29's offset from the same address. Nothing is decided on it: it is
    /// carried because a native call is reached by saving x15 to the frame
    /// pointer and restoring it afterwards, and that pair only cancels when both
    /// ends of the save are followed.
    frame: Option<i64>,
}

impl StackPointerOffsets {
    /// Offsets no path describes.
    const UNKNOWN: StackPointerOffsets = StackPointerOffsets {
        pointer: None,
        frame: None,
    };

    /// The offset `reg` holds, when the loop follows it.
    fn followed(&self, reg: &str) -> Option<i64> {
        match reg {
            "x15" => self.pointer,
            "x29" => self.frame,
            _ => None,
        }
    }
}

impl<'a> FuncEmitter<'a> {
    /// Emit the whole function from its region structure. Returns false when the
    /// function has no regions (see `Regions::build`) or the walk would have to
    /// emit a block twice, in which case nothing has been appended and the caller
    /// should render the flat listing instead.
    pub(super) fn try_emit_structured(&mut self) -> bool {
        let Some(regions) = Regions::build(self.ir) else {
            return false;
        };

        let start = self.start_attempt();
        let reachable = regions.reachable_count();
        self.merges = self.merge_variable_candidates(self.structured_merge_graph(&regions));
        self.regions = Some(regions);
        loop {
            self.start_merge_round();
            let body_start = self.lines.len();
            self.assign_merge_variables(FUNCTION_ENTRY, 0, 1);
            let complete =
                self.render_sequence(0, None, 1, 0) && self.structured_emitted.len() == reachable;
            if complete && self.settle_merge_variables(body_start) {
                return true;
            }

            self.undo_attempt(&start);
            self.structured_emitted.clear();
            self.loop_stack.clear();
            self.join_candidates.clear();
            self.join_candidate_regs.clear();
            self.join_annotation_anchors.clear();
            self.loop_annotation_sites.clear();
            // The flat listing annotates no join, loop entry or pre-call read a
            // merge dropped, so a rollback must also drop the snapshots and the
            // audit rows the abandoned structuring captured: a snapshot no
            // surviving annotation cites is a record of a site not in the output.
            self.block_snapshots.clear();
            self.join_provenance.snapshots.clear();
            self.join_provenance.records.clear();
            self.loop_provenance.snapshots.clear();
            self.loop_provenance.records.clear();
            if !complete {
                self.regions = None;
                self.merges = MergeVariables::default();
                return false;
            }
        }
    }

    pub(super) fn start_attempt(&self) -> Attempt {
        Attempt {
            lines: self.lines.clone(),
            state: self.state.clone(),
            counters: self.counter_snapshot(),
            call_index: self.call_index,
            snapshot_index: self.snapshot_index,
            call_anchors: self.call_annotation_anchors.len(),
            call_snapshots: self.call_provenance.snapshots.len(),
        }
    }

    pub(super) fn undo_attempt(&mut self, start: &Attempt) {
        self.lines.clone_from(&start.lines);
        self.state.clone_from(&start.state);
        self.restore_counters(start.counters);
        self.call_index = start.call_index;
        self.snapshot_index = start.snapshot_index;
        self.call_annotation_anchors.truncate(start.call_anchors);
        self.call_provenance
            .snapshots
            .truncate(start.call_snapshots);
    }

    /// Counters saved before a structuring attempt, so a rollback to the flat
    /// listing does not double count. Named rather than positional: the first
    /// version was an array, and inserting three fields silently rotated four of
    /// them onto each other's values.
    pub(super) fn counter_snapshot(&self) -> Counters {
        Counters {
            placeholder_ifs: self.placeholder_ifs,
            unresolved_cf: self.unresolved_cf,
            raw_register_calls: self.raw_register_calls,
            total_calls: self.total_calls,
            indirect_calls: self.indirect_calls,
            semantic_direct_calls: self.semantic_direct_calls,
            semantic_indirect_calls: self.semantic_indirect_calls,
            dispatch_selector_calls: self.dispatch_selector_calls,
            dispatch_table_calls: self.dispatch_table_calls,
            repeated_blocks: self.repeated_blocks,
            unlifted_instructions: self.unlifted_instructions,
            target_va_symbol_calls: self.target_va_symbol_calls,
        }
    }

    pub(super) fn restore_counters(&mut self, c: Counters) {
        let Counters {
            placeholder_ifs,
            unresolved_cf,
            raw_register_calls,
            total_calls,
            indirect_calls,
            semantic_direct_calls,
            semantic_indirect_calls,
            dispatch_selector_calls,
            dispatch_table_calls,
            repeated_blocks,
            unlifted_instructions,
            target_va_symbol_calls,
        } = c;
        self.placeholder_ifs = placeholder_ifs;
        self.unresolved_cf = unresolved_cf;
        self.raw_register_calls = raw_register_calls;
        self.total_calls = total_calls;
        self.indirect_calls = indirect_calls;
        self.semantic_direct_calls = semantic_direct_calls;
        self.semantic_indirect_calls = semantic_indirect_calls;
        self.dispatch_selector_calls = dispatch_selector_calls;
        self.dispatch_table_calls = dispatch_table_calls;
        self.repeated_blocks = repeated_blocks;
        self.unlifted_instructions = unlifted_instructions;
        self.target_va_symbol_calls = target_va_symbol_calls;
    }

    /// Emit blocks from `start` up to but excluding `follow`, which is the
    /// enclosing region's continuation.
    fn render_sequence(
        &mut self,
        start: usize,
        follow: Option<usize>,
        indent: usize,
        depth: usize,
    ) -> bool {
        if depth > 64 {
            return false;
        }
        let mut cursor = Some(start);

        while let Some(id) = cursor {
            if Some(id) == follow {
                return true;
            }
            if let Some(&(_, loop_follow)) = self.loop_stack.last() {
                if Some(id) == loop_follow {
                    self.push_line(indent, "break;");
                    return true;
                }
            }
            if self.structured_emitted.contains(&id) {
                // A back edge to the innermost enclosing loop. An outer loop
                // would need a labelled `continue`, which is declined for now.
                if self.loop_stack.last().map(|(h, _)| *h) == Some(id) {
                    self.push_line(indent, "continue;");
                    return true;
                }
                if !self.is_repeatable_region(id, follow) {
                    // Neither a back edge nor a small shared region, so the
                    // region tree does not describe this edge.
                    return false;
                }
                self.repeated_blocks += 1;
            }

            let regions = self.regions.as_ref().expect("regions");
            if !regions.is_reachable(id) {
                return false;
            }
            if regions.is_loop_header(id) && !self.loop_stack.iter().any(|(h, _)| *h == id) {
                match self.render_loop(id, indent, depth) {
                    Some(next) => {
                        cursor = next;
                        continue;
                    }
                    None => return false,
                }
            }

            let is_join = regions.is_join(id) && !self.returns_its_own_value(id);
            // A natural loop header can also be a join - reached from two arms
            // plus its back edge. It is a loop site, whatever its predecessor
            // count: the back-edge value is never rendered, so join semantics
            // would eventually claim a value that is not there, and a join-tagged
            // record at a site the loop pass also claims is a double claim at one
            // output coordinate. The merge below is unchanged for it; only capture
            // and annotation decline.
            let annotatable_join = is_join && !regions.is_loop_header(id);
            self.structured_emitted.insert(id);
            if is_join {
                // Emitted once, so no single incoming path describes this
                // block's register state. Anything a predecessor could have
                // redefined is dropped; the rest still holds its entry value.
                let preds = regions.predecessors(id).to_vec();
                let written = self.registers_written_between(&preds, Some(id));
                if annotatable_join {
                    // Before the merge, and from the same write set the merge
                    // uses: a register the merge keeps still holds its value, and
                    // annotating it would report a loss that did not happen.
                    self.record_join_candidates(id, &preds, &written);
                }
                let stored = self.places_stored_between(&preds, Some(id));
                self.merge_state_at_join(&written, &stored);
                // A loop header is not resolved here, for the same reason it is
                // not captured here: `render_loop` resolved it before this merge,
                // from the state its entries agree on and with the frame offset
                // read there. Asking again would read a state the loop's own
                // writes have replaced, and could answer differently. A join that
                // heads no loop is never asked about the loop.
                if annotatable_join {
                    self.resolve_join_stack_pointer(&preds);
                }
            }
            self.bind_merge_variables(id);
            let annotation_start = self.lines.len();
            let flow = self.render_block_body(id, indent);
            self.snapshot_block_end(id);
            // A loop header carries its own candidates, captured by `render_loop`
            // before the merge that dropped them, so it needs the same anchor a
            // join gets. The site declined the join capture above; declining the
            // anchor too would leave the candidates with nothing to attach to.
            if annotatable_join || self.loop_annotation_sites.contains(&id) {
                let candidate_regs = self.join_candidate_regs.remove(&id).unwrap_or_default();
                self.join_annotation_anchors.push(JoinAnnotationAnchor {
                    join: id,
                    candidate_regs,
                    lines: self.lines[annotation_start..].to_vec(),
                });
            }

            match flow {
                Flow::Ends => return true,
                Flow::Goto(next) => {
                    self.assign_merge_variables(id, next, indent);
                    cursor = Some(next);
                }
                Flow::Branch {
                    condition,
                    taken,
                    not_taken,
                    raw_target,
                } => {
                    let regions = self.regions.as_ref().expect("regions");
                    let mut region_follow = regions.follow_of(id);
                    // A follow node outside the enclosing loop is that loop's
                    // exit, which its own `break` check handles.
                    if let Some(&(header, _)) = self.loop_stack.last() {
                        if region_follow.is_some_and(|f| !regions.in_loop(header, f)) {
                            region_follow = None;
                        }
                    }
                    if region_follow == Some(id) {
                        region_follow = None;
                    }
                    let join = region_follow;
                    // No single name covers the result past arms that set it
                    // differently, so each arm gets the `return` instead.
                    let arms: Vec<usize> = [taken, not_taken].into_iter().flatten().collect();
                    let arms_return = join.is_some_and(|join| {
                        self.only_returns(join)
                            && self
                                .registers_written_between(&arms, Some(join))
                                .contains(self.result_register)
                    });
                    if arms_return {
                        region_follow = None;
                    }

                    // Each arm starts from the state at the branch, and neither
                    // arm's bindings escape it. Without this a value defined in
                    // an arm that returns is still referenced afterwards. The
                    // depth-first emitter this replaced avoided the problem by
                    // duplicating the continuation per path instead of merging.
                    let state_at_branch = self.state.clone();
                    let mut arm_ends = Vec::with_capacity(2);

                    // Arms are rendered into buffers so emptiness is decided on
                    // what they actually emit, which includes merge assignments.
                    let buffer_start = self.lines.len();
                    if let Some(taken) = taken {
                        self.assign_merge_variables(id, taken, indent + 1);
                    }
                    match taken {
                        Some(t) if Some(t) != region_follow => {
                            if !self.render_sequence(t, region_follow, indent + 1, depth + 1) {
                                return false;
                            }
                        }
                        Some(_) => {}
                        None => {
                            if raw_target.starts_with("0x") {
                                self.push_line(indent + 1, "/* external branch */");
                            } else {
                                self.unresolved_cf += 1;
                                self.push_line(indent + 1, "// unresolved branch target");
                            }
                        }
                    }
                    let taken_state = self.state.clone();
                    let taken_lines: Vec<String> = self.lines.split_off(buffer_start);
                    if let Some(arm) = taken {
                        arm_ends.push((arm, taken_state));
                    }

                    self.state = state_at_branch.clone();
                    if let Some(f) = not_taken {
                        self.assign_merge_variables(id, f, indent + 1);
                        if Some(f) != region_follow
                            && !self.render_sequence(f, region_follow, indent + 1, depth + 1)
                        {
                            return false;
                        }
                    }
                    let else_state = self.state.clone();
                    let else_lines: Vec<String> = self.lines.split_off(buffer_start);
                    if let Some(arm) = not_taken {
                        arm_ends.push((arm, else_state));
                    }

                    // An arm can also be empty because the lifter does not model
                    // its instructions. Eliding then deletes real computation, so
                    // an arm carrying unmodelled work and nothing else says so.
                    let mut taken_lines = taken_lines;
                    let mut else_lines = else_lines;
                    for (lines, arm) in [(&mut taken_lines, taken), (&mut else_lines, not_taken)] {
                        if lines.iter().map(|line| line.trim()).any(|line| {
                            line != NO_SUCCESSOR && !(arms_return && line.starts_with("return "))
                        }) {
                            continue;
                        }
                        let unlifted = self.unlifted_on_arm(arm, join);
                        if unlifted > 0 {
                            self.unlifted_instructions += unlifted;
                            let note = format!(
                                "{}// {} instructions not lifted",
                                "  ".repeat(indent + 1),
                                unlifted
                            );
                            lines.insert(0, note);
                        }
                    }

                    match (taken_lines.is_empty(), else_lines.is_empty()) {
                        // Both arms only reach the join, so the test decides
                        // nothing that the output records.
                        (true, true) => {}
                        // Only the other arm has content: state it directly
                        // rather than as an empty `if` with an `else`.
                        (true, false) => {
                            self.push_line(indent, &format!("if (!({})) {{", condition));
                            self.lines.extend(else_lines);
                            self.push_line(indent, "}");
                        }
                        (false, true) => {
                            self.push_line(indent, &format!("if ({}) {{", condition));
                            self.lines.extend(taken_lines);
                            self.push_line(indent, "}");
                        }
                        (false, false) if else_lines.is_empty() => {
                            self.push_line(indent, &format!("if ({}) {{", condition));
                            self.lines.extend(taken_lines);
                            self.push_line(indent, "}");
                        }
                        (false, false) => {
                            self.push_line(indent, &format!("if ({}) {{", condition));
                            self.lines.extend(taken_lines);
                            self.push_line(indent, "}");
                            self.push_line(indent, "else {");
                            self.lines.extend(else_lines);
                            self.push_line(indent, "}");
                        }
                    }

                    cursor = region_follow;
                    self.state = state_at_branch;
                    if let Some(join) = cursor {
                        // Reached from both arms, so a binding survives only if
                        // neither arm redefined it.
                        let arms = arm_ends.iter().map(|(arm, _)| *arm).collect::<Vec<_>>();
                        let written = self.registers_written_between(&arms, Some(join));
                        let stored = self.places_stored_between(&arms, Some(join));
                        self.merge_state_at_join(&written, &stored);
                    }
                }
            }
        }

        true
    }

    /// Emit a natural loop as `while (true) { ... }`. Returns where control
    /// continues afterwards, or `None` if the body could not be structured.
    fn render_loop(&mut self, header: usize, indent: usize, depth: usize) -> Option<Option<usize>> {
        let loop_follow = self
            .regions
            .as_ref()
            .expect("regions")
            .loop_follow_of(header);
        self.push_line(indent, "while (true) {");
        self.loop_stack.push((header, loop_follow));
        // The header is re-entered by the back edge, so only bindings the loop
        // body never writes survive into it, and the same holds after the loop.
        let written = self.registers_written_between(&[header], None);
        let stored = self.places_stored_between(&[header], None);
        let entry_preds = self
            .regions
            .as_ref()
            .filter(|regions| regions.is_join(header))
            .map(|regions| regions.predecessors(header).to_vec());
        if let Some(preds) = entry_preds {
            self.resolve_join_stack_pointer(&preds);
        }
        // Measured from the x15 the entries agreed on above, not the branch
        // point's, and before the merge below drops x29. Both decisions on this
        // loop take this one answer.
        let header_frame = self.header_frame_offset();
        // The header also runs after every back edge, whose end state is not
        // recorded yet: the entry address holds only if the loop brings x15 back.
        if !self.loop_preserves_stack_pointer(header, header_frame) {
            self.state.reg_values.remove("x15");
        }
        let state_before = self.state.clone();
        // Before the merge below, and from the same write set it uses: a register
        // the merge keeps still holds its value, so annotating it would report a
        // loss that did not happen.
        self.record_loop_entry_candidates(header, &written);
        self.merge_state_at_join(&written, &stored);
        let ok = self.render_sequence(header, loop_follow, indent + 1, depth + 1);
        self.loop_stack.pop();
        self.push_line(indent, "}");
        if !ok {
            return None;
        }
        self.state = state_before;
        self.merge_state_at_join(&written, &stored);
        // The loop may leave after any iteration, so the entry address holds past
        // it only on the paths that bring x15 back to it.
        if !self.loop_preserves_stack_pointer(header, header_frame) {
            self.state.reg_values.remove("x15");
        }
        Some(loop_follow)
    }

    /// Emit a block's non-terminator instructions and classify its terminator.
    fn render_block_body(&mut self, id: usize, indent: usize) -> Flow {
        let Some(block) = self.block_by_id.get(&id).copied() else {
            return Flow::Ends;
        };

        for (at, ins) in block.instrs.iter().enumerate() {
            match ins.op {
                IROp::Call => self.emit_call(block, at, indent),
                IROp::LoadPool => self.lift_pool_load(ins),
                IROp::RuntimeCheck | IROp::Trap => {}
                IROp::Other => self.apply_other_lift(block, at, indent),
                IROp::Return => {
                    // An untracked result is unknown, not null: print the register
                    // like every other read, and show a pool constant's value.
                    let ret = self.lookup_reg(self.result_register);
                    self.push_line(indent, &format!("return {};", ret));
                    return Flow::Ends;
                }
                IROp::Jump => {
                    let target = self.branch_target_block(&ins.target);
                    return match target {
                        Some(t) => Flow::Goto(t),
                        None => {
                            self.emit_jump_out(&ins.target, indent);
                            Flow::Ends
                        }
                    };
                }
                IROp::Branch => {
                    let taken = self.branch_target_block(&ins.target);
                    if let Some(next) =
                        taken.filter(|t| self.va_to_id.get(&(ins.va + 4)) == Some(t))
                    {
                        return Flow::Goto(next);
                    }
                    let (mnemonic, ops) = split_instruction(&ins.src);
                    let condition = match self.branch_condition(&mnemonic, &ops) {
                        Some(c) => Self::clean_expr(c),
                        None => {
                            self.placeholder_ifs += 1;
                            "/* cond */".to_string()
                        }
                    };
                    let not_taken = self
                        .regions
                        .as_ref()
                        .expect("regions")
                        .successors(id)
                        .iter()
                        .copied()
                        .find(|s| Some(*s) != taken);
                    return Flow::Branch {
                        condition,
                        taken,
                        not_taken,
                        raw_target: normalize_target(&ins.target),
                    };
                }
            }
        }

        // No terminator: falls through to the single successor.
        match self.regions.as_ref().expect("regions").successors(id) {
            [next] => Flow::Goto(*next),
            // What is printed next, after the enclosing `if` or back at the top
            // of the loop, is not reached from here, and nesting says it is. Any
            // other last instruction means the function was cut short: its code
            // goes on past what was decoded.
            [] if block
                .instrs
                .last()
                .is_some_and(|ins| matches!(ins.op, IROp::Call | IROp::Trap)) =>
            {
                self.push_line(indent, NO_SUCCESSOR);
                Flow::Ends
            }
            _ => Flow::Ends,
        }
    }

    /// Whether the path at hand returns through `id` with a result only it describes.
    ///
    /// A `return` is repeated in each arm that reaches it, so the state here is that arm's own and
    /// still knows what the result register holds.
    fn returns_its_own_value(&self, id: usize) -> bool {
        self.only_returns(id) && self.state.reg_values.contains_key(self.result_register)
    }

    /// Whether a block takes the frame down and returns, and does nothing else.
    fn only_returns(&self, id: usize) -> bool {
        let Some((last, rest)) = self
            .block_by_id
            .get(&id)
            .and_then(|b| b.instrs.split_last())
        else {
            return false;
        };
        last.op == IROp::Return
            && rest.iter().all(|ins| {
                let written = Self::instruction_writes(&ins.op, &ins.src);
                ins.op == IROp::Other
                    && !written.is_empty()
                    && written
                        .iter()
                        .all(|reg| matches!(reg.as_str(), "x15" | "x29" | "x30"))
            })
    }

    /// Whether a block already emitted may be emitted again, bounding how much
    /// is duplicated.
    ///
    /// Dart has no `goto`, so a shared continuation that is not the follow node
    /// of the branch being structured cannot be named at all: the only choices
    /// are to repeat it or to give up on restructuring the whole function.
    /// Giving up costs the nesting this function's other regions have, so
    /// repeating a small region is the smaller cost.
    ///
    /// The commonest instance is Dart's shared non-returning slow path for null,
    /// bounds and type checks: a few instructions ending in a throw or deopt
    /// stub, many predecessors, no successors. It post-dominates nothing, so it
    /// is never a follow node, and it alone accounted for 84% of the fallbacks.
    ///
    /// A repeated region may end at the innermost enclosing loop header, which
    /// renders as `continue;`. Any other loop header is still rejected: entering
    /// one would duplicate a nested loop body or target the wrong `continue`.
    ///
    /// The 16-block, 96-instruction budget bounds the remaining duplication and
    /// stays below the fourfold alternative's pathological tail.
    fn is_repeatable_region(&self, id: usize, follow: Option<usize>) -> bool {
        const MAX_REPEATED_BLOCKS: usize = 16;
        const MAX_REPEATED_INSTRUCTIONS: usize = 96;
        let Some(regions) = self.regions.as_ref() else {
            return false;
        };

        let mut seen: HashSet<usize> = HashSet::new();
        let mut instructions = 0usize;
        let enclosing_loop = self.loop_stack.last().map(|(header, _)| *header);
        let mut stack = vec![id];
        while let Some(block) = stack.pop() {
            if Some(block) == follow || Some(block) == enclosing_loop || !seen.insert(block) {
                continue;
            }
            if regions.is_loop_header(block) || seen.len() > MAX_REPEATED_BLOCKS {
                return false;
            }
            instructions += self.block_by_id.get(&block).map_or(0, |b| b.instrs.len());
            if instructions > MAX_REPEATED_INSTRUCTIONS {
                return false;
            }
            stack.extend(regions.successors(block).iter().copied());
        }
        true
    }

    /// How many instructions on an arm the lifter does not model.
    ///
    /// An arm that emits nothing may simply have no effect, or may be full of
    /// work the lifter cannot express. Treating the two alike would delete real
    /// computation, so the count decides, and it is reported at the site rather
    /// than only in aggregate.
    fn unlifted_on_arm(&self, arm: Option<usize>, stop: Option<usize>) -> usize {
        let Some(arm) = arm else { return 0 };
        if Some(arm) == stop {
            return 0;
        }
        let Some(regions) = self.regions.as_ref() else {
            // The caller adds this to a counter and prints it, so a sentinel
            // would overflow and render as a nonsense instruction count.
            return 0;
        };
        let mut unmodelled = 0usize;
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack = vec![arm];
        while let Some(id) = stack.pop() {
            if Some(id) == stop || !seen.insert(id) {
                continue;
            }
            if let Some(block) = self.block_by_id.get(&id) {
                for ins in &block.instrs {
                    if !matches!(ins.op, IROp::Other) {
                        continue;
                    }
                    let (mnemonic, _) = split_instruction(&ins.src);
                    if !Self::lifts_mnemonic(&mnemonic) {
                        unmodelled += 1;
                    }
                }
            }
            stack.extend(regions.successors(id).iter().copied());
        }
        unmodelled
    }

    /// Registers one IR instruction overwrites, for both emitters' merge rules.
    ///
    /// A pool load's `src` is its operand list alone (`x5, [x27, #0x10]`), so its
    /// destination is read from there; parsed as an instruction, the register is
    /// taken for the mnemonic and the write is lost. A call clobbers the volatile
    /// set (`(0..18)` swept in SPREG, which a call preserves, and omitted x18, which
    /// it does not), and so does `br`: it leaves the function for a callee that
    /// may write any of them.
    fn instruction_writes(op: &IROp, src: &str) -> Vec<String> {
        if matches!(op, IROp::LoadPool) {
            return split_operands(src)
                .first()
                .and_then(|o| canonical_reg(o))
                .into_iter()
                .collect();
        }
        let (mnemonic, ops) = split_instruction(src);
        let mut written = written_registers(&mnemonic, &ops);
        if matches!(op, IROp::Call) || mnemonic == "br" {
            written.extend(CALL_CLOBBERED_REGISTERS.iter().map(|r| (*r).to_string()));
            written.extend((0..32).map(|n| format!("d{n}")));
        }
        written
    }

    /// Registers a block leaves with a value it did not start with.
    ///
    /// What a spill saves is excluded between its push and its pop. The slow path of
    /// an allocation saves every live register around its call, so counting those
    /// writes would make every merge after an allocation forget the registers.
    ///
    /// Neither does a stub that saves the registers write them. The write barrier and
    /// the stack check call one on an arm of nearly every function.
    fn block_writes(&self, instrs: &[LlirInstr]) -> Vec<String> {
        let spills = register_spills(instrs);
        instrs
            .iter()
            .enumerate()
            .flat_map(|(at, ins)| {
                let mut written = Self::instruction_writes(&ins.op, &ins.src);
                let stub = (ins.op == IROp::Call)
                    .then(|| self.called_stub(&instrs[..at], &ins.target))
                    .flatten()
                    .filter(|stub| stub.preserves_registers);
                if let Some(stub) = stub {
                    written.retain(|reg| {
                        STUB_SCRATCH_REGISTERS.contains(&reg.as_str())
                            || (stub.writes_result && reg == "x0")
                    });
                }
                written.retain(|reg| {
                    !spills
                        .iter()
                        .any(|s| s.push < at && at <= s.pop && s.registers.contains(reg))
                });
                written
            })
            .collect()
    }

    /// Places one store writes, without the base a path-independent answer cannot
    /// name: any `.fN` may be the field another path reached through its own base.
    fn stored_places(src: &str) -> Vec<String> {
        let (mnemonic, ops) = split_instruction(src);
        let (mem, second) = match mnemonic.as_str() {
            "stur" | "str" | "strb" | "sturb" | "strh" | "sturh" if ops.len() >= 2 => {
                (&ops[1], None)
            }
            "stp" if ops.len() >= 3 && !is_frame_record_push(&ops) => {
                (&ops[2], Some(pair_stride(&ops[0])))
            }
            _ => return Vec::new(),
        };
        if parse_indexed_operand(mem).is_some() {
            return vec!["[".to_string()];
        }
        let Some((base, off)) = parse_mem_operand(mem) else {
            return Vec::new();
        };
        let place = |off: i64| match base.as_str() {
            "x29" => local_name(off),
            "x15" => "sp[".to_string(),
            _ => Self::field_expr("", off),
        };
        std::iter::once(place(off))
            .chain(second.map(|stride| place(off + stride)))
            .collect()
    }

    /// Registers written by any block reachable from `roots` before `stop`.
    ///
    /// A binding survives a merge only if no path into it redefines the
    /// register, which is exactly this set's complement.
    pub(crate) fn registers_written_between(
        &self,
        roots: &[usize],
        stop: Option<usize>,
    ) -> HashSet<String> {
        // The same rule `emit_flat` applies, so the two cannot disagree:
        // `block_writes` counts a call's clobbers, which the lifter drops, as a
        // write.
        self.blocks_between(roots, stop)
            .into_iter()
            .flat_map(|block| self.block_writes(&block.instrs))
            .collect()
    }

    /// Places stored to by any block reachable from `roots` before `stop`, in the
    /// form `mentions_place` matches against a register's value.
    fn places_stored_between(&self, roots: &[usize], stop: Option<usize>) -> HashSet<String> {
        self.blocks_between(roots, stop)
            .into_iter()
            .flat_map(|block| &block.instrs)
            .filter(|ins| matches!(ins.op, IROp::Other))
            .flat_map(|ins| Self::stored_places(&ins.src))
            .collect()
    }

    fn blocks_between(&self, roots: &[usize], stop: Option<usize>) -> Vec<&'a BasicBlock> {
        let mut found = Vec::new();
        let Some(regions) = self.regions.as_ref() else {
            return found;
        };
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack: Vec<usize> = roots.iter().copied().filter(|r| Some(*r) != stop).collect();

        while let Some(id) = stack.pop() {
            if Some(id) == stop || !seen.insert(id) {
                continue;
            }
            if let Some(block) = self.block_by_id.get(&id).copied() {
                found.push(block);
            }
            stack.extend(regions.successors(id).iter().copied());
        }
        found
    }

    /// Keep this block's end state when it precedes a join that can be
    /// annotated.
    ///
    /// A candidate may only come from the end state of the predecessor it is
    /// attributed to, and the join is emitted after all of them, so the state has
    /// to be kept: by the time the join renders, its merge has dropped exactly
    /// the bindings the annotation describes. Blocks that precede no annotatable
    /// join are not snapshotted, which keeps this off the hot path for the
    /// majority of blocks.
    fn snapshot_block_end(&mut self, block: usize) {
        let precedes_annotatable_merge = self.regions.as_ref().is_some_and(|regions| {
            regions.successors(block).iter().any(|succ| {
                (regions.is_join(*succ) && !regions.is_loop_header(*succ))
                    // A loop header's entry paths need the same treatment, and
                    // for the same reason: `render_loop` merges before the header
                    // renders, so by then the entry values are gone. The back edge
                    // is not an entry path - its value is never rendered at the
                    // header - so a block inside the loop is not snapshotted for it.
                    || (regions.is_loop_header(*succ) && !regions.in_loop(*succ, block))
            })
        });
        if !precedes_annotatable_merge {
            return;
        }
        self.block_snapshots.push(BlockSnapshot {
            block,
            reg_values: self.state.reg_values.clone(),
        });
    }

    /// The most recent recorded end state of `block`, with its capture index. A
    /// repeated region emits a block more than once, and it is the state the join
    /// actually merged - the last one before the join renders - that the candidate
    /// came from.
    fn latest_block_snapshot(&self, block: usize) -> Option<(usize, &BlockSnapshot)> {
        self.block_snapshots
            .iter()
            .enumerate()
            .rev()
            .find(|(_, snapshot)| snapshot.block == block)
    }

    /// Whether one predecessor of a join ended with x15 at another address.
    ///
    /// A predecessor with no recorded end state says nothing about the join. One
    /// that left x15 unbound does count: its address is unknown, so it cannot be
    /// shown to agree.
    fn predecessor_stack_pointer_differs(&self, pred: usize, sp: &str) -> bool {
        self.latest_block_snapshot(pred)
            .is_some_and(|(_, snapshot)| {
                !matches!(snapshot.reg_values.get("x15"), Some(v) if same_stack_address(v, sp))
            })
    }

    /// Whether the natural loop headed by `header` leaves x15 at the header's
    /// entry address on every path back to the header and on every path out of
    /// it; true for a block that heads no loop.
    ///
    /// The header renders once, from its entry paths, but also runs after every
    /// back edge, whose end state is never recorded before the header renders.
    /// The entry address describes the header only if the body brings x15 back
    /// there: a frame push balanced by its pop, not a push alone. The same holds
    /// for a path that leaves the loop, which runs after whichever iteration it
    /// exits from. The displacement from the entry address is tracked over the
    /// loop's blocks in an order where every in-loop predecessor that is not a
    /// back edge comes first, following offset arithmetic only (`add`/`sub` of
    /// an immediate on x15 or x29 from either, a `mov` between them, and a
    /// writeback whose base is x15). Any other x15 write ends that path's offset
    /// as unknown, which also keeps no name. An inner loop's header is entered
    /// from its forward edges the same way, so its back edges, like this
    /// header's, must arrive at the offset it was entered with.
    ///
    /// x29 is carried rather than decided on: a native call aligns x15 with an
    /// `and` the offset arithmetic cannot follow, and the frame pointer is what
    /// brings the address back, so following x15 across a call means following
    /// the save into x29 too. `header_frame` is x29's offset at the header's
    /// entry, read there by the caller because the loop's own write to x29 does
    /// not describe that entry.
    fn loop_preserves_stack_pointer(&self, header: usize, header_frame: Option<i64>) -> bool {
        let Some(regions) = self.regions.as_ref() else {
            return true;
        };
        if !regions.is_loop_header(header) {
            return true;
        }
        let order = self.loop_blocks_after_their_entries(header, regions);
        let position: HashMap<usize, usize> = order
            .iter()
            .enumerate()
            .map(|(index, block)| (*block, index))
            .collect();
        let returns = |frame: Option<i64>| {
            let offsets = self.loop_stack_pointer_offsets(header, &order, regions, frame);
            // A block with no successor constrains nothing: it returns, or it
            // ends at a `brk` or at a call that does not return.
            order.iter().enumerate().all(|(index, block)| {
                let exit = offsets[block].1;
                regions
                    .successors(*block)
                    .iter()
                    .all(|next| match position.get(next) {
                        // Out of the loop: the follow is given the entry address.
                        None => exit.pointer == Some(0),
                        // A back edge, to this header or to an inner loop's: its
                        // target's entry came from forward edges alone, so the edge
                        // must bring x15 back to them, and x29 too where one is
                        // known.
                        Some(&target) if target <= index => {
                            let entry = offsets[next].0;
                            exit.pointer.is_some()
                                && exit.pointer == entry.pointer
                                && (entry.frame.is_none() || exit.frame == entry.frame)
                        }
                        // A forward edge, already part of its target's agreement.
                        Some(_) => true,
                    })
            })
        };
        // A frame offset read at the entry that the back edges do not restore
        // holds on the first iteration only; a save inside the body does not
        // need it.
        returns(header_frame) || (header_frame.is_some() && returns(None))
    }

    /// The blocks of the natural loop headed by `header`, in an order where a
    /// block follows every in-loop predecessor that is not a back edge: reverse
    /// postorder from the header over the loop's own edges.
    fn loop_blocks_after_their_entries(&self, header: usize, regions: &Regions) -> Vec<usize> {
        let mut postorder = Vec::new();
        let mut seen: HashSet<usize> = HashSet::from([header]);
        let mut stack = vec![(header, 0usize)];
        while let Some((block, index)) = stack.pop() {
            let Some(&next) = regions.successors(block).get(index) else {
                postorder.push(block);
                continue;
            };
            stack.push((block, index + 1));
            if regions.in_loop(header, next) && seen.insert(next) {
                stack.push((next, 0));
            }
        }
        postorder.reverse();
        postorder
    }

    /// The x15 and x29 offsets from the header's entry address at the entry and
    /// at the end of each loop block, listed in `order`; `None` per register
    /// where no single offset describes it.
    fn loop_stack_pointer_offsets(
        &self,
        header: usize,
        order: &[usize],
        regions: &Regions,
        header_frame: Option<i64>,
    ) -> HashMap<usize, (StackPointerOffsets, StackPointerOffsets)> {
        let mut offsets: HashMap<usize, (StackPointerOffsets, StackPointerOffsets)> =
            HashMap::with_capacity(order.len());
        for &block in order {
            let entry = if block == header {
                StackPointerOffsets {
                    pointer: Some(0),
                    frame: header_frame,
                }
            } else {
                // A predecessor already in the map is a forward edge. One that
                // is not is a back edge, to this header or to an inner loop's,
                // which `loop_preserves_stack_pointer` checks against this
                // entry.
                let entries: Vec<StackPointerOffsets> = regions
                    .predecessors(block)
                    .iter()
                    .filter(|pred| regions.in_loop(header, **pred))
                    .filter_map(|pred| offsets.get(pred).map(|&(_, exit)| exit))
                    .collect();
                // The two registers agree independently, so predecessors that
                // disagree about x29 alone leave x15 known.
                StackPointerOffsets {
                    pointer: Self::agreed_offset(entries.iter().map(|entry| entry.pointer)),
                    frame: Self::agreed_offset(entries.iter().map(|entry| entry.frame)),
                }
            };
            let exit = self.stack_pointer_after_block(block, entry);
            offsets.insert(block, (entry, exit));
        }
        offsets
    }

    /// The offset all of `offsets` share, or `None` where one of them is unknown
    /// or any two disagree. A block with no entry in the list is entered from no
    /// block of this loop, so nothing is known about it.
    fn agreed_offset(offsets: impl Iterator<Item = Option<i64>>) -> Option<i64> {
        let offsets: Vec<Option<i64>> = offsets.collect();
        let first = (*offsets.first()?)?;
        offsets
            .iter()
            .all(|offset| *offset == Some(first))
            .then_some(first)
    }

    /// The x15 and x29 offsets at the end of `block`, given the offsets at its
    /// entry, with `None` for each once a write the offset arithmetic cannot
    /// follow reaches it.
    fn stack_pointer_after_block(
        &self,
        block: usize,
        entry: StackPointerOffsets,
    ) -> StackPointerOffsets {
        let Some(block) = self.block_by_id.get(&block) else {
            return StackPointerOffsets::UNKNOWN;
        };
        let mut offsets = entry;
        for ins in block.instrs.iter() {
            offsets = Self::stack_pointer_after(offsets, &ins.op, &ins.src);
        }
        offsets
    }

    /// The x15 and x29 offsets after one instruction.
    ///
    /// `add`/`sub` of an immediate on one of the two from either of them, a
    /// `mov` between them and a writeback whose base is x15 are the forms that
    /// carry an offset over. Any other write leaves an address the offset does
    /// not describe, and carrying the offset past it would name a slot from a
    /// value that no longer holds. A call writes neither register: the clobbered
    /// set is R0 to R14, R16 to R18 and LR, and a Dart call preserves the stack
    /// and frame pointers.
    fn stack_pointer_after(
        offsets: StackPointerOffsets,
        op: &IROp,
        src: &str,
    ) -> StackPointerOffsets {
        let (mnemonic, ops) = split_instruction(src);
        let written = Self::instruction_writes(op, src);
        StackPointerOffsets {
            pointer: Self::offset_after(offsets, "x15", &mnemonic, &ops, &written),
            frame: Self::offset_after(offsets, "x29", &mnemonic, &ops, &written),
        }
    }

    /// The offset `reg` holds after one instruction, given the offsets before it.
    fn offset_after(
        offsets: StackPointerOffsets,
        reg: &str,
        mnemonic: &str,
        ops: &[String],
        written: &[String],
    ) -> Option<i64> {
        if let Some((base, Some(displacement))) = index_writeback(ops) {
            if base == "x15" && reg == "x15" {
                return offsets.followed(reg)?.checked_add(displacement);
            }
        }
        if mnemonic == "mov"
            && ops.len() == 2
            && ops[0] == reg
            && (ops[1] == "x15" || ops[1] == "x29")
        {
            return offsets.followed(&ops[1]);
        }
        if matches!(mnemonic, "add" | "sub") && ops.len() == 3 && ops[0] == reg {
            if let (Some(base), Some(immediate)) = (offsets.followed(&ops[1]), parse_int(&ops[2])) {
                let immediate = if mnemonic == "sub" {
                    -immediate
                } else {
                    immediate
                };
                return base.checked_add(immediate);
            }
        }
        if written.iter().any(|write| write == reg) {
            return None;
        }
        offsets.followed(reg)
    }

    /// The x29 offset at the loop header's entry, relative to the x15 the header
    /// holds there, when the state binds both to addresses from one stack base.
    ///
    /// The header's entry address is its x15 binding, so x29 is only usable to
    /// the extent that it stands in a known relation to that address. Where the
    /// state says nothing about x29, or binds it to another base, the loop starts
    /// with no frame offset and the save into x29 is not followed. Read at the
    /// header's entry: once the loop body has run, the state describes the exit
    /// rather than the entry, and the merge that drops x29 hides it entirely.
    fn header_frame_offset(&self) -> Option<i64> {
        let pointer = self
            .state
            .reg_values
            .get("x15")
            .and_then(|value| parse_stack_base_offset(value))?;
        let frame = self
            .state
            .reg_values
            .get("x29")
            .and_then(|value| parse_stack_base_offset(value))?;
        if !same_stack_address(&pointer.0, &frame.0) {
            return None;
        }
        Some(frame.1 - pointer.1)
    }

    /// Name the stack pointer at a join from the predecessors that reach it.
    ///
    /// `merge_state_at_join` keeps x15 whatever a predecessor did, because a
    /// frame push is balanced and the value at the join is normally the same on
    /// every path. That value is the branch point's, though, and the branch
    /// point is neither arm's address once an arm pushes: keeping it names a
    /// slot no path reaches, and dropping it whenever an arm pushed reads
    /// `reg15` at a join every path leaves at one address. The flat emitter
    /// takes the address from the predecessors, and this is the same rule. Where
    /// they disagree no single path describes the slot, and a name taken from one
    /// of them is a wrong address rather than a missing one, so it is dropped.
    fn resolve_join_stack_pointer(&mut self, preds: &[usize]) {
        // The first recorded predecessor, bound or not: one that left x15 unbound
        // is an unknown address and cannot agree with anything.
        let Some(first) = preds
            .iter()
            .find_map(|p| self.latest_block_snapshot(*p))
            .map(|(_, snapshot)| snapshot.reg_values.get("x15").cloned())
        else {
            // No predecessor left a recorded end state, so nothing about the
            // incoming paths is known and the merge's binding stands.
            return;
        };
        let agreed = first.filter(|sp| {
            !preds
                .iter()
                .any(|p| self.predecessor_stack_pointer_differs(*p, sp))
        });
        match agreed {
            Some(sp) => {
                self.state.reg_values.insert("x15".to_string(), sp);
            }
            None => {
                self.state.reg_values.remove("x15");
            }
        }
    }

    /// The audit id of one predecessor's end state as cited by one join.
    ///
    /// The capture index is part of it because a repeated region snapshots a
    /// block twice, and the two are different states; the join is part of it
    /// because the record is what that join dropped along that path.
    fn join_snapshot_id(join: usize, pred: usize, capture: usize) -> String {
        format!("join:{}:pred:{}:{}", join, pred, capture)
    }

    /// Record the snapshots one register's candidates cite, once each.
    ///
    /// The whole register map goes in, not only the cited register: a snapshot
    /// listing just the value being claimed is a restatement of the claim rather
    /// than something it can disagree with.
    fn record_join_snapshots(&mut self, join: usize, provenance: &[JoinCandidateProvenance]) {
        if !annotation_provenance_wanted() {
            return;
        }
        for candidate in provenance {
            if self
                .join_provenance
                .snapshots
                .iter()
                .any(|snapshot| snapshot.snapshot_id == candidate.snapshot_id)
            {
                continue;
            }
            let Some(registers) =
                self.latest_block_snapshot(candidate.pred)
                    .and_then(|(capture, snapshot)| {
                        // The id is rebuilt rather than trusted: a snapshot recorded
                        // under an id that does not name its own capture is how a
                        // value from a sibling path would pass unnoticed.
                        (Self::join_snapshot_id(join, candidate.pred, capture)
                            == candidate.snapshot_id)
                            .then(|| {
                                let mut registers: Vec<(String, String)> = snapshot
                                    .reg_values
                                    .iter()
                                    .map(|(reg, value)| (reg.clone(), value.clone()))
                                    .collect();
                                registers.sort();
                                registers
                            })
                    })
            else {
                continue;
            };
            self.join_provenance.snapshots.push(ValueSnapshot {
                snapshot_id: candidate.snapshot_id.clone(),
                // The path this snapshot is the end state of, not the join that
                // dropped it - the same key the loop site records, and the one
                // the shared checker pairs against the candidate's own
                // `path_key`. Naming the join here made that pairing agree with
                // itself for a value borrowed from any sibling predecessor.
                site_key: SiteKey(JOIN_PATH_KIND, candidate.pred as u64),
                registers,
            });
        }
    }

    /// Remember the values the join's merge is about to drop, one attribution per
    /// predecessor that carried a usable one.
    ///
    /// The predecessor set is the join's own, not the branch's two arms: a join
    /// can have a third incoming path. An arm root is not the block whose end
    /// state produced the value either: the arm's last block is, and it is that
    /// block a candidate is attributed to.
    ///
    /// Completeness is coverage of that predecessor set, not rendered arity:
    /// dedup can collapse three covered predecessors into one rendered value and
    /// the claim is still exhaustive.
    pub(crate) fn record_join_candidates(
        &mut self,
        join: usize,
        preds: &[usize],
        written: &HashSet<String>,
    ) {
        if preds.is_empty() {
            return;
        }
        let mut regs: Vec<String> = written
            .iter()
            .filter(|reg| pinned_value(reg).is_none() && *reg != "x15" && !is_float_reg(reg))
            .cloned()
            .collect();
        regs.sort();

        for reg in regs {
            // Ascending predecessor id, which `Regions::predecessors` already is,
            // and re-established by the shared order in case it ever is not.
            let provenance = ordered_join_candidate_provenance(preds.iter().filter_map(|pred| {
                let (capture, snapshot) = self.latest_block_snapshot(*pred)?;
                let value = Self::capped_expr(snapshot.reg_values.get(&reg)?)?;
                // Both filters, here rather than at render time: a candidate that
                // cannot be rendered is not a candidate this predecessor
                // contributed, and counting it as coverage would let an
                // unrenderable value claim the exhaustive form.
                (is_recordable_annotation_candidate(value)
                    && is_informative_annotation_candidate(value))
                .then(|| JoinCandidateProvenance {
                    pred: *pred,
                    value: value.to_string(),
                    snapshot_id: Self::join_snapshot_id(join, *pred, capture),
                })
            }));
            if provenance.is_empty() {
                continue;
            }
            self.record_join_snapshots(join, &provenance);
            let complete = preds
                .iter()
                .all(|pred| provenance.iter().any(|candidate| candidate.pred == *pred));
            let values = rendered_candidate_values(&provenance);
            self.join_candidates.insert(
                (join, reg.clone()),
                JoinCandidates {
                    complete,
                    values,
                    provenance,
                },
            );
            self.join_candidate_regs.entry(join).or_default().push(reg);
        }
        if let Some(regs) = self.join_candidate_regs.get_mut(&join) {
            regs.sort();
            regs.dedup();
        }
    }

    /// The audit id of one entry predecessor's end state as cited by one loop
    /// header. Same shape as the join form and a different prefix, so the two key
    /// spaces stay disjoint at a block that is both.
    fn loop_snapshot_id(header: usize, pred: usize, capture: usize) -> String {
        format!("loop:{}:pred:{}:{}", header, pred, capture)
    }

    /// Record the snapshots one loop-entry candidate list cites, once each.
    ///
    /// The whole register map goes in, not only the cited register: a snapshot
    /// listing just the value being claimed is a restatement of the claim rather
    /// than something it can disagree with.
    fn record_loop_entry_snapshots(
        &mut self,
        header: usize,
        provenance: &[JoinCandidateProvenance],
    ) {
        if !annotation_provenance_wanted() {
            return;
        }
        for candidate in provenance {
            if self
                .loop_provenance
                .snapshots
                .iter()
                .any(|snapshot| snapshot.snapshot_id == candidate.snapshot_id)
            {
                continue;
            }
            let Some(registers) =
                self.latest_block_snapshot(candidate.pred)
                    .and_then(|(capture, snapshot)| {
                        // The id is rebuilt rather than trusted: a snapshot recorded
                        // under an id that does not name its own capture is how a
                        // value from a sibling entry path would pass unnoticed.
                        (Self::loop_snapshot_id(header, candidate.pred, capture)
                            == candidate.snapshot_id)
                            .then(|| {
                                let mut registers: Vec<(String, String)> = snapshot
                                    .reg_values
                                    .iter()
                                    .map(|(reg, value)| (reg.clone(), value.clone()))
                                    .collect();
                                registers.sort();
                                registers
                            })
                    })
            else {
                continue;
            };
            self.loop_provenance.snapshots.push(ValueSnapshot {
                snapshot_id: candidate.snapshot_id.clone(),
                // The path this snapshot is the end state of, not the site that
                // dropped it: the checker pairs it against the candidate's own
                // `path_key`, and naming the header here would make that pairing
                // agree with itself for a value from any entry arm.
                site_key: SiteKey(JOIN_PATH_KIND, candidate.pred as u64),
                registers,
            });
        }
    }

    /// Remember the values the loop header's merge is about to drop, one
    /// attribution per non-back-edge predecessor that carried a usable one.
    ///
    /// Capture is per predecessor, and that is the whole difficulty of this site.
    /// `render_loop` merges before the header renders, so at a header reached from
    /// two arms holding 7 and 9 the merged state holds the drop, not both values:
    /// reading it there produces correct-looking output at single-entry headers and
    /// silently nothing at exactly the multi-entry headers this site owns.
    ///
    /// The back edge is excluded by construction. Its value is not rendered at the
    /// header, so it is not an entry value, and the temporal qualifier in the
    /// literal is what keeps the claim honest: only what held on entry.
    ///
    /// Every loop header is this site's, whatever its predecessor count. A header
    /// reached from several arms is also a join, and the join capture declines it.
    pub(crate) fn record_loop_entry_candidates(
        &mut self,
        header: usize,
        written: &HashSet<String>,
    ) {
        let entry_preds: Vec<usize> = {
            let Some(regions) = self.regions.as_ref() else {
                return;
            };
            regions
                .predecessors(header)
                .iter()
                .copied()
                .filter(|pred| !regions.in_loop(header, *pred))
                .collect()
        };
        if entry_preds.is_empty() {
            return;
        }
        // Recorded whatever the capture below finds, because it is the site
        // classification the literal and the audit key both read. A header with no
        // usable candidate simply has nothing to annotate.
        self.loop_annotation_sites.insert(header);

        let mut regs: Vec<String> = written
            .iter()
            .filter(|reg| pinned_value(reg).is_none() && *reg != "x15" && !is_float_reg(reg))
            .cloned()
            .collect();
        regs.sort();

        for reg in regs {
            // Ascending predecessor id, which `Regions::predecessors` already is,
            // through the same shared order the join site uses: the rendered list
            // and the audit array deduplicate by first occurrence over it, and two
            // independent orders would disagree while both being stable across runs.
            let provenance =
                ordered_join_candidate_provenance(entry_preds.iter().filter_map(|pred| {
                    let (capture, snapshot) = self.latest_block_snapshot(*pred)?;
                    let value = Self::capped_expr(snapshot.reg_values.get(&reg)?)?;
                    (is_recordable_annotation_candidate(value)
                        && is_informative_annotation_candidate(value))
                    .then(|| JoinCandidateProvenance {
                        pred: *pred,
                        value: value.to_string(),
                        snapshot_id: Self::loop_snapshot_id(header, *pred, capture),
                    })
                }));
            if provenance.is_empty() {
                continue;
            }
            self.record_loop_entry_snapshots(header, &provenance);
            let values = rendered_candidate_values(&provenance);
            self.join_candidates.insert(
                (header, reg.clone()),
                JoinCandidates {
                    // There is one loop form, never the exhaustive one. The
                    // temporal qualifier already scopes the claim to entry, so it
                    // asserts no present value and needs no exhaustiveness marker -
                    // and the back-edge value, which is not rendered here, is
                    // exactly what an exhaustive claim would be wrong about.
                    complete: false,
                    values,
                    provenance,
                },
            );
            self.join_candidate_regs
                .entry(header)
                .or_default()
                .push(reg);
        }
        if let Some(regs) = self.join_candidate_regs.get_mut(&header) {
            regs.sort();
            regs.dedup();
        }
    }

    /// Append evidence for values lost at a join without rebinding the
    /// register. This runs after every analysis and code rewrite.
    /// Bring every recorded snapshot into the namespace the body ended up in.
    ///
    /// Snapshots are captured at an arm end, before the naming pass, so their
    /// register values spell locals `argN` / `local_mN`. The candidates that cite
    /// them are replayed into `slotN` / `tmpN` at insertion, and
    /// `check_snapshot`'s rule is *audit-internal* - "every candidate's value is in
    /// the snapshot its own id names" - so leaving the two sides in different
    /// namespaces makes a sound emitter report violations.
    ///
    /// Renaming both sides is sound precisely because that rule compares the audit
    /// against itself: it asks whether the value the annotation shows was present in
    /// the state the snapshot recorded, and a consistent renaming of both preserves
    /// exactly that. The rules that do reach outside the audit - `ir` and `loop_ir` -
    /// check site keys, path keys and binding loss, never value spellings, so they
    /// are unaffected.
    pub(crate) fn normalize_provenance_namespace(&mut self) {
        if self.identifier_renames.is_empty() {
            return;
        }
        let renames = self.identifier_renames.clone();
        for stream in [
            &mut self.join_provenance,
            &mut self.loop_provenance,
            &mut self.call_provenance,
        ] {
            for snapshot in &mut stream.snapshots {
                for (_, value) in &mut snapshot.registers {
                    *value = replay_identifier_renames(value, &renames);
                }
            }
        }
    }

    pub(crate) fn append_join_annotations(&mut self) {
        // Before the loop, so a later annotation cannot make an identifier look live.
        let live = live_identifier_tokens(&self.lines);
        let mut inserts: Vec<PlannedJoinAnnotation> = Vec::new();
        let mut omissions: Vec<PlannedCapOmission> = Vec::new();
        for anchor in &self.join_annotation_anchors {
            let mut next_line = 0usize;
            for original in &anchor.lines {
                // ponytail: an untracked return is neither an anchor nor a target.
                // Relocation takes the first line from the top carrying the anchor's
                // registers, so `return reg0;` let a join's candidates land on an
                // unrelated earlier read or displace a correct one. Lift once
                // relocation is bounded to the join's own lines.
                if is_untracked_return(original) {
                    continue;
                }
                let original_tokens = register_tokens(original);
                if original_tokens.is_empty() {
                    continue;
                }
                let Some(relative) = self.lines[next_line..].iter().position(|line| {
                    !is_untracked_return(line)
                        && original_tokens.iter().all(|reg| {
                            unrecovered_value_spellings(reg)
                                .iter()
                                .any(|spelling| contains_identifier_token(line, spelling))
                        })
                }) else {
                    // No emitted line carries this anchor's registers, so a candidate
                    // set that exists is never offered to any gate. This is the only
                    // loss on this path that happens before the gates, and it was the
                    // last silent one: the gates below record every drop they take, so
                    // without this row "every drop is accounted" was a claim about one
                    // branch rather than about the function.
                    let lost: Vec<(String, String)> = original_tokens
                        .iter()
                        .filter_map(|reg| {
                            self.join_candidates
                                .get(&(anchor.join, reg.clone()))
                                .map(|candidates| (reg.clone(), candidates.values.join(", ")))
                        })
                        .collect();
                    let loop_site = self.loop_annotation_sites.contains(&anchor.join);
                    let (loss_site, site_tag) = if loop_site {
                        (LOOP_LOSS_SITE, LOOP_SITE_TAG)
                    } else {
                        (JOIN_LOSS_SITE, JOIN_LOSS_SITE)
                    };
                    for (reg, rendered) in lost {
                        let provenance = if loop_site {
                            &mut self.loop_provenance
                        } else {
                            &mut self.join_provenance
                        };
                        record_filter_rejection(
                            provenance,
                            FilterRejection {
                                loss_site,
                                site_key: SiteKey(site_tag, anchor.join as u64),
                                register: reg,
                                reason: "no_line_carries_register",
                                rendered,
                            },
                        );
                    }
                    continue;
                };
                let line_index = next_line + relative;
                next_line = line_index + 1;
                let line = &self.lines[line_index];
                for (start, end) in Self::code_identifiers(line) {
                    let Some(reg) = canonical_register_spelling(&line[start..end]) else {
                        continue;
                    };
                    if !anchor
                        .candidate_regs
                        .iter()
                        .any(|candidate| candidate == &reg)
                    {
                        continue;
                    }
                    let Some(candidates) = self.join_candidates.get(&(anchor.join, reg.clone()))
                    else {
                        continue;
                    };
                    if let Some(raw) = candidates
                        .values
                        .iter()
                        .find(|value| !is_recordable_annotation_candidate(value))
                    {
                        // Judged on the raw value, before any rename, so this is a
                        // different drop from the gate below and cannot be folded into
                        // it. Recorded so "every rejection on this path is accounted"
                        // is true of the function rather than of one branch of it.
                        // Invariant across the R33 change, so it cannot explain the
                        // reconciliation gap - which is exactly why it is worth having
                        // counted rather than assumed.
                        let rendered = raw.clone();
                        let loop_site = self.loop_annotation_sites.contains(&anchor.join);
                        let (loss_site, site_tag, provenance) = if loop_site {
                            (LOOP_LOSS_SITE, LOOP_SITE_TAG, &mut self.loop_provenance)
                        } else {
                            (JOIN_LOSS_SITE, JOIN_LOSS_SITE, &mut self.join_provenance)
                        };
                        record_filter_rejection(
                            provenance,
                            FilterRejection {
                                loss_site,
                                site_key: SiteKey(site_tag, anchor.join as u64),
                                register: reg.clone(),
                                reason: "not_recordable_raw",
                                rendered,
                            },
                        );
                        continue;
                    }
                    // Captured before the naming pass, inserted after it, so the
                    // spelling must be brought forward before anything judges it.
                    // `arg0.f8` becomes `slot0.f8`, still a field access on an
                    // identifier the reader can find; `local_m32.f8` becomes
                    // `tmp7.f8`, which the filter below then rejects as one gap
                    // decorating another - correctly, and it was only surviving
                    // because the stale spelling hid it.
                    let renamed: Vec<String> = candidates
                        .values
                        .iter()
                        .map(|value| replay_identifier_renames(value, &self.identifier_renames))
                        .collect();
                    // Re-judged on the text that will actually be emitted, which is
                    // what `candidate_form` promises and what an independent scan of
                    // the output checks.
                    //
                    // Every rejection here is recorded. Bringing the spelling forward
                    // is what makes these gates fire at all: `local_m32.f8` passed
                    // capture and becomes `tmp7.f8`, which `is_opaque_temporary` then
                    // rejects. So this is where the annotations lost this round actually
                    // go, and a silent `continue` would have made a drop of roughly two
                    // thousand per sample invisible - the same accounting gap the cap
                    // ledger exists to prevent.
                    let rejection = renamed.iter().find_map(|value| {
                        if !is_recordable_annotation_candidate(value) {
                            Some((value, "not_recordable"))
                        } else if !is_informative_annotation_candidate(value) {
                            Some((value, "opaque_after_rename"))
                        } else if !candidate_names_only_live_locals(value, &live) {
                            Some((value, "names_absent_identifier"))
                        } else {
                            None
                        }
                    });
                    if let Some((value, reason)) = rejection {
                        let rendered = value.clone();
                        let loop_site = self.loop_annotation_sites.contains(&anchor.join);
                        let (loss_site, site_tag, provenance) = if loop_site {
                            (LOOP_LOSS_SITE, LOOP_SITE_TAG, &mut self.loop_provenance)
                        } else {
                            (JOIN_LOSS_SITE, JOIN_LOSS_SITE, &mut self.join_provenance)
                        };
                        record_filter_rejection(
                            provenance,
                            FilterRejection {
                                loss_site,
                                // Declared key space, as in `record_cap_omissions`: tag
                                // `loop`, label `loop_entry`.
                                site_key: SiteKey(site_tag, anchor.join as u64),
                                register: reg.clone(),
                                reason,
                                rendered,
                            },
                        );
                        continue;
                    }
                    debug_assert!(
                        candidates.values.iter().all(|value| {
                            candidates
                                .provenance
                                .iter()
                                .any(|candidate| candidate.value == *value)
                        }),
                        "join annotation candidate must come from an arm-end snapshot"
                    );
                    let literal = if self.loop_annotation_sites.contains(&anchor.join) {
                        &LOOP_ENTRY_ANNOTATION
                    } else if candidates.complete {
                        &EXHAUSTIVE_JOIN_ANNOTATION
                    } else {
                        &NON_EXHAUSTIVE_JOIN_ANNOTATION
                    };
                    let annotation = literal.render(&renamed);
                    // At most one annotation per register spelling on a final
                    // line. Repeated structured renderings can map different
                    // joins to the same textual site; retaining all would make
                    // a single `regN` look like a chain of independently valid
                    // values. First anchor wins, in deterministic render order.
                    if inserts
                        .iter()
                        .any(|existing| existing.line == line_index && existing.at == end)
                    {
                        // Recorded, because this is the last unaccounted drop on this
                        // path and its size is unknown until it is counted. It is a
                        // different fact from the gates above: nothing about this value
                        // is wrong, the coordinate is simply already claimed.
                        let loop_site = self.loop_annotation_sites.contains(&anchor.join);
                        let (loss_site, site_tag, provenance) = if loop_site {
                            (LOOP_LOSS_SITE, LOOP_SITE_TAG, &mut self.loop_provenance)
                        } else {
                            (JOIN_LOSS_SITE, JOIN_LOSS_SITE, &mut self.join_provenance)
                        };
                        record_filter_rejection(
                            provenance,
                            FilterRejection {
                                loss_site,
                                site_key: SiteKey(site_tag, anchor.join as u64),
                                register: reg.clone(),
                                reason: "coordinate_already_claimed",
                                rendered: annotation.clone(),
                            },
                        );
                        continue;
                    }
                    let planned = inserts
                        .iter()
                        .filter(|existing| existing.line == line_index)
                        .map(|existing| existing.text.len())
                        .sum::<usize>();
                    // Whole or not at all. A span cut to fit leaves an unclosed
                    // comment opener, and every consumer that parses comments
                    // then reads the rest of the file as one.
                    let omitted = if !rendered_annotation_is_safe(&annotation) {
                        Some(UNSAFE_SPAN)
                    } else if annotation.len() > MAX_JOIN_ANNOTATION {
                        Some(ANNOTATION_BUDGET)
                    } else if line.len() + planned + annotation.len() > MAX_JOIN_ANNOTATED_LINE {
                        Some(LINE_BUDGET)
                    } else {
                        None
                    };
                    if let Some(reason) = omitted {
                        // Collected here and routed after the loop: the anchors
                        // are borrowed for the whole walk, and a silent drop is
                        // the failure this row exists to make impossible.
                        omissions.push(PlannedCapOmission {
                            join: anchor.join,
                            register: reg,
                            rendered: annotation,
                            reason,
                            line_len: line.len(),
                            planned_len: planned,
                        });
                        continue;
                    }
                    inserts.push(PlannedJoinAnnotation {
                        line: line_index,
                        at: end,
                        text: annotation,
                        join: anchor.join,
                        register: reg,
                    });
                }
            }
        }
        self.record_cap_omissions(omissions);
        inserts.sort_unstable_by(|left, right| {
            right
                .line
                .cmp(&left.line)
                .then_with(|| right.at.cmp(&left.at))
        });
        for planned in &inserts {
            self.lines[planned.line].insert_str(planned.at, &planned.text);
        }
        self.record_join_annotation_provenance(&inserts);
        self.record_loop_entry_annotation_provenance(&inserts);
    }

    /// Route each dropped annotation to its own site's stream.
    ///
    /// Site classification is read from `loop_annotation_sites`, exactly as the
    /// literal choice and the audit key read it, so a loop header cannot be
    /// counted against the join site's ledger row.
    fn record_cap_omissions(&mut self, omissions: Vec<PlannedCapOmission>) {
        for omission in omissions {
            let loop_site = self.loop_annotation_sites.contains(&omission.join);
            let (loss_site, site_tag, provenance) = if loop_site {
                (LOOP_LOSS_SITE, LOOP_SITE_TAG, &mut self.loop_provenance)
            } else {
                (JOIN_LOSS_SITE, JOIN_LOSS_SITE, &mut self.join_provenance)
            };
            record_cap_omission(
                provenance,
                CapOmissionFacts {
                    loss_site,
                    // The key tag, not the loss-site label. The two coincide at the join
                    // site and diverge at the loop site: the declared key space is
                    // `("loop", header)` while the label is `loop_entry`, which is the
                    // pairing `LOSS_SITE_OF_TAG` in the reconciler states and its own
                    // fixture uses. `loop_entry` is not a member of `SITE_TAGS`, so
                    // keying by the label put these rows in no declared space at all.
                    //
                    // It survived because neither validator reads an omission row: the
                    // reconciler filters to `record == "annotation"` and the provenance
                    // checker never mentions them. `annotation_caps.rs` asserts on the
                    // `loss_site` label, not the key, so it stayed green too.
                    site_key: SiteKey(site_tag, omission.join as u64),
                    register: omission.register,
                    rendered: omission.rendered,
                    budget: omission.reason,
                    line_len: omission.line_len,
                    planned_len: omission.planned_len,
                },
            );
        }
    }

    /// One audit row per emitted loop-entry annotation, keyed off the anchor that
    /// produced it.
    ///
    /// Both keys come off the planned insertion and the site classification made
    /// at capture, never off a second walk of the region tree: a key derived on its
    /// own path can name a real loop header with a real entry predecessor and a
    /// real drop of the same register while the annotation it labels was emitted at
    /// another block entirely, and every check that reads only the audit passes.
    ///
    /// The coordinate is not recorded here, as for the join rows: it is derived
    /// from the finished source. Rows go out in ascending output order, which is
    /// what lets that search stay monotonic.
    fn record_loop_entry_annotation_provenance(&mut self, inserts: &[PlannedJoinAnnotation]) {
        if !annotation_provenance_wanted() {
            return;
        }
        // Cloned before the closure: these run on `&mut self` while the
        // attribution mapping needs the map, and a borrow of both at once does not
        // typecheck.
        let renames = self.identifier_renames.clone();
        let mut ordered: Vec<&PlannedJoinAnnotation> = inserts.iter().collect();
        ordered.sort_by(|left, right| {
            left.line
                .cmp(&right.line)
                .then_with(|| left.at.cmp(&right.at))
        });
        let records: Vec<PendingAnnotationRecord> = ordered
            .iter()
            .filter_map(|planned| {
                // Only this site's annotations, decided by the classification the
                // literal was chosen from. The join rows exclude the same blocks,
                // so one annotation is claimed once.
                if !self.loop_annotation_sites.contains(&planned.join) {
                    return None;
                }
                let candidates = self
                    .join_candidates
                    .get(&(planned.join, planned.register.clone()))?;
                Some(PendingAnnotationRecord {
                    loss_site: LOOP_LOSS_SITE,
                    site_key: SiteKey(LOOP_SITE_TAG, planned.join as u64),
                    // The block whose rendered body this annotation was placed
                    // in, from the same planned insertion the key above comes
                    // off. An external reader resolves it in the emitted IR and
                    // asks whether a loop-tagged label is what that block earns.
                    anchor: SiteKey(JOIN_PATH_KIND, planned.join as u64),
                    register: planned.register.clone(),
                    rendered: planned.text.clone(),
                    // Every attribution, duplicates included: two entry arms
                    // carrying one value are one rendered value and two rows, and
                    // this is where the second survives.
                    candidates: candidates
                        .provenance
                        .iter()
                        .map(|candidate| CandidateAttribution {
                            path_key: SiteKey(JOIN_PATH_KIND, candidate.pred as u64),
                            // The same replay the rendered span went through, so the
                            // attribution and the emitted text cannot disagree.
                            // `VAL-PROV-COMPLETE-015` count 5 compares them directly.
                            value: replay_identifier_renames(&candidate.value, &renames),
                            snapshot_id: candidate.snapshot_id.clone(),
                        })
                        .collect(),
                })
            })
            .collect();
        self.loop_provenance.records.extend(records);
    }

    /// One audit row per emitted annotation, keyed off the anchor that produced
    /// it.
    ///
    /// The site and the register come from the planned insertion, not from a
    /// second derivation: a key computed on its own path can name a real join
    /// with a real predecessor and a real drop of the same register while the
    /// annotation it labels was emitted somewhere else entirely, and every check
    /// that reads only the audit passes. Taken off the anchor, that mismatch
    /// cannot be expressed.
    ///
    /// The coordinate is not recorded here; it is derived from the finished
    /// artifact by locating the rendered span. Records go out in ascending output
    /// order, which is what lets that search stay monotonic.
    fn record_join_annotation_provenance(&mut self, inserts: &[PlannedJoinAnnotation]) {
        if !annotation_provenance_wanted() {
            return;
        }
        // Cloned before the closure: these run on `&mut self` while the
        // attribution mapping needs the map, and a borrow of both at once does not
        // typecheck.
        let renames = self.identifier_renames.clone();
        let mut ordered: Vec<&PlannedJoinAnnotation> = inserts.iter().collect();
        ordered.sort_by(|left, right| {
            left.line
                .cmp(&right.line)
                .then_with(|| left.at.cmp(&right.at))
        });
        let records: Vec<PendingAnnotationRecord> = ordered
            .iter()
            .filter_map(|planned| {
                // A loop header can be a join as well, and its candidates share
                // this anchor table. Its annotation is a loop site's, so claiming
                // it here would put two site-tagged records at one output
                // coordinate - the double claim the site precedence exists to
                // avoid.
                if self
                    .regions
                    .as_ref()
                    .is_some_and(|regions| regions.is_loop_header(planned.join))
                {
                    return None;
                }
                let candidates = self
                    .join_candidates
                    .get(&(planned.join, planned.register.clone()))?;
                Some(PendingAnnotationRecord {
                    loss_site: JOIN_LOSS_SITE,
                    site_key: SiteKey(JOIN_LOSS_SITE, planned.join as u64),
                    // Same anchor the key above is read off, recorded so the
                    // derivation is inspectable: the IR says whether that block
                    // is the multi-predecessor non-header a join label claims.
                    anchor: SiteKey(JOIN_PATH_KIND, planned.join as u64),
                    register: planned.register.clone(),
                    rendered: planned.text.clone(),
                    // Every attribution, duplicates included: two predecessors
                    // carrying one value are one rendered value and two rows, and
                    // this is where the second survives.
                    candidates: candidates
                        .provenance
                        .iter()
                        .map(|candidate| CandidateAttribution {
                            path_key: SiteKey(JOIN_PATH_KIND, candidate.pred as u64),
                            // Same replay as the rendered span, for the same reason
                            // as the loop site above.
                            value: replay_identifier_renames(&candidate.value, &renames),
                            snapshot_id: candidate.snapshot_id.clone(),
                        })
                        .collect(),
                })
            })
            .collect();
        self.join_provenance.records.extend(records);
    }

    /// Drop register bindings that a merge cannot attribute to one path. A
    /// register no path in the merged region writes still holds whatever it held
    /// on entry, and a reserved register holds the same value everywhere.
    ///
    /// SPREG is exempt for a different reason, and the distinction matters. It
    /// is not pinned, because the prologue's `sub x15, x15, #N` genuinely
    /// changes it and the frame offset has to be tracked or slot addresses come
    /// out wrong. But frames are balanced, so in the common case every path into
    /// a join leaves the same stack pointer: the write that changes it is in the
    /// prologue, which dominates. The caller drops x15 after this merge where
    /// the predecessors disagree, which happens when one arm pushed call
    /// arguments and another did not. Dropping it here instead costs 11,717
    /// stack slot references, which degrade to `reg15` for no correctness gain.
    ///
    /// The join site then takes x15 from the predecessors' recorded end states,
    /// by `resolve_join_stack_pointer`, and drops it where they disagree or
    /// where one of them left it unbound. A loop header drops it separately, in
    /// `render_loop`, where the loop does not bring the stack pointer back to
    /// its entry address.
    ///
    /// A binding also goes when a path stored to the place its text names: the
    /// register was not written, but the text no longer reads what it holds. The same
    /// goes for a text that names a written register.
    fn merge_state_at_join(&mut self, written: &HashSet<String>, stored: &HashSet<String>) {
        let outdated = |value: &str| {
            stored.iter().any(|place| mentions_place(value, place))
                || FuncEmitter::code_identifiers(value).any(|(start, end)| {
                    canonical_reg(&value[start..end]).is_some_and(|reg| written.contains(&reg))
                })
        };
        self.state.reg_values.retain(|reg, value| {
            pinned_value(reg).is_some()
                || reg == "x15"
                || !(written.contains(reg) || outdated(value))
        });
        // A pre-call value describes one path. Past a merge that any path could
        // have written the register on, it describes no path in particular, and
        // an annotation carrying it would be a claim about the wrong one.
        self.state
            .call_clobbers
            .retain(|reg, clobber| !(written.contains(reg) || outdated(&clobber.value)));
        self.state.last_cmp = None;
        self.state.selector_hints.clear();
        self.state.outgoing.clear();
    }
}
