// Remote access: the port rule, the QR code's shape, its clock, and who is connected (remote.ts).
import assert from "node:assert/strict";
import { test } from "node:test";
import { connectedNames, qrPath, timeLeft, validPort } from "../src/remote.ts";

test("a port is a whole number the system does not keep for itself", () => {
  for (const ok of [1024, 47810, 65535]) assert.ok(validPort(ok), ok);
  for (const no of [0, 80, 1023, 65536, 2000.5, NaN, ""]) assert.ok(!validPort(no), String(no));
});

test("the QR code draws each run of black squares inside a white edge", () => {
  assert.deepEqual(qrPath(["110", "000", "101"]), { size: 11, path: "M4 4h2v1h-2zM4 6h1v1h-1zM6 6h1v1h-1z" });
});

test("the code's clock stops at zero", () => {
  const ends = "2026-12-26T12:05:00Z";
  assert.equal(timeLeft(ends, Date.parse("2026-12-26T12:00:55Z")), "4:05");
  assert.equal(timeLeft(ends, Date.parse("2026-12-26T13:00:00Z")), "0:00");
});

test("only the devices connected now are named", () => {
  const device = (id, name) => ({ id, name, role: "view", addedUtc: "", lastUtc: null });
  const status = { devices: [device("1", "Laptop"), device("2", "Tablet")], connected: ["2", "gone"] };
  assert.deepEqual(connectedNames(status), ["Tablet"]);
  assert.deepEqual(connectedNames(null), []);
});
