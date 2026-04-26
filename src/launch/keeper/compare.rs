//! What pid 1 measured against what the plan asked for.
use crate::launch::protocol::Checks;
use crate::store::identity::Identity;

/// The field that shows whether the rules of the network work.
pub(super) const RULES: &str = "closed_errnos";

/// The name of the first wrong field.
pub(super) fn check(
    seen: &Checks,
    pins: &[String],
    identities: &[Identity],
    masks: &[String],
    network: bool,
) -> std::result::Result<(), &'static str> {
    let same_pins = seen.pins.len() == pins.len()
        && pins.len() == identities.len()
        && (seen.pins.iter().zip(pins).zip(identities)).all(|((seen, path), identity)| {
            seen.path == *path && seen.identity.as_ref() == Some(identity)
        });
    let same_masks = seen.masks.len() == masks.len()
        && (seen.masks.iter().zip(masks))
            .all(|(seen, path)| seen.path == *path && seen.empty && seen.read_only);
    let (interfaces, rules) = if network {
        // Only the IPv4 answer proves the rules: a host may have no IPv6.
        let rules = matches!(
            seen.closed_errnos[..],
            [
                libc::EPERM,
                libc::EPERM | libc::ENETUNREACH | libc::EADDRNOTAVAIL | libc::EAFNOSUPPORT
            ]
        );
        let lo = seen.interfaces.iter().filter(|name| *name == "lo");
        (seen.interfaces.len() == 2 && lo.count() == 1, rules)
    } else {
        (seen.interfaces == ["lo"], seen.closed_errnos.is_empty())
    };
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
        (interfaces, "interfaces"),
        (rules, RULES),
    ];
    match fields.iter().find(|(right, _)| !right) {
        Some((_, name)) => Err(name),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
