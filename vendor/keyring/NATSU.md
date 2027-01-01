# Natsu packaging of keyring 3.6.3

Source is the [published crate](https://crates.io/crates/keyring/3.6.3)
(SHA-256 eebcc3aff044e5944a8fbaf69eb277d11986064cba30c468730e8b9909fb551c).
The library sources, README and both licenses come from that archive.
Two doc comments in secret_service.rs have trailing spaces trimmed.
Compare Cargo.toml with Cargo.toml.orig in the archive. We omit examples,
dev dependencies and docs.rs metadata, and change only the optional
secret-service and zbus major requirements from 4 to 5 on Linux and BSD.

The upstream crypto-rust feature forwards to both Secret Service backends.
Cargo resolves the optional async backend into the lock even when only the
synchronous implementation ships. Its old constraints held zbus and zvariant
4.x in the lock without fixes for RUSTSEC-2026-0740 and RUSTSEC-2026-0741.

Keep linux-native-sync-persistent and crypto-rust. The selected Linux backend
is still dbus-secret-service with the native keyutils cache. Natsu does not
use or test the async backend. Recheck its API before enabling it.
Remove this patch when a compatible release resolves the fixed dependencies,
or after verifying a migration against existing desktop pairing identities.
