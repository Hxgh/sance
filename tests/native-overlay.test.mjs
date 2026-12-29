import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

test("macOS window filtering, hover depth and Retina redaction", {
  skip: process.platform !== "darwin",
}, () => {
  const dir = mkdtempSync(join(tmpdir(), "sance-overlay-"));
  try {
    const binary = join(dir, "native-overlay");
    execFileSync("clang", [
      "-Wall", "-Wextra", "-Werror", "-fobjc-arc", "-fblocks", "-mmacosx-version-min=15.0",
      "tests/native-overlay.m", "-framework", "AppKit", "-framework", "ScreenCaptureKit",
      "-framework", "CoreImage", "-framework", "ApplicationServices", "-o", binary,
    ]);
    execFileSync(binary, { timeout: 15000 });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
