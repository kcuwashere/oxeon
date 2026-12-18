//! TLS over a program's connections (the library's `native_tls`): the host
//! does the handshake and the encryption, with rustls.
//!
//! `tls_connect` takes a connection the program already opened, which its
//! `connect` grant allowed, so TLS reaches nothing a plain connection
//! couldn't: it adds no grant of its own. The certificate is checked
//! against Mozilla's roots (`webpki-roots`), plus or instead of the ones
//! the program adds (`add_root_certificate`), for the name it gives, unless
//! it asks not to (`danger_accept_invalid_certs`, `..._hostnames`), as
//! `native-tls` does. An editor plugin (granted `net`) may not ask: its
//! certificates are always checked.
//!
//! Reading, writing and closing go through the connection's functions
//! (`tcp_read`, `tcp_write`, `tcp_shutdown`, `tcp_close`) with the handle
//! this gives. An editor plugin's handshake, as its reads and writes, waits
//! on its machine thread, its call suspended ([`add_async_to_linker`],
//! `net.rs`'s `Waiting`).

use wasmtime::{Caller, Linker};

use crate::native::HostState;

/// A TLS stream: the client's state and the connection it runs over.
#[cfg(feature = "tls")]
pub(crate) type Stream = rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>;

const EFAULT: i32 = 21;
#[cfg(feature = "tls")]
const EACCES: i32 = 2;
#[cfg(feature = "tls")]
const EAGAIN: i32 = 6;
#[cfg(feature = "tls")]
const EINVAL: i32 = 28;
const EIO: i32 = 29;
#[cfg(feature = "tls")]
const ETIMEDOUT: i32 = 73;

/// `tls_connect`'s flags, as the library passes them.
#[cfg(feature = "tls")]
const NO_BUILT_IN_ROOTS: i32 = 1;
#[cfg(feature = "tls")]
const ANY_CERTIFICATE: i32 = 2;
#[cfg(feature = "tls")]
const ANY_HOSTNAME: i32 = 4;

/// The longest name `tls_connect` takes, a DNS name's longest (bytes).
#[cfg(feature = "tls")]
const MAX_DOMAIN: u32 = 253;
/// The most root certificates `tls_connect` takes, all together (bytes).
#[cfg(feature = "tls")]
const MAX_ROOTS: u32 = 1 << 20;

/// Why a connection failed: a WASI error number, and what to say (empty:
/// the number's own message).
type Failure = (i32, String);

/// The functions, added to a program's linker.
pub(crate) fn add_to_linker(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    // `tls_connect(h, domain, len, roots, roots_len, flags, out, msg,
    // msg_len, out_len)`: TLS over the connection `h`, to the server named
    // by the text at `domain`; the handshake is done before it returns.
    // `roots` holds the program's own certificates, each a byte saying its
    // form (0 DER, 1 PEM), its length (4 bytes, little-endian) and its
    // bytes. Writes the stream's handle at `out`; on failure, a message at
    // `msg` (at most `msg_len` bytes) and its length at `out_len`.
    linker.func_wrap(
        crate::NET_MODULE,
        "tls_connect",
        |mut caller: Caller<'_, HostState>,
         h: i32,
         domain: i32,
         len: i32,
         roots: i32,
         roots_len: i32,
         flags: i32,
         out: i32,
         msg: i32,
         msg_len: i32,
         out_len: i32|
         -> i32 {
            let connected = connect(&mut caller, h, (domain, len), (roots, roots_len), flags);
            written(&mut caller, connected, out, (msg, msg_len, out_len))
        },
    )?;
    Ok(())
}

/// `tls_connect`'s answer: the handle at `out`, or the message at `msg`
/// (at most `msg_len` bytes, cut at a character) and its length at
/// `out_len`; the error number.
fn written(
    caller: &mut Caller<'_, HostState>,
    connected: Result<u32, Failure>,
    out: i32,
    (msg, msg_len, out_len): (i32, i32, i32),
) -> i32 {
    match connected {
        Ok(handle) => {
            if crate::net::write_u32(caller, out, handle) {
                0
            } else {
                // (The program can't hear of it: closed.)
                crate::net::close(caller, handle);
                EFAULT
            }
        }
        Err((errno, text)) => {
            let mut end = text.len().min(msg_len.max(0) as usize);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            if !crate::net::write_bytes(caller, msg, &text.as_bytes()[..end])
                || !crate::net::write_u32(caller, out_len, end as u32)
            {
                return EFAULT;
            }
            errno
        }
    }
}

/// `tls_connect`'s parameters after `h`, as a tuple (`func_wrap_async`).
#[cfg(feature = "tls")]
type ConnectArgs = (i32, i32, i32, i32, i32, i32, i32, i32, i32, i32);

/// An editor plugin's `tls_connect`, in place of [`add_to_linker`]'s: the
/// handshake waits on its machine thread, its call suspended, within
/// `PluginBounds::wait`, and ends at once if the call is dropped.
#[cfg(feature = "tls")]
pub(crate) fn add_async_to_linker(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    linker.func_wrap_async(
        crate::NET_MODULE,
        "tls_connect",
        |mut caller: Caller<'_, HostState>,
         (h, domain, len, roots, roots_len, flags, out, msg, msg_len, out_len): ConnectArgs| {
            Box::new(async move {
                let connected = match prepare(&mut caller, h, (domain, len), (roots, roots_len), flags) {
                    Ok((mut conn, tcp, connection)) => {
                        let net = caller.data().net.clone();
                        let shaken = crate::net::on_machine(&mut caller, Some(&connection), move |c| {
                            let done = handshake(
                                &mut conn,
                                &tcp,
                                &mut net.waiting(&tcp, crate::net::Wait::Machine(c)),
                            );
                            Ok(done.map(|()| (conn, tcp)))
                        })
                        .await;
                        match shaken {
                            Ok(Ok((conn, tcp))) => crate::net::add_tls(
                                &caller,
                                rustls::StreamOwned::new(conn, tcp),
                            )
                            .map_err(|e| (e, String::new())),
                            Ok(Err(failure)) => Err(failure),
                            Err(errno) => Err((errno, String::new())),
                        }
                    }
                    Err(failure) => Err(failure),
                };
                written(&mut caller, connected, out, (msg, msg_len, out_len))
            })
        },
    )?;
    Ok(())
}

#[cfg(not(feature = "tls"))]
fn connect(
    _: &mut Caller<'_, HostState>,
    _: i32,
    _: (i32, i32),
    _: (i32, i32),
    _: i32,
) -> Result<u32, Failure> {
    Err((
        EIO,
        "TLS isn't in this build of Oxeon (oxeon-runtime's `tls` feature)".to_owned(),
    ))
}

#[cfg(feature = "tls")]
fn connect(
    caller: &mut Caller<'_, HostState>,
    h: i32,
    domain: (i32, i32),
    roots: (i32, i32),
    flags: i32,
) -> Result<u32, Failure> {
    let (mut conn, tcp, _) = prepare(caller, h, domain, roots, flags)?;
    let net = caller.data().net.clone();
    handshake(
        &mut conn,
        &tcp,
        &mut net.waiting(&tcp, crate::net::Wait::Here),
    )?;
    crate::net::add_tls(caller, rustls::StreamOwned::new(conn, tcp)).map_err(|e| (e, String::new()))
}

/// What `tls_connect` starts from, before the handshake.
#[cfg(feature = "tls")]
type Prepared = (
    rustls::ClientConnection,
    std::net::TcpStream,
    Arc<crate::net::Socket>,
);

/// What `tls_connect` asks for, before the handshake: the client, a copy
/// of the connection `h` it runs over, and that connection.
#[cfg(feature = "tls")]
fn prepare(
    caller: &mut Caller<'_, HostState>,
    h: i32,
    (domain, len): (i32, i32),
    (roots, roots_len): (i32, i32),
    flags: i32,
) -> Result<Prepared, Failure> {
    // An editor plugin's certificates are always checked: TLS takes it
    // no further than a plain connection, and what it reads there is what
    // the server it named sent.
    if caller.data().net.plugin.is_some() && flags & (ANY_CERTIFICATE | ANY_HOSTNAME) != 0 {
        return Err((
            EACCES,
            "an editor plugin's TLS always checks the server's certificate and name: `danger_accept_invalid_certs` and `danger_accept_invalid_hostnames` aren't available to plugins".to_owned(),
        ));
    }
    within_caps(len, roots_len)?;
    let domain = crate::net::read_bytes(caller, domain, len).ok_or((EFAULT, String::new()))?;
    let domain = String::from_utf8(domain).map_err(|_| (EINVAL, String::new()))?;
    let roots = crate::net::read_bytes(caller, roots, roots_len).ok_or((EFAULT, String::new()))?;
    let name = rustls::pki_types::ServerName::try_from(domain.clone()).map_err(|_| {
        (
            EINVAL,
            format!("not a name a certificate can have: {domain:?}"),
        )
    })?;
    let config = config(&roots, flags)?;
    let (tcp, connection) = crate::net::tcp_copy(caller, h).map_err(|e| (e, String::new()))?;
    let conn = rustls::ClientConnection::new(config, name).map_err(|e| (EIO, e.to_string()))?;
    Ok((conn, tcp, connection))
}

/// Whether `tls_connect`'s name (`len` bytes) and root certificates
/// (`roots_len`) are within [`MAX_DOMAIN`] and [`MAX_ROOTS`], checked
/// before either is read.
#[cfg(feature = "tls")]
fn within_caps(len: i32, roots_len: i32) -> Result<(), Failure> {
    if len as u32 > MAX_DOMAIN {
        return Err((
            EINVAL,
            format!("a server name longer than {MAX_DOMAIN} bytes"),
        ));
    }
    if roots_len as u32 > MAX_ROOTS {
        return Err((
            EINVAL,
            format!(
                "root certificates of more than {} MiB in all",
                MAX_ROOTS >> 20
            ),
        ));
    }
    Ok(())
}

/// The handshake, as `native_tls`'s `connect` does it, over `io` (`tcp`):
/// on a connection the program made non-blocking, one that would wait
/// fails with `EAGAIN` (the library's `HandshakeError::Failure` with its
/// message: a half-done handshake can't be resumed, so it isn't
/// `native_tls`'s `WouldBlock` with a mid-handshake stream); for
/// an editor plugin, waiting no longer than its bound in all, past which
/// it fails as `TimedOut`.
#[cfg(feature = "tls")]
fn handshake(
    conn: &mut rustls::ClientConnection,
    tcp: &std::net::TcpStream,
    io: &mut crate::net::Waiting<'_>,
) -> Result<(), Failure> {
    while conn.is_handshaking() {
        if let Err(e) = conn.complete_io(io) {
            if e.kind() == std::io::ErrorKind::WouldBlock {
                if crate::net::chose_nonblocking_tcp(tcp) {
                    return Err((EAGAIN, String::new()));
                }
                if io.bounded() {
                    return Err((ETIMEDOUT, String::new()));
                }
            }
            return Err((EIO, e.to_string()));
        }
    }
    Ok(())
}

#[cfg(feature = "tls")]
use std::sync::Arc;

#[cfg(feature = "tls")]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// The client's settings: Mozilla's roots and the program's own (`roots`,
/// as `tls_connect` takes them), and what `flags` lets through. Without
/// either, the same settings each time.
#[cfg(feature = "tls")]
fn config(roots: &[u8], flags: i32) -> Result<Arc<rustls::ClientConfig>, Failure> {
    static DEFAULT: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    if roots.is_empty() && flags == 0 {
        if let Some(c) = DEFAULT.get() {
            return Ok(c.clone());
        }
        let c = build_config(rustls::RootCertStore::empty(), flags)?;
        return Ok(DEFAULT.get_or_init(|| c).clone());
    }
    build_config(own_roots(roots)?, flags)
}

/// The program's certificates (see `tls_connect`).
#[cfg(feature = "tls")]
fn own_roots(mut bytes: &[u8]) -> Result<rustls::RootCertStore, Failure> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    let bad = |e: String| {
        (
            EINVAL,
            format!("a root certificate that can't be used: {e}"),
        )
    };
    let mut store = rustls::RootCertStore::empty();
    while !bytes.is_empty() {
        let (&form, rest) = bytes.split_first().ok_or_else(|| bad("cut short".into()))?;
        let len = rest
            .get(..4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or_else(|| bad("cut short".into()))?;
        let cert = rest
            .get(4..4 + len)
            .ok_or_else(|| bad("cut short".into()))?;
        bytes = &rest[4 + len..];
        let certs: Vec<CertificateDer<'static>> = if form == 1 {
            CertificateDer::pem_slice_iter(cert)
                .collect::<Result<_, _>>()
                .map_err(|e| bad(e.to_string()))?
        } else {
            vec![CertificateDer::from(cert.to_vec())]
        };
        if certs.is_empty() {
            return Err(bad("no certificate in its PEM".into()));
        }
        for c in certs {
            store.add(c).map_err(|e| bad(e.to_string()))?;
        }
    }
    Ok(store)
}

#[cfg(feature = "tls")]
fn build_config(
    mut store: rustls::RootCertStore,
    flags: i32,
) -> Result<Arc<rustls::ClientConfig>, Failure> {
    if flags & NO_BUILT_IN_ROOTS == 0 {
        store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    let failed = |e: rustls::Error| (EIO, e.to_string());
    let provider = provider();
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(failed)?;
    let config = if flags & (ANY_CERTIFICATE | ANY_HOSTNAME) != 0 {
        // A verifier needs roots to be made: none to check against is then
        // what `danger_accept_invalid_certs` lets through anyway.
        let checked = if flags & ANY_CERTIFICATE == 0 {
            Some(
                rustls::client::WebPkiServerVerifier::builder_with_provider(
                    Arc::new(store),
                    provider.clone(),
                )
                .build()
                .map_err(|e| (EIO, e.to_string()))?,
            )
        } else {
            None
        };
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Lenient { checked, provider }))
            .with_no_client_auth()
    } else {
        builder.with_root_certificates(store).with_no_client_auth()
    };
    Ok(Arc::new(config))
}

/// What `danger_accept_invalid_certs` (`checked` is `None`: any
/// certificate) and `danger_accept_invalid_hostnames` (one for another
/// name) let through. The handshake's signatures are still checked.
#[cfg(feature = "tls")]
#[derive(Debug)]
struct Lenient {
    checked: Option<Arc<rustls::client::WebPkiServerVerifier>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

#[cfg(feature = "tls")]
impl rustls::client::danger::ServerCertVerifier for Lenient {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        use rustls::{CertificateError, Error};
        let Some(checked) = &self.checked else {
            return Ok(rustls::client::danger::ServerCertVerified::assertion());
        };
        match checked.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
        {
            Err(Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) => Ok(rustls::client::danger::ServerCertVerified::assertion()),
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(all(test, feature = "tls"))]
mod tests {
    use super::*;

    /// A name past 253 bytes or root certificates past 1 MiB in all are
    /// refused before either is read.
    #[test]
    fn tls_connects_lengths_are_capped() {
        assert!(within_caps(253, 1 << 20).is_ok());
        assert_eq!(within_caps(254, 0).unwrap_err().0, EINVAL);
        assert_eq!(within_caps(-1, 0).unwrap_err().0, EINVAL);
        assert_eq!(within_caps(9, (1 << 20) + 1).unwrap_err().0, EINVAL);
        assert_eq!(within_caps(9, -1).unwrap_err().0, EINVAL);
    }

    /// A handshake on a connection the program made non-blocking, with a
    /// server that doesn't answer yet, fails at once as `WouldBlock`
    /// (`EAGAIN`), a program's and an editor plugin's alike, not as a
    /// timeout.
    #[cfg(unix)]
    #[test]
    fn a_non_blocking_handshake_would_block() {
        use std::time::Duration;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let program = crate::net::NetState::new(Vec::new(), Vec::new(), Default::default());
        let mut plugin = crate::net::NetState::new(Vec::new(), Vec::new(), Default::default());
        plugin.plugin = Some(Arc::new(crate::PluginWaits::new(crate::PluginBounds {
            wait: Duration::from_secs(5),
            call_wait: Duration::from_secs(30),
            dir: std::env::temp_dir(),
            reserved_ports: Vec::new(),
            ports: None,
        })));
        for net in [program, plugin] {
            let tcp = std::net::TcpStream::connect(at).unwrap();
            let _server = listener.accept().unwrap();
            tcp.set_nonblocking(true).unwrap();
            let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
            let mut conn = rustls::ClientConnection::new(config(&[], 0).unwrap(), name).unwrap();
            let began = std::time::Instant::now();
            let done = handshake(
                &mut conn,
                &tcp,
                &mut net.waiting(&tcp, crate::net::Wait::Here),
            );
            assert_eq!(done.unwrap_err().0, EAGAIN);
            assert!(began.elapsed() < Duration::from_secs(2));
        }
    }
}
