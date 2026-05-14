use super::*;
use std::net::TcpListener;
use std::os::unix::net::UnixListener;

/// A child that another test is starting holds a dropped socket until it execs.
fn soon(mut closed: impl FnMut() -> bool) -> bool {
    (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        closed()
    })
}

#[test]
fn reads_the_default_gateway() {
    let head = "Iface\tDestination\tGateway\tFlags\n";
    let through = u32::from_ne_bytes([10, 0, 2, 2]);
    let table = format!("{head}tap0\t0002000A\t00000000\t1\ntap0\t00000000\t{through:08X}\t3\n");
    assert_eq!(gateway(&table), Some(Ipv4Addr::new(10, 0, 2, 2)));
    assert_eq!(
        gateway(&format!("{head}tap0\t00000000\t00000000\t1\n")),
        None
    );
    assert_eq!(gateway(""), None);
}

#[test]
fn an_abstract_socket_is_reached_only_while_it_listens() {
    let name = format!("crcr-test-{}", std::process::id());
    let address = UnixAddr::from_abstract_name(&name).unwrap();
    let listener = UnixListener::bind_addr(&address).unwrap();
    assert!(reaches_abstract(&name));
    drop(listener);
    assert!(soon(|| !reaches_abstract(&name)));
}

#[test]
fn a_closed_port_is_not_reached() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    assert!(connects(address));
    drop(listener);
    assert!(soon(|| !connects(address)));
}

#[test]
fn a_file_that_can_be_made_counts_as_writable() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("target/tmp/probe-preload-{}", std::process::id()));
    let _ = fs::remove_file(&file);
    assert!(writable(&file));
    fs::remove_file(&file).unwrap();
    assert!(!writable(&file.join("below-nothing")));
}
