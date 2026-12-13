//! TLS over a program's connections (the library's `native_tls`): the host
//! does the handshake and the encryption, with rustls.
//!
//! `tls_connect` takes a connection the program already opened, which its
//! `connect` grant allowed, so TLS reaches nothing a plain connection
//! couldn't: it adds no grant of its own. The certificate is checked
//! against Mozilla's roots (`webpki-roots`), plus or instead of the ones
//! the program adds (`add_root_certificate`), for the name it gives, unless
//! it asks not to (`danger_accept_invalid_certs`, `..._hostnames`), as
//! `native-tls` does.
//!
//! Reading, writing and closing go through the connection's functions
//! (`tcp_read`, `tcp_write`, `tcp_shutdown`, `tcp_close`) with the handle
//! this gives.

use wasmtime::{Caller, Linker};

use crate::native::HostState;

/// A TLS stream: the client's state and the connection it runs over.
#[cfg(feature = "tls")]
pub(crate) type Stream = rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>;

const EFAULT: i32 = 21;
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
            match connect(&mut caller, h, (domain, len), (roots, roots_len), flags) {
                Ok(handle) => {
                    if crate::net::write_u32(&mut caller, out, handle) {
                        0
                    } else {
                        EFAULT
                    }
                }
                Err((errno, text)) => {
                    let mut end = text.len().min(msg_len.max(0) as usize);
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    if !crate::net::write_bytes(&mut caller, msg, &text.as_bytes()[..end])
                        || !crate::net::write_u32(&mut caller, out_len, end as u32)
                    {
                        return EFAULT;
                    }
                    errno
                }
            }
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
    (domain, len): (i32, i32),
    (roots, roots_len): (i32, i32),
    flags: i32,
) -> Result<u32, Failure> {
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
    let tcp = crate::net::tcp_copy(caller, h).map_err(|e| (e, String::new()))?;
    let conn = rustls::ClientConnection::new(config, name).map_err(|e| (EIO, e.to_string()))?;
    let mut stream = rustls::StreamOwned::new(conn, tcp);
    // An editor plugin's handshake waits within its bound and its call in
    // all: each pass's socket timeouts are what's left of both
    // (`PluginWaits::wait`), put back after (the copy shares them with the
    // connection).
    let plugin = caller.data().net.plugin.clone();
    let standing = (stream.sock.read_timeout(), stream.sock.write_timeout());
    let ends = plugin
        .as_ref()
        .map(|p| std::time::Instant::now() + p.wait());
    // The handshake, now, as `native_tls`'s `connect` does it.
    let mut done = Ok(());
    while stream.conn.is_handshaking() {
        if let (Some(p), Some(ends)) = (&plugin, ends) {
            let left = ends.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                done = Err((ETIMEDOUT, String::new()));
                break;
            }
            let pass = Some(p.wait().min(left));
            if let Err(e) = stream
                .sock
                .set_read_timeout(pass)
                .and_then(|()| stream.sock.set_write_timeout(pass))
            {
                done = Err((EIO, e.to_string()));
                break;
            }
        }
        if let Err(e) = stream.conn.complete_io(&mut stream.sock) {
            done = Err((EIO, e.to_string()));
            break;
        }
    }
    if plugin.is_some()
        && let (Ok(read), Ok(write)) = standing
    {
        let _ = stream.sock.set_read_timeout(read);
        let _ = stream.sock.set_write_timeout(write);
    }
    done?;
    Ok(crate::net::add_tls(caller, stream))
}

/// Says the stream is done (TLS's `close_notify`) and sends it.
#[cfg(feature = "tls")]
pub(crate) fn close_notify(s: &mut Stream) -> std::io::Result<()> {
    use std::io::Write;
    s.conn.send_close_notify();
    s.flush()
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
