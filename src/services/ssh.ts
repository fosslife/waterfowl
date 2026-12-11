/**
 * SSH host keys. Connecting through an SSH server whose host key no
 * known_hosts file records fails with the key, for the user to compare its
 * fingerprint and trust it (see `ConnectError` in `src-tauri/src/types.rs`).
 */

import { invoke } from "@tauri-apps/api/core";

export interface UnknownHostKey {
  host: string;
  port: number;
  /** As OpenSSH shows it, `SHA256:` and base64. */
  fingerprint: string;
  /** The key itself, to send back when trusting it. */
  key: string;
}

/** The untrusted host key a failed connect reports, if that's why it failed. */
export function unknownHostKey(error: unknown): UnknownHostKey | null {
  if (
    typeof error === "object" &&
    error !== null &&
    "unknown_host_key" in error
  ) {
    return (error as { unknown_host_key: UnknownHostKey }).unknown_host_key;
  }
  return null;
}

/** A connect error as text, whichever kind it is. */
export function connectErrorMessage(error: unknown): string {
  const key = unknownHostKey(error);
  if (key) {
    return `The SSH server ${key.host}:${key.port} isn't trusted yet. Its host key fingerprint is ${key.fingerprint}.`;
  }
  return String(error);
}

/** Record the key as the host's, in Waterfowl's own known_hosts. */
export function trustHostKey(key: UnknownHostKey): Promise<void> {
  return invoke<void>("trust_ssh_host_key", {
    host: key.host,
    port: key.port,
    key: key.key,
  });
}
