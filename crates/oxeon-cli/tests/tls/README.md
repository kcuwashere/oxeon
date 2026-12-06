Test certificates for `tests/programs.rs`'s HTTPS server (`fetch`), valid
until 2126: `ca.pem`, a CA whose key was deleted once it had signed
`localhost.pem` (for `localhost` and `127.0.0.1`), whose key is
`localhost.key`. Trust them nowhere but in tests.
