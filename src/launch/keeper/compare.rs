//! What pid 1 measured against what the plan asked for.
use crate::launch::protocol::Checks;
use crate::store::identity::Identity;

/// The name of the first wrong field.
pub(super) fn check(
    seen: &Checks,
    pins: &[String],
    identities: &[Identity],
    masks: &[String],
) -> std::result::Result<(), &'static str> {
    let same_pins = seen.pins.len() == pins.len()
        && pins.len() == identities.len()
        && (seen.pins.iter().zip(pins).zip(identities)).all(|((seen, path), identity)| {
            seen.path == *path && seen.identity.as_ref() == Some(identity)
        });
    let same_masks = seen.masks.len() == masks.len()
        && (seen.masks.iter().zip(masks))
            .all(|(seen, path)| seen.path == *path && seen.empty && seen.read_only);
    let fields = [
        (seen.pid == 1, "pid"),
        (seen.no_new_privs == 1, "no_new_privs"),
        (seen.seccomp == 2, "seccomp"),
        (seen.cap_eff == 0, "cap_eff"),
        (seen.cap_prm == 0, "cap_prm"),
        (seen.cap_bnd == 0, "cap_bnd"),
        (seen.root_read_only, "root_read_only"),
        (seen.etc_read_only, "etc_read_only"),
        (seen.vsock_refused, "vsock_refused"),
        (seen.userns_refused, "userns_refused"),
        (same_pins, "pins"),
        (same_masks, "masks"),
        (seen.interfaces == ["lo"], "interfaces"),
    ];
    match fields.iter().find(|(right, _)| !right) {
        Some((_, name)) => Err(name),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
