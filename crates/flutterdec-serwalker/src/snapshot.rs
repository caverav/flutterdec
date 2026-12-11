use std::collections::HashMap;

use crate::cluster::{
    decide_cluster, resolve_entrypoints, resolve_instructions_len_for_code_objects, ClassCluster,
    Cluster, CodeCluster,
};
use crate::constants::{
    self, ClassKind, MAGIC_BYTES, OBJECT_START_ALIGNMENT, SNAPSHOT_MAGIC_NUMBER_SZ,
};
use crate::instruction_table::{parse_instr_table_from_rodata, InstructionTable};
use crate::profile_reader::{
    profile::{ClassTagKind, DataProfile},
    select_data_profile,
};
use crate::program_roots::structs::ProgramRoots;
use crate::program_roots::{parse_dispatch_table, parse_field_table, parse_object_store};
use crate::stream::Stream;
use crate::utils::{decode_tags_for_kind, DecodedTags};

#[derive(Default)]
enum SnapshotKind
// Snapshot::Kind, snapshot.h:24. There is no kModule variant.
{
    Full,
    FullCore,
    FullJIT,
    FullAOT, // Full + AOT code, this is the one we care about, as this is how flutter builds projects
    #[default]
    None,
    Invalid,
}

impl TryFrom<u64> for SnapshotKind {
    type Error = &'static str;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(SnapshotKind::Full),
            1 => Ok(SnapshotKind::FullCore),
            2 => Ok(SnapshotKind::FullJIT),
            3 => Ok(SnapshotKind::FullAOT),
            4 => Ok(SnapshotKind::None),
            5 => Ok(SnapshotKind::Invalid),
            _ => Err("Invalid snapshot kind: header corrupt, or not a snapshot at all."),
        }
    }
}

/// Which of the two data snapshots a `DataSnapshot` was read from. The Dart VM
/// serializes them with the same format, except for the String cluster (see
/// `StringSerializationCluster`), the roots at the end, and the class table, which
/// only the isolate snapshot carries.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapshotScope {
    #[default]
    Isolate,
    Vm,
}

#[derive(Default)]
pub struct InstructionsSnapshot {
    pub image_size: u64,
    pub image_va: u64,
}

#[derive(Default)]
pub struct DataSnapshot {
    pub clusters: HashMap<u32, Box<dyn Cluster>>,
    cluster_order: Vec<u32>, // used in the fill step to know which cluster's read_fill function to call
    pub(crate) roots: ProgramRoots,
    pub(crate) instruction_table: InstructionTable,
    pub(crate) class_table: HashMap<i32, usize>, // maps a CID to an index into ClassCluster::objs

    magic_bytes: u32,
    clustered_size: u64,
    kind: SnapshotKind,
    scope: SnapshotScope,

    /// The VM data snapshot, attached to the isolate snapshot once it parsed and
    /// passed every cross-check. The isolate snapshot numbers its base objects
    /// (`1..=num_base_objects`) exactly like the VM snapshot numbers its objects.
    vm_snapshot: Option<Box<DataSnapshot>>,

    data_profile: DataProfile,
    version_hash: String,
    features: String,

    num_base_objects: u64,
    num_objects: u64,
    num_clusters: u64,

    instr_table_len: usize,
    instr_table_offset: usize,

    start_of_alloc_area: usize,
    start_of_fill_area: usize,

    end_of_alloc_area: usize,
    end_of_fill_area: usize,
}

impl DataSnapshot {
    pub(crate) fn cid_for_class_kind(&self, class_kind: ClassKind) -> anyhow::Result<u32> {
        self.data_profile
            .class_kind_to_cid
            .get(&class_kind)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("profile has no CID for {class_kind:?}"))
    }

    pub(crate) fn get_cluster<T: Cluster + 'static>(&self, kind: ClassKind) -> anyhow::Result<&T> {
        let cid = self.cid_for_class_kind(kind)?;
        let key = cid << 2;
        let cluster = self.clusters.get(&key).ok_or_else(|| {
            anyhow::anyhow!("flags-0 cluster for {kind:?} (CID {cid}) is missing")
        })?;

        cluster.as_any().downcast_ref::<T>().ok_or_else(|| {
            anyhow::anyhow!(
                "flags-0 cluster for {kind:?} (CID {cid}) is not {}",
                std::any::type_name::<T>()
            )
        })
    }

    pub(crate) fn get_cluster_mut<T: Cluster + 'static>(
        &mut self,
        kind: ClassKind,
    ) -> anyhow::Result<&mut T> {
        let cid = self.cid_for_class_kind(kind)?;
        let key = cid << 2;
        let cluster = self.clusters.get_mut(&key).ok_or_else(|| {
            anyhow::anyhow!("flags-0 cluster for {kind:?} (CID {cid}) is missing")
        })?;

        cluster.as_any_mut().downcast_mut::<T>().ok_or_else(|| {
            anyhow::anyhow!(
                "flags-0 cluster for {kind:?} (CID {cid}) is not {}",
                std::any::type_name::<T>()
            )
        })
    }

    /// The snapshot whose clusters hold `reference_id`: this one for its own
    /// objects, the attached VM snapshot for an isolate base object that the VM
    /// snapshot serialized. `None` for a reference no snapshot holds: null, the
    /// VM's own fixed base objects (`1..=` the VM's `num_base_objects`, created
    /// by the runtime and never written), or a base reference before a VM snapshot
    /// is attached (`walk_snapshot` always attaches one).
    pub(crate) fn snapshot_for_ref_id(&self, reference_id: u32) -> Option<&DataSnapshot> {
        if u64::from(reference_id) > self.num_base_objects {
            return Some(self);
        }
        self.vm_snapshot
            .as_deref()
            .filter(|vm| u64::from(reference_id) > vm.num_base_objects)
    }

    /// Attaches the VM data snapshot after checking that it is the one this
    /// isolate snapshot was built on. Each failed check is an error that names the
    /// invariant with the expected and the found value; the isolate snapshot is
    /// unchanged.
    pub(crate) fn attach_vm_snapshot(&mut self, vm: DataSnapshot) -> anyhow::Result<()> {
        anyhow::ensure!(
            vm.scope == SnapshotScope::Vm,
            "attached snapshot was not read as a VM snapshot (expected scope {:?}, found {:?})",
            SnapshotScope::Vm,
            vm.scope
        );
        anyhow::ensure!(
            self.scope == SnapshotScope::Isolate,
            "a VM snapshot can only be attached to an isolate snapshot (expected scope {:?}, found {:?})",
            SnapshotScope::Isolate,
            self.scope
        );
        // parse_header already validated the format of both version strings;
        // here they only have to agree.
        anyhow::ensure!(
            vm.version_hash == self.version_hash,
            "VM snapshot version hash {} differs from the isolate snapshot's {}",
            vm.version_hash,
            self.version_hash
        );
        anyhow::ensure!(
            vm.features == self.features,
            "VM snapshot features {:?} differ from the isolate snapshot's {:?}",
            vm.features,
            self.features
        );
        anyhow::ensure!(
            self.num_base_objects == vm.num_objects,
            "isolate snapshot declares {} base objects, but the VM snapshot has {} objects",
            self.num_base_objects,
            vm.num_objects
        );
        self.vm_snapshot = Some(Box::new(vm));
        Ok(())
    }

    pub(crate) fn cluster_by_ref_id(
        &self,
        reference_id: u32,
    ) -> anyhow::Result<Option<&dyn Cluster>> {
        match self.snapshot_for_ref_id(reference_id) {
            Some(owner) => owner.own_cluster_by_ref_id(reference_id),
            None => Ok(None),
        }
    }

    fn own_cluster_by_ref_id(&self, reference_id: u32) -> anyhow::Result<Option<&dyn Cluster>> {
        let mut left = 0;
        let mut right = self.cluster_order.len();

        // use the fact that ref ids are sequential identifiers to setup a fast binary search
        while left < right {
            let middle = left + (right - left) / 2;
            let key = self.cluster_order[middle];
            let cluster = self.clusters.get(&key).ok_or_else(|| {
                anyhow::anyhow!("cluster_order contains missing cluster key {key}")
            })?;

            if cluster.first_ref_id() <= reference_id {
                left = middle + 1;
            } else {
                right = middle;
            }
        }

        let Some(candidate_index) = left.checked_sub(1) else {
            return Ok(None);
        };
        let key = self.cluster_order[candidate_index];
        let cluster = self
            .clusters
            .get(&key)
            .ok_or_else(|| anyhow::anyhow!("cluster_order contains missing cluster key {key}"))?;

        if cluster.object_by_ref_id(reference_id).is_none() {
            return Ok(None);
        }

        Ok(Some(cluster.as_ref()))
    }

    fn parse_version_and_features(&mut self, stream: &mut Stream) -> anyhow::Result<()> {
        let version_and_features = stream.read_c_string()?;

        // The version hash is 32 raw bytes with no terminator. `get` keeps a
        // short or non-UTF-8-boundary string an error instead of panicking in
        // `split_off`.
        let (version_hash, features) = version_and_features
            .get(..constants::VERSION_HASH_LENGTH)
            .zip(version_and_features.get(constants::VERSION_HASH_LENGTH..))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "snapshot version string is shorter than {} bytes",
                    constants::VERSION_HASH_LENGTH
                )
            })?;
        anyhow::ensure!(
            version_hash.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "snapshot version hash is not {} hexadecimal characters",
            constants::VERSION_HASH_LENGTH
        );

        self.version_hash = version_hash.to_owned();
        self.features = features.to_owned();
        Ok(())
    }

    fn parse_header(
        &mut self,
        stream: &mut Stream,
        profile: Option<DataProfile>,
    ) -> anyhow::Result<()> {
        self.magic_bytes = stream.read_raw_u32()?;

        if self.magic_bytes != MAGIC_BYTES {
            anyhow::bail!("Not a snapshot...")
        }

        self.clustered_size = stream
            .read_raw_u64()?
            .checked_add(SNAPSHOT_MAGIC_NUMBER_SZ as u64)
            .ok_or_else(|| anyhow::anyhow!("snapshot length overflow"))?;
        self.kind =
            SnapshotKind::try_from(stream.read_raw_u64()?).map_err(|e| anyhow::anyhow!(e))?;

        if !matches!(&self.kind, SnapshotKind::FullAOT) {
            anyhow::bail!("Serwalker currently supports FullAOT snapshots only.");
        }

        self.parse_version_and_features(stream)?;

        let mut features = Vec::new();
        for feature in self.features.split_ascii_whitespace() {
            features.push(String::from(feature));
        }

        let data_profile = match profile {
            Some(profile) => profile,
            None => select_data_profile(&self.version_hash, &features)?,
        };
        self.data_profile = data_profile;
        /*
        if !self
            .features
            .split_ascii_whitespace()
            .any(|feature| feature == "compressed-pointers")
        {
            anyhow::bail!("Serwalker currently requires a compressed-pointers snapshot");
        }
        */

        self.num_base_objects = stream.read_unsigned()?;
        self.num_objects = stream.read_unsigned()?;
        self.num_clusters = stream.read_unsigned()?;

        self.instr_table_len = stream.read_unsigned()? as usize;
        self.instr_table_offset = stream.read_unsigned()? as usize;
        Ok(())
    }

    fn parse_clusters(&mut self, stream: &mut Stream) -> anyhow::Result<()> {
        let mut curr_ref_id: u64 = self.num_base_objects + 1; // all objects are numbered starting from num_base_objects + 1

        self.start_of_alloc_area = stream.get_current_pos();
        for _cluster_idx in 0..self.num_clusters {
            let encoded_tags = stream.read()?;
            let tags = match self.data_profile.class_tag_kind {
                ClassTagKind::PackedCidAndCanonical => u32::try_from(encoded_tags),
                ClassTagKind::ObjectHeader | ClassTagKind::ObjectHeaderDeeplyImmutable => {
                    u32::try_from(encoded_tags)
                        .or_else(|_| i32::try_from(encoded_tags as i64).map(|tags| tags as u32))
                }
            }
            .map_err(|_| anyhow::anyhow!("Cluster tags {encoded_tags:#x} exceed 32 bits"))?;
            let decoded_tags: DecodedTags =
                decode_tags_for_kind(tags, self.data_profile.class_tag_kind);
            let read_cid = decoded_tags.get_cid();

            let class_kind = if read_cid < self.data_profile.num_predefined_cids {
                *self.data_profile.cid_map.get(&read_cid).ok_or_else(|| {
                    anyhow::anyhow!("A suitable mapping wasn't found for CID: {read_cid}")
                })?
            } else {
                ClassKind::Instance
            };

            let mut cluster = decide_cluster(class_kind).map_err(|reason| {
                anyhow::anyhow!("Couldn't find cluster implementation for CID {read_cid}: {reason}")
            })?;

            cluster.set_metadata(
                tags,
                read_cid,
                decoded_tags.is_immutable(),
                decoded_tags.is_canonical(),
            );
            cluster.set_snapshot_scope(self.scope);
            cluster.read_alloc(&mut curr_ref_id, stream, &self.data_profile)?;

            // Composite key exactly as suggested to PR reviewer
            let key = read_cid << 2
                | ((decoded_tags.is_canonical() as u32) << 1)
                | (decoded_tags.is_immutable() as u32);
            self.clusters.insert(key, cluster);
            self.cluster_order.push(key);
        }
        self.end_of_alloc_area = stream.get_current_pos();

        // ASSERT_EQUAL(next_ref_index_ - kFirstReference, num_objects_)
        // app_snapshot.cc:9591. Cheapest possible desync detector.
        let allocated = curr_ref_id - 1;
        if allocated != self.num_objects {
            anyhow::bail!(
                "alloc pass allocated {allocated} refs, header declares {}",
                self.num_objects
            );
        }

        self.start_of_fill_area = stream.get_current_pos();
        for key in self.cluster_order.iter() {
            let cluster = self.clusters.get_mut(key).ok_or_else(|| {
                anyhow::anyhow!("cluster_order contains missing cluster key {key}")
            })?;
            (*cluster).read_fill(stream, &self.data_profile)?;
        }
        self.end_of_fill_area = stream.get_current_pos();
        if self.scope == SnapshotScope::Isolate {
            // we need this to resolve class names associated with Type objects.
            // The VM snapshot has no Class cluster: its classes are created by the runtime.
            self.build_class_table()?;
        }
        Ok(())
    }

    fn build_class_table(&mut self) -> anyhow::Result<()> {
        let class_table = {
            let class_cluster = self.get_cluster::<ClassCluster>(ClassKind::Class)?;

            let mut class_table = HashMap::with_capacity(class_cluster.objs.len());
            for (index, class) in class_cluster.objs.iter().enumerate() {
                if class.id == ClassKind::Illegal as i32 {
                    anyhow::bail!("class at cluster index {index} has an illegal CID");
                    // should never happen
                }

                if let Some(previous_index) = class_table.insert(class.id, index) {
                    anyhow::bail!(
                        "duplicate class CID {} at cluster indexes {previous_index} and {index}",
                        class.id
                    );
                }
            }

            class_table
        };

        self.class_table = class_table;
        Ok(())
    }

    fn parse_roots(&mut self, stream: &mut Stream) -> anyhow::Result<()> {
        let object_store = parse_object_store(stream, &self.data_profile)?;
        let field_table = parse_field_table(stream)?;
        let shared_field_table = parse_field_table(stream)?;
        let dispatch_table = parse_dispatch_table(stream)?;

        self.roots = ProgramRoots::new(
            object_store,
            field_table,
            shared_field_table,
            dispatch_table,
        );
        Ok(())
    }

    /// The roots of a VM snapshot, `VMDeserializationRoots::ReadRoots`: only refs,
    /// back to back, up to the end of the clustered stream. What they are depends
    /// on the Dart version. Dart 3.5 reads one ref for the symbol table, then one
    /// per VM stub `Code`. Dart 3.11.1 first reads one ref per predefined symbol,
    /// then the symbol table, then the stub `Code` refs. The roots are not used
    /// here, so the check does not depend on that count: every root must be a ref
    /// in `1..=num_objects`, there must be at least one, and they must end exactly
    /// at the clustered size. A wrong cluster layout makes at least one of these
    /// fail, whichever version wrote the snapshot.
    fn parse_vm_roots(&mut self, stream: &mut Stream) -> anyhow::Result<()> {
        let clustered_end = self.clustered_end()?;
        let mut roots = Vec::new();
        while stream.get_current_pos() < clustered_end {
            let reference_id = stream.read_ref_id()?;
            anyhow::ensure!(
                (1..=self.num_objects).contains(&u64::from(reference_id)),
                "VM root reference {reference_id} is outside 1..={}",
                self.num_objects
            );
            roots.push(reference_id);
        }
        anyhow::ensure!(
            stream.get_current_pos() == clustered_end,
            "VM roots ended at offset {}, but the header declares {clustered_end}",
            stream.get_current_pos()
        );
        anyhow::ensure!(!roots.is_empty(), "VM snapshot has no roots");
        Ok(())
    }

    fn clustered_end(&self) -> anyhow::Result<usize> {
        usize::try_from(self.clustered_size)
            .map_err(|_| anyhow::anyhow!("snapshot length does not fit in usize"))
    }

    fn parse_instruction_table(&mut self, stream: &mut Stream) -> anyhow::Result<()> {
        self.instruction_table = parse_instr_table_from_rodata(stream)?;
        Ok(())
    }

    fn resolve_entrypoints(&mut self) -> anyhow::Result<()> {
        resolve_entrypoints(
            &mut self.clusters,
            &self.instruction_table,
            self.instr_table_len,
        )
    }
}

pub fn parse_instr_snapshot(
    stream: &mut Stream,
    snapshot: &mut DataSnapshot,
) -> anyhow::Result<InstructionsSnapshot> {
    let instructions_snapshot = InstructionsSnapshot {
        image_size: stream.read_raw_u64()?,
        ..Default::default()
    };

    let code_cluster = snapshot.get_cluster_mut::<CodeCluster>(ClassKind::Code)?;
    resolve_instructions_len_for_code_objects(
        code_cluster,
        instructions_snapshot.image_size as usize,
    )?;

    Ok(instructions_snapshot)
}

pub fn parse_data_snapshot(
    stream: &mut Stream,
    profile: Option<DataProfile>,
) -> anyhow::Result<DataSnapshot> {
    let mut snapshot = DataSnapshot::default();

    snapshot.parse_header(stream, profile)?;
    snapshot.parse_clusters(stream)?;
    snapshot.parse_roots(stream)?;

    let clustered_end = snapshot.clustered_end()?;
    anyhow::ensure!(
        stream.get_current_pos() == clustered_end,
        "clustered snapshot ended at offset {}, but its header declares {clustered_end}",
        stream.get_current_pos()
    );

    stream.seek(clustered_end)?;
    stream.align_stream(OBJECT_START_ALIGNMENT)?;

    if snapshot.instr_table_offset == 0 {
        anyhow::ensure!(
            snapshot.instr_table_len == 0,
            "snapshot declares an instruction table but has no ROData offset"
        );
    } else {
        let instruction_table_start = stream
            .get_current_pos()
            .checked_add(snapshot.instr_table_offset)
            .ok_or_else(|| anyhow::anyhow!("instruction-table offset overflow"))?;
        stream.seek(instruction_table_start)?; // during Dart deserialization, this occurs BEFORE the deserialization of the clustered stream, but that order doesn't matter as long
        snapshot.parse_instruction_table(stream)?; // as we make up for it by implementing the post-load operation for the clusters that depend on the table, and invoke them after this line here
    }

    snapshot.resolve_entrypoints()?; // this is the equivalent of the CodeDeserializationCluster's PostLoad operation

    Ok(snapshot)
}

#[cfg(test)]
impl DataSnapshot {
    /// A snapshot that holds one String cluster, numbered like a parsed one:
    /// `strings` get the reference IDs `num_base_objects + 1..`.
    pub(crate) fn synthetic_with_strings(
        scope: SnapshotScope,
        num_base_objects: u64,
        strings: &[&str],
    ) -> DataSnapshot {
        use crate::cluster::_StringCluster;
        use crate::raw_object::_String;

        let cid = ClassKind::_String as u32;
        let mut profile = DataProfile::default();
        profile.class_kind_to_cid.insert(ClassKind::_String, cid);
        let mut cluster = _StringCluster::default();
        cluster.set_metadata(0, cid, false, false);
        cluster.first_ref_id = u32::try_from(num_base_objects + 1).unwrap();
        cluster.objs = strings
            .iter()
            .map(|text| {
                Box::new(_String {
                    code_units: text.encode_utf16().collect(),
                    internal_str: (*text).into(),
                    ..Default::default()
                })
            })
            .collect();
        let mut snapshot = DataSnapshot {
            scope,
            data_profile: profile,
            version_hash: crate::constants::DART_3_11_1_SNAPSHOT_HASH.into(),
            features: "product no-code_comments arm64 compressed-pointers".into(),
            num_base_objects,
            num_objects: num_base_objects + strings.len() as u64,
            ..Default::default()
        };
        snapshot.clusters.insert(cid << 2, Box::new(cluster));
        snapshot.cluster_order.push(cid << 2);
        snapshot
    }
}

/// Parses the VM data snapshot, which resolves the isolate snapshot's base
/// objects. Only the clustered part is read: the VM instructions are never used,
/// so its instruction table and entry points are not resolved. The caller attaches
/// the result with `DataSnapshot::attach_vm_snapshot`, which cross-checks it
/// against the isolate snapshot.
pub fn parse_vm_data_snapshot(
    stream: &mut Stream,
    profile: Option<DataProfile>,
) -> anyhow::Result<DataSnapshot> {
    let mut snapshot = DataSnapshot {
        scope: SnapshotScope::Vm,
        ..Default::default()
    };

    snapshot.parse_header(stream, profile)?;
    snapshot.parse_clusters(stream)?;
    snapshot.parse_vm_roots(stream)?;
    Ok(snapshot)
}

#[cfg(test)]
#[path = "info_producer/tests.rs"]
mod v4_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{DART_3_11_1_SNAPSHOT_HASH, SIGNED_M, UNSIGNED_M};

    pub(super) fn leb(mut value: u64, marker: u8) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let low = (value & 0x7f) as u8;
            let rest = value >> 7;
            if rest == 0 && low <= (0xff - marker) {
                out.push(low + marker);
                return out;
            }
            out.push(low);
            value = rest;
        }
    }

    /// Snapshot header, snapshot.h:36. magic(u32) + length(i64) + kind(i64) as
    /// raw little endian, then 32 version chars and a NUL terminated feature
    /// string, then five LEB128 counts.
    pub(super) struct Header {
        pub(super) kind: u64,
        pub(super) version: String,
        pub(super) features: String,
        pub(super) num_base_objects: u64,
        pub(super) num_objects: u64,
        pub(super) num_clusters: u64,
    }

    impl Default for Header {
        fn default() -> Self {
            Self {
                kind: 3, // kFullAOT
                version: DART_3_11_1_SNAPSHOT_HASH.into(),
                features: "product no-code_comments arm64 compressed-pointers".into(),
                num_base_objects: 42,
                num_objects: 1000,
                num_clusters: 7,
            }
        }
    }

    impl Header {
        pub(super) fn encode(&self, magic: u32) -> Vec<u8> {
            let mut b = Vec::new();
            b.extend_from_slice(&magic.to_le_bytes());
            b.extend_from_slice(&0u64.to_le_bytes());
            b.extend_from_slice(&self.kind.to_le_bytes());
            b.extend_from_slice(self.version.as_bytes());
            b.extend_from_slice(self.features.as_bytes());
            b.push(0);
            for v in [
                self.num_base_objects,
                self.num_objects,
                self.num_clusters,
                0, // instructions table length
                0, // instructions table offset
            ] {
                b.extend_from_slice(&leb(v, UNSIGNED_M));
            }
            b
        }
    }

    fn parse(bytes: &[u8]) -> anyhow::Result<DataSnapshot> {
        let mut snap = DataSnapshot::default();
        let mut stream = Stream::new(bytes);
        snap.parse_header(&mut stream, None)?;
        Ok(snap)
    }

    fn snapshot_with_class_cluster(cid: u32) -> DataSnapshot {
        let mut snapshot = DataSnapshot::default();
        snapshot
            .data_profile
            .class_kind_to_cid
            .insert(ClassKind::Class, cid);
        let mut cluster = ClassCluster::default();
        cluster.set_metadata(0, cid, false, false);
        cluster.obj_count = 3;
        snapshot.clusters.insert(cid << 2, Box::new(cluster));
        snapshot
    }

    #[test]
    fn typed_cluster_lookup_uses_profile_cid_and_allows_mutation() {
        let mut snapshot = snapshot_with_class_cluster(700);
        let cluster = snapshot
            .get_cluster::<ClassCluster>(ClassKind::Class)
            .unwrap();
        assert_eq!(cluster.cid(), 700);
        assert_eq!(cluster.obj_count, 3);

        snapshot
            .get_cluster_mut::<ClassCluster>(ClassKind::Class)
            .unwrap()
            .obj_count = 7;

        assert_eq!(
            snapshot
                .get_cluster::<ClassCluster>(ClassKind::Class)
                .unwrap()
                .obj_count,
            7
        );
    }

    #[test]
    fn typed_cluster_lookup_reports_missing_profile_mapping_and_cluster() {
        let mut snapshot = DataSnapshot::default();
        let error = snapshot
            .get_cluster::<ClassCluster>(ClassKind::Class)
            .err()
            .unwrap();
        assert!(error.to_string().contains("profile has no CID"));
        assert!(snapshot
            .get_cluster_mut::<ClassCluster>(ClassKind::Class)
            .is_err());

        snapshot
            .data_profile
            .class_kind_to_cid
            .insert(ClassKind::Class, 700);
        let error = snapshot
            .get_cluster::<ClassCluster>(ClassKind::Class)
            .err()
            .unwrap();
        assert!(error.to_string().contains("CID 700"));
        assert!(error.to_string().contains("is missing"));
        assert!(snapshot
            .get_cluster_mut::<ClassCluster>(ClassKind::Class)
            .is_err());
    }

    #[test]
    fn typed_cluster_lookup_rejects_wrong_rust_type() {
        let mut snapshot = snapshot_with_class_cluster(700);
        let error = snapshot
            .get_cluster::<CodeCluster>(ClassKind::Class)
            .err()
            .unwrap();
        assert!(error.to_string().contains("CID 700"));
        assert!(error.to_string().contains("CodeCluster"));
        assert!(snapshot
            .get_cluster_mut::<CodeCluster>(ClassKind::Class)
            .is_err());
        assert_eq!(
            snapshot
                .get_cluster::<ClassCluster>(ClassKind::Class)
                .unwrap()
                .obj_count,
            3
        );
    }

    #[test]
    fn typed_cluster_lookup_does_not_fall_back_to_flagged_clusters() {
        let mut snapshot = snapshot_with_class_cluster(700);
        snapshot.clusters.remove(&(700 << 2));
        for flags in 1..4 {
            let mut cluster = ClassCluster::default();
            cluster.set_metadata(0, 700, flags & 1 != 0, flags & 2 != 0);
            snapshot
                .clusters
                .insert((700 << 2) | flags, Box::new(cluster));
        }

        assert!(snapshot
            .get_cluster::<ClassCluster>(ClassKind::Class)
            .is_err());
        assert!(snapshot
            .get_cluster_mut::<ClassCluster>(ClassKind::Class)
            .is_err());
    }

    #[test]
    fn parses_a_well_formed_header() {
        let h = Header::default();
        let snap = parse(&h.encode(MAGIC_BYTES)).unwrap();
        assert_eq!(snap.magic_bytes, MAGIC_BYTES);
        assert_eq!(snap.num_base_objects, 42);
        assert_eq!(snap.num_objects, 1000);
        assert_eq!(snap.num_clusters, 7);
    }

    /// The version hash is 32 raw chars with no terminator and the features
    /// string runs to the NUL, so the split is positional. Getting the length
    /// wrong silently corrupts both fields rather than failing.
    #[test]
    fn splits_version_from_features_at_thirty_two_chars() {
        let h = Header::default();
        let snap = parse(&h.encode(MAGIC_BYTES)).unwrap();
        assert_eq!(snap.version_hash, h.version);
        assert_eq!(
            snap.version_hash.len(),
            crate::constants::VERSION_HASH_LENGTH
        );
        assert_eq!(snap.features, h.features);
    }

    #[test]
    fn rejects_a_version_string_shorter_than_the_hash() {
        let h = Header {
            version: "short".into(),
            features: String::new(),
            ..Default::default()
        };
        let Err(error) = parse(&h.encode(MAGIC_BYTES)) else {
            panic!("short version string should be rejected");
        };
        assert!(
            error.to_string().contains("shorter than"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn rejects_a_non_hex_version_hash() {
        let h = Header {
            version: "z".repeat(crate::constants::VERSION_HASH_LENGTH),
            ..Default::default()
        };
        let Err(error) = parse(&h.encode(MAGIC_BYTES)) else {
            panic!("non-hex version hash should be rejected");
        };
        assert!(
            error.to_string().contains("hexadecimal"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn rejects_a_bad_magic() {
        let h = Header::default();
        assert!(parse(&h.encode(0xdeadbeef)).is_err());
    }

    #[test]
    fn rejects_an_out_of_range_snapshot_kind() {
        let h = Header {
            kind: 99,
            ..Default::default()
        };
        assert!(parse(&h.encode(MAGIC_BYTES)).is_err());
    }

    /// kFull=0, kFullCore=1, kFullJIT=2, kFullAOT=3, kNone=4, kInvalid=5.
    /// There is no kModule, so 5 must be the last valid value.
    #[test]
    fn snapshot_kind_numbering_matches_dart() {
        for k in 0..=5u64 {
            assert!(
                SnapshotKind::try_from(k).is_ok(),
                "kind {k} should be valid"
            );
        }
        assert!(
            SnapshotKind::try_from(6).is_err(),
            "there is no seventh kind"
        );
        assert!(matches!(
            SnapshotKind::try_from(3),
            Ok(SnapshotKind::FullAOT)
        ));
        assert!(matches!(SnapshotKind::try_from(4), Ok(SnapshotKind::None)));
    }

    /// The counts are ReadUnsigned (0x80), not Read (0xC0). Encoding them with
    /// the other marker must not silently produce plausible numbers.
    #[test]
    fn header_counts_use_the_unsigned_marker() {
        let h = Header {
            num_objects: 1000,
            ..Default::default()
        };
        let good = parse(&h.encode(MAGIC_BYTES)).unwrap();
        assert_eq!(good.num_objects, 1000);

        // Re-encode just the counts with the signed marker.
        let mut b = h.encode(MAGIC_BYTES);
        let prefix = 20 + h.version.len() + h.features.len() + 1;
        b.truncate(prefix);
        for v in [h.num_base_objects, h.num_objects, h.num_clusters, 0, 0] {
            b.extend_from_slice(&leb(v, SIGNED_M));
        }
        let wrong = parse(&b).unwrap();
        assert_ne!(
            wrong.num_objects, 1000,
            "wrong marker must not decode cleanly"
        );
    }

    #[test]
    fn truncated_headers_error_instead_of_panicking() {
        let full = Header::default().encode(MAGIC_BYTES);
        for cut in [0, 4, 12, 20, 30, full.len() - 1] {
            assert!(
                parse(&full[..cut]).is_err(),
                "truncation at {cut} should error"
            );
        }
    }

    // Synthetic VM data snapshots

    pub(super) const VM_BASE_OBJECTS: u64 = 3;

    pub(super) fn vm_profile() -> DataProfile {
        crate::profile_reader::select_data_profile(
            DART_3_11_1_SNAPSHOT_HASH,
            &[
                "product".into(),
                "arm64".into(),
                "compressed-pointers".into(),
            ],
        )
        .unwrap()
    }

    /// The VM data snapshot with one canonical String cluster and no canonical-set
    /// layout, followed by `roots` as raw encoded bytes. `num_objects` counts the
    /// base objects too, as the Dart header does. The header length is patched so
    /// the clustered part ends where `roots` end.
    pub(super) fn vm_data_bytes(header: &Header, strings: &[&str], roots: &[u8]) -> Vec<u8> {
        let string_cid = vm_profile().class_kind_to_cid[&ClassKind::_String];
        let mut bytes = Header {
            version: header.version.clone(),
            features: header.features.clone(),
            num_clusters: 1,
            ..*header
        }
        .encode(MAGIC_BYTES);
        // ObjectHeader tags: CID at bit 12, canonical bit at bit 1
        bytes.extend(leb(u64::from(string_cid) << 12 | 2, SIGNED_M));
        bytes.extend(leb(strings.len() as u64, UNSIGNED_M));
        for text in strings {
            bytes.extend(leb((text.len() as u64) << 1, UNSIGNED_M));
        }
        for text in strings {
            bytes.extend(leb((text.len() as u64) << 1, UNSIGNED_M));
            bytes.extend_from_slice(text.as_bytes());
        }
        bytes.extend_from_slice(roots);
        let length = (bytes.len() - SNAPSHOT_MAGIC_NUMBER_SZ) as u64;
        bytes[SNAPSHOT_MAGIC_NUMBER_SZ..SNAPSHOT_MAGIC_NUMBER_SZ + 8]
            .copy_from_slice(&length.to_le_bytes());
        bytes
    }

    pub(super) fn vm_header(strings: usize) -> Header {
        Header {
            num_base_objects: VM_BASE_OBJECTS,
            num_objects: VM_BASE_OBJECTS + strings as u64,
            ..Default::default()
        }
    }

    /// Reference IDs as the VM roots write them: one byte each below 128.
    pub(super) fn encoded_roots(roots: &[u8]) -> Vec<u8> {
        roots.iter().map(|root| root | 0x80).collect()
    }

    fn parse_vm(bytes: &[u8]) -> anyhow::Result<DataSnapshot> {
        parse_vm_data_snapshot(&mut Stream::new(bytes), Some(vm_profile()))
    }

    #[test]
    fn a_vm_snapshot_parses_without_a_class_table_or_program_roots() {
        let bytes = vm_data_bytes(&vm_header(2), &["==", "add"], &encoded_roots(&[4, 5, 3]));
        let vm = parse_vm(&bytes).unwrap();
        assert_eq!(vm.scope, SnapshotScope::Vm);
        assert!(vm.class_table.is_empty());
        let cluster = vm.cluster_by_ref_id(5).unwrap().unwrap();
        assert_eq!(
            cluster.cid(),
            vm_profile().class_kind_to_cid[&ClassKind::_String]
        );
        assert_eq!(cluster.first_ref_id(), 4);
    }

    #[test]
    fn a_vm_snapshot_whose_roots_leave_the_object_range_is_rejected() {
        for root in [0u8, 6] {
            let bytes = vm_data_bytes(&vm_header(2), &["==", "add"], &encoded_roots(&[4, root]));
            let error = parse_vm(&bytes).err().unwrap().to_string();
            assert!(
                error.contains("outside 1..=5"),
                "root {root}: unexpected error {error}"
            );
        }
    }

    #[test]
    fn a_vm_snapshot_without_roots_is_rejected() {
        let bytes = vm_data_bytes(&vm_header(2), &["==", "add"], &[]);
        let error = parse_vm(&bytes).err().unwrap().to_string();
        assert!(error.contains("no roots"), "unexpected error {error}");
    }

    #[test]
    fn a_vm_snapshot_whose_last_root_is_cut_short_is_rejected() {
        // 0x01 is a continuation byte: the reference ID would run past the clustered end.
        let bytes = vm_data_bytes(&vm_header(2), &["==", "add"], &[0x84, 0x01]);
        assert!(parse_vm(&bytes).is_err());
    }

    #[test]
    fn a_vm_snapshot_whose_alloc_pass_disagrees_with_the_header_is_rejected() {
        let header = Header {
            num_objects: VM_BASE_OBJECTS + 3,
            ..vm_header(2)
        };
        let bytes = vm_data_bytes(&header, &["==", "add"], &encoded_roots(&[4]));
        let error = parse_vm(&bytes).err().unwrap().to_string();
        assert!(
            error.contains("alloc pass allocated"),
            "unexpected error {error}"
        );
    }

    #[test]
    fn a_vm_snapshot_with_a_corrupt_header_is_rejected() {
        let mut bytes = vm_data_bytes(&vm_header(2), &["==", "add"], &encoded_roots(&[4]));
        bytes[0] ^= 0xff;
        assert!(parse_vm(&bytes).is_err());
    }

    /// An isolate snapshot numbered on top of a VM snapshot of two strings
    /// (reference IDs 4 and 5), holding one string of its own (reference ID 6).
    fn isolate_on_top_of_vm() -> DataSnapshot {
        let mut isolate = DataSnapshot::synthetic_with_strings(
            SnapshotScope::Isolate,
            VM_BASE_OBJECTS + 2,
            &["own"],
        );
        let vm = DataSnapshot::synthetic_with_strings(
            SnapshotScope::Vm,
            VM_BASE_OBJECTS,
            &["==", "add"],
        );
        isolate.attach_vm_snapshot(vm).unwrap();
        isolate
    }

    fn string_at(snapshot: &DataSnapshot, id: u32) -> Option<String> {
        let cluster = snapshot.cluster_by_ref_id(id).unwrap()?;
        let object = cluster.object_by_ref_id(id)?;
        Some(
            object
                .downcast_ref::<crate::raw_object::_String>()?
                .internal_str
                .clone(),
        )
    }

    #[test]
    fn a_base_reference_resolves_to_the_vm_snapshot_object() {
        let isolate = isolate_on_top_of_vm();
        assert_eq!(string_at(&isolate, 4).as_deref(), Some("=="));
        assert_eq!(string_at(&isolate, 5).as_deref(), Some("add"));
        assert_eq!(string_at(&isolate, 6).as_deref(), Some("own"));
    }

    #[test]
    fn a_reference_below_the_vm_base_object_count_stays_unresolved() {
        let isolate = isolate_on_top_of_vm();
        for id in 0..=VM_BASE_OBJECTS as u32 {
            assert!(isolate.snapshot_for_ref_id(id).is_none(), "id {id}");
            assert!(isolate.cluster_by_ref_id(id).unwrap().is_none(), "id {id}");
        }
    }

    #[test]
    fn a_reference_above_the_isolate_base_object_count_never_consults_the_vm_snapshot() {
        let isolate = isolate_on_top_of_vm();
        for id in [6, 7, u32::MAX] {
            assert!(
                std::ptr::eq(isolate.snapshot_for_ref_id(id).unwrap(), &isolate),
                "id {id}"
            );
        }
        // Even an ID the VM snapshot would otherwise cover is answered by the
        // isolate snapshot once it is above the isolate's base object count.
        let mut shifted = DataSnapshot::synthetic_with_strings(
            SnapshotScope::Isolate,
            VM_BASE_OBJECTS + 1,
            &["own"],
        );
        shifted
            .attach_vm_snapshot(DataSnapshot::synthetic_with_strings(
                SnapshotScope::Vm,
                VM_BASE_OBJECTS,
                &["=="],
            ))
            .unwrap();
        assert_eq!(string_at(&shifted, 5).as_deref(), Some("own"));
    }

    #[test]
    fn base_references_stay_unresolved_without_a_vm_snapshot() {
        let isolate = DataSnapshot::synthetic_with_strings(
            SnapshotScope::Isolate,
            VM_BASE_OBJECTS + 2,
            &["own"],
        );
        for id in 0..=(VM_BASE_OBJECTS + 2) as u32 {
            assert!(isolate.snapshot_for_ref_id(id).is_none(), "id {id}");
            assert!(isolate.cluster_by_ref_id(id).unwrap().is_none(), "id {id}");
        }
        assert_eq!(string_at(&isolate, 6).as_deref(), Some("own"));
    }

    fn attach_error(isolate: &mut DataSnapshot, vm: DataSnapshot) -> String {
        let error = isolate.attach_vm_snapshot(vm).err().unwrap().to_string();
        assert!(
            isolate.vm_snapshot.is_none(),
            "a rejected VM snapshot was attached"
        );
        assert_eq!(string_at(isolate, 4), None);
        error
    }

    fn vm_snapshot() -> DataSnapshot {
        DataSnapshot::synthetic_with_strings(SnapshotScope::Vm, VM_BASE_OBJECTS, &["==", "add"])
    }

    fn isolate_snapshot() -> DataSnapshot {
        DataSnapshot::synthetic_with_strings(SnapshotScope::Isolate, VM_BASE_OBJECTS + 2, &["own"])
    }

    #[test]
    fn a_vm_snapshot_with_another_version_hash_is_not_attached() {
        let mut vm = vm_snapshot();
        vm.version_hash = "0".repeat(crate::constants::VERSION_HASH_LENGTH);
        let error = attach_error(&mut isolate_snapshot(), vm);
        assert!(error.contains("version hash"), "unexpected error {error}");
    }

    #[test]
    fn a_vm_snapshot_with_other_features_is_not_attached() {
        let mut vm = vm_snapshot();
        vm.features = "product arm64".into();
        let error = attach_error(&mut isolate_snapshot(), vm);
        assert!(error.contains("features"), "unexpected error {error}");
    }

    #[test]
    fn a_vm_snapshot_whose_size_differs_from_the_isolate_base_count_is_not_attached() {
        let vm = DataSnapshot::synthetic_with_strings(SnapshotScope::Vm, VM_BASE_OBJECTS, &["=="]);
        let error = attach_error(&mut isolate_snapshot(), vm);
        assert!(error.contains("base objects"), "unexpected error {error}");
    }

    #[test]
    fn only_a_vm_scoped_snapshot_attaches_to_an_isolate_scoped_one() {
        let isolate_scoped_vm = DataSnapshot::synthetic_with_strings(
            SnapshotScope::Isolate,
            VM_BASE_OBJECTS,
            &["==", "add"],
        );
        let error = attach_error(&mut isolate_snapshot(), isolate_scoped_vm);
        assert!(
            error.contains("not read as a VM snapshot"),
            "unexpected error {error}"
        );

        let mut vm_target =
            DataSnapshot::synthetic_with_strings(SnapshotScope::Vm, VM_BASE_OBJECTS + 2, &["own"]);
        assert!(vm_target.attach_vm_snapshot(vm_snapshot()).is_err());
    }
}
