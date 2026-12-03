//! `std::net`'s addresses: parsing and printing `SocketAddr`, `IpAddr`,
//! `Ipv4Addr` and `Ipv6Addr` as Rust does (connections are tested with the
//! CLI, in `oxeon-cli/tests/os.rs`, since only programs may connect).

use oxeon_compiler::format::render;
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

/// What `main` prints.
fn run(src: &str) -> String {
    let compiled = oxeon_compiler::compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
    let notes: Vec<&str> = compiled
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(notes.is_empty(), "{notes:#?}");
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    instance.call("main", &[]).unwrap();
    let mut out = String::new();
    for call in &instance.take_host_calls() {
        if let HostCall::Log { site, args } = call {
            out.push_str(&render(&compiled.log_sites[*site as usize].pieces, args));
        }
    }
    out
}

/// What rustc's build prints, IPv6's shortest form (RFC 5952) included.
#[test]
fn addresses_parse_and_print_as_in_rust() {
    let out = run(r#"use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

fn main() {
    for text in ["127.0.0.1:8080", "[::1]:443", "[2001:db8::8:800:200c:417a]:80", "[fe80:0:0:1::]:1", "[1:0:0:2:0:0:0:3]:9", "10.0.0.256:1", "nope", "1.2.3.4"] {
        match text.parse::<SocketAddr>() {
            Ok(a) => println!("{} -> {} ip {} port {} v4 {}", text, a, a.ip(), a.port(), a.is_ipv4()),
            Err(e) => println!("{} -> {}", text, e),
        }
    }
    for text in ["0:0:0:0:0:0:0:0", "1::", "::ffff:1", "a:b:c:d:e:f:1:2", "1:2:3:4:5:6:7:8:9"] {
        match text.parse::<Ipv6Addr>() {
            Ok(a) => println!("{} -> {}", text, a),
            Err(e) => println!("{} -> {}", text, e),
        }
    }
    let ip: IpAddr = "192.168.1.20".parse().unwrap();
    println!("{} {} {:?}", ip, ip.is_loopback(), "x".parse::<IpAddr>().map_err(|e| e.to_string()));
    println!("{} {}", Ipv4Addr::LOCALHOST, Ipv6Addr::LOCALHOST);
    println!("{:?}", Ipv4Addr::new(1, 2, 3, 4).octets());
}
"#);
    assert_eq!(
        out,
        r#"127.0.0.1:8080 -> 127.0.0.1:8080 ip 127.0.0.1 port 8080 v4 true
[::1]:443 -> [::1]:443 ip ::1 port 443 v4 false
[2001:db8::8:800:200c:417a]:80 -> [2001:db8::8:800:200c:417a]:80 ip 2001:db8::8:800:200c:417a port 80 v4 false
[fe80:0:0:1::]:1 -> [fe80:0:0:1::]:1 ip fe80:0:0:1:: port 1 v4 false
[1:0:0:2:0:0:0:3]:9 -> [1:0:0:2::3]:9 ip 1:0:0:2::3 port 9 v4 false
10.0.0.256:1 -> invalid socket address syntax
nope -> invalid socket address syntax
1.2.3.4 -> invalid socket address syntax
0:0:0:0:0:0:0:0 -> ::
1:: -> 1::
::ffff:1 -> ::ffff:1
a:b:c:d:e:f:1:2 -> a:b:c:d:e:f:1:2
1:2:3:4:5:6:7:8:9 -> invalid IPv6 address syntax
192.168.1.20 false Err("invalid IP address syntax")
127.0.0.1 ::1
[1, 2, 3, 4]
"#
    );
}
