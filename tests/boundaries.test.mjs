import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");

function verifyKitRecord(kitDir) {
  const manifestPath = join(root, kitDir, ".tauri-kit.json");
  const record = JSON.parse(readFileSync(manifestPath, "utf8"));
  const entries = Object.entries(record);
  assert.ok(entries.length > 0, `${kitDir}/.tauri-kit.json must not be empty`);
  for (const [file, expectedHex] of entries) {
    const content = readFileSync(join(root, kitDir, file));
    const actualHex = createHash("sha256").update(content).digest("hex");
    assert.equal(actualHex, expectedHex, `SHA-256 mismatch for ${kitDir}/${file}`);
  }
}

test("synced tauri-kit Rust modules match .tauri-kit.json", () => {
  verifyKitRecord("src-tauri/src/kit");
});

test("synced tauri-kit Web modules match .tauri-kit.json", () => {
  verifyKitRecord("src/kit");
});

test("release.config.json versions stay aligned across package and Cargo files", () => {
  const cfg = JSON.parse(readFileSync(join(root, "release.config.json"), "utf8"));
  assert.equal(cfg.schema_version, 1);
  assert.equal(cfg.slug, "sance");
  assert.equal(cfg.minisign, "required");

  const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
  const tauriConf = JSON.parse(readFileSync(join(root, "src-tauri/tauri.conf.json"), "utf8"));
  const cargoToml = readFileSync(join(root, "src-tauri/Cargo.toml"), "utf8");
  const cargoVerMatch = cargoToml.match(/^\[package\][\s\S]*?^version\s*=\s*"([^"]+)"/m);
  assert.ok(cargoVerMatch, "Missing [package].version in src-tauri/Cargo.toml");

  assert.equal(pkg.version, tauriConf.version, "package.json vs tauri.conf.json version");
  assert.equal(pkg.version, cargoVerMatch[1], "package.json vs Cargo.toml version");

  const pubkey = readFileSync(join(root, cfg.pubkeyPath), "utf8").trim();
  assert.ok(pubkey.length > 40, "update.key.pub must not be empty");
});
