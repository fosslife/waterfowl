# Dev-only SSH keys

Throwaway keys for the `ssh` service in `../compose.yaml`, an SSH server
for trying out SSH tunnels and for the tunnel tests in
`src-tauri/src/drivers/postgres/mod.rs`. Its `authorized_keys` accepts them.
They protect nothing, so don't use them anywhere else.

| File                    | Key                                  |
| ----------------------- | ------------------------------------ |
| `id_ed25519`            | Ed25519, no passphrase               |
| `id_ed25519_passphrase` | the same key, passphrase `waterfowl` |
| `id_rsa`                | RSA 3072, no passphrase              |
