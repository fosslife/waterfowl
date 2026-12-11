import { describe, expect, it } from "vitest";
import { connectErrorMessage, unknownHostKey } from "./ssh";

const KEY = {
  host: "bastion",
  port: 22,
  fingerprint: "SHA256:abc",
  key: "ssh-ed25519 AAAA",
};

describe("connect errors", () => {
  it("tells an untrusted host key from a message", () => {
    expect(unknownHostKey({ unknown_host_key: KEY })).toEqual(KEY);
    expect(unknownHostKey("password authentication failed")).toBeNull();
    expect(unknownHostKey(null)).toBeNull();
  });

  it("reads either as text", () => {
    expect(connectErrorMessage("refused")).toBe("refused");
    expect(connectErrorMessage({ unknown_host_key: KEY })).toContain(
      "SHA256:abc",
    );
  });
});
