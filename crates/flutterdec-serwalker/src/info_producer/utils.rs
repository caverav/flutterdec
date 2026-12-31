use crate::raw_object::_String;
use crate::raw_object::{Class, PatchClass};
use crate::snapshot::{DataSnapshot, EARLY_CLUSTER};
use crate::utils::SnapshotObject;

pub fn string_or_placeholder(snapshot: &DataSnapshot, id: u32) -> String {
    find_string_by_id(snapshot, id)
        .unwrap_or_else(|_| format!("<unresolved String reference ID {id}>"))
}

pub(super) fn find_object_by_id<T: SnapshotObject>(
    snapshot: &DataSnapshot,
    id: u32,
) -> anyhow::Result<&T> {
    // An isolate base reference is looked up in the VM snapshot it points into.
    let no_object = || {
        anyhow::anyhow!(
            "no {} object found for reference ID {id}",
            std::any::type_name::<T>()
        )
    };
    let snapshot = snapshot.snapshot_for_ref_id(id).ok_or_else(no_object)?;
    let base_key = snapshot.cid_for_class_kind(T::KIND)? << 2;

    for flags in (0..4u32).flat_map(|flags| [flags, flags | EARLY_CLUSTER]) {
        // iterate through all cluster types for the same CID
        let Some(cluster) = snapshot.clusters.get(&(base_key | flags)) else {
            continue;
        };

        let Some(object) = cluster.object_by_ref_id(id) else {
            continue;
        };

        return object.downcast_ref::<T>().ok_or_else(|| {
            anyhow::anyhow!(
                "reference ID {id} has the wrong Rust type for {:?}",
                T::KIND
            )
        });
    }

    Err(no_object())
}

pub(super) fn find_string_by_id(snapshot: &DataSnapshot, id: u32) -> anyhow::Result<String> {
    let string = find_object_by_id::<_String>(snapshot, id)?;
    String::from_utf16(&string.code_units)
        .map_err(|error| anyhow::anyhow!("String reference ID {id} contains {error}"))
}

/// The class a member (a Function or a Field) belongs to. Its `owner` is a Class,
/// or a PatchClass that wraps one.
pub(super) fn find_owner_class(snapshot: &DataSnapshot, owner: u32) -> Option<&Class> {
    find_object_by_id::<Class>(snapshot, owner)
        .ok()
        .or_else(|| {
            let patch_class = find_object_by_id::<PatchClass>(snapshot, owner).ok()?;
            find_object_by_id::<Class>(snapshot, patch_class.wrapped_class).ok()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::SnapshotScope;

    const VM_OBJECTS: u64 = 5;

    /// VM strings are reference IDs 4 ("==") and 5 ("add"), the isolate's own
    /// string is 6; reference IDs 1..=3 are the VM's fixed base objects.
    fn isolate(with_vm: bool) -> DataSnapshot {
        let mut isolate =
            DataSnapshot::synthetic_with_strings(SnapshotScope::Isolate, VM_OBJECTS, &["own"]);
        if with_vm {
            let vm = DataSnapshot::synthetic_with_strings(SnapshotScope::Vm, 3, &["==", "add"]);
            isolate.attach_vm_snapshot(vm).unwrap();
        }
        isolate
    }

    #[test]
    fn a_string_lookup_falls_through_to_the_vm_snapshot_for_base_references() {
        let isolate = isolate(true);
        assert_eq!(find_string_by_id(&isolate, 4).unwrap(), "==");
        assert_eq!(find_string_by_id(&isolate, 5).unwrap(), "add");
        assert_eq!(find_string_by_id(&isolate, 6).unwrap(), "own");
        assert_eq!(
            find_object_by_id::<_String>(&isolate, 5)
                .unwrap()
                .internal_str,
            "add"
        );
    }

    #[test]
    fn a_string_lookup_of_a_base_reference_fails_without_a_vm_snapshot() {
        let isolate = isolate(false);
        assert!(find_string_by_id(&isolate, 4).is_err());
        assert_eq!(
            string_or_placeholder(&isolate, 4),
            "<unresolved String reference ID 4>"
        );
        assert_eq!(find_string_by_id(&isolate, 6).unwrap(), "own");
    }

    #[test]
    fn the_vm_fixed_base_objects_and_null_resolve_to_nothing() {
        let isolate = isolate(true);
        for id in 0..=3 {
            assert!(find_string_by_id(&isolate, id).is_err(), "id {id}");
        }
    }
}
